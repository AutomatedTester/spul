//! Snapshots of a user context's browser state (`spec/world.md`,
//! "Snapshots"): cookies, local and session storage, and IndexedDB.
//!
//! [`capture`] reads cookies through BiDi storage, and each origin's
//! storage by a script run in a page at that origin. [`restore`] sets the
//! cookies through BiDi storage, then loads [`RESTORE_PATH`] at each origin
//! in the test's own tab, answered by Spul itself (BiDi network
//! interception), so no app code runs, and writes the origin's storage
//! there. Session storage belongs to a tab, so writing it in the test's tab
//! is what makes it the app's: it survives the app's own navigation to the
//! same origin.
//!
//! What a snapshot keeps, and what it cannot:
//! - Origins are those of the top-level pages open in the user context
//!   when it is captured. A frame from another site has storage
//!   partitioned under the page's site, which `SnapshotOrigin` cannot name,
//!   so it is not kept.
//! - IndexedDB keys and values must be what JSON holds exactly: null,
//!   booleans, finite numbers, strings, arrays and plain objects. A
//!   `Date`, `Blob` or `Map` is refused rather than changed.
//! - Session storage is read from the first top-level tab at each origin,
//!   and comes back in the one tab restored into.
//! - A cookie keeps the time it had left when the snapshot was saved, in
//!   whole seconds, so a cookie restored later lasts that long again.
//! - Each restore page stays in the tab's session history.
//!
//! Capture and restore run in a script sandbox, so an app that replaces
//! built-ins (`JSON`, `Storage.prototype`) cannot change them. A key or
//! value that JSON cannot hold exactly is a tool error naming where it is,
//! and so is a record the browser refuses on restore.

use std::collections::BTreeMap;

use serde_json::{json, Value};
use spul_browser::bidi::{BidiClient, BidiEvent};
use spul_protocol::{
    protocol::{SameSite, SnapshotCookie, SnapshotOrigin, SnapshotState},
    tool::{ToolError, ToolResult},
    world::BodyEncoding,
};

/// The path [`restore`] loads at each origin to write its storage. Spul
/// answers it; the app's server never sees it.
pub const RESTORE_PATH: &str = "/__spul_restore__";

/// The browser state of `user_context`: its cookies, and the storage of
/// each origin a top-level page in it shows.
pub async fn capture(bidi: &BidiClient, user_context: &str) -> ToolResult<SnapshotState> {
    let found = bidi
        .command(
            "storage.getCookies",
            json!({"partition": {"type": "storageKey", "userContext": user_context}}),
        )
        .await?;
    let now = unix_now();
    let mut cookies = found["cookies"]
        .as_array()
        .map(|all| {
            all.iter()
                .map(|c| cookie_from_bidi(c, now))
                .collect::<ToolResult<Vec<_>>>()
        })
        .transpose()?
        .unwrap_or_default();
    cookies.sort_by(|a, b| (&a.domain, &a.path, &a.name).cmp(&(&b.domain, &b.path, &b.name)));

    // One page per origin to read it from: the first top-level one.
    let tree = bidi
        .command("browsingContext.getTree", json!({"maxDepth": 0}))
        .await?;
    let mut pages: BTreeMap<String, String> = BTreeMap::new();
    for c in tree["contexts"].as_array().into_iter().flatten() {
        if c["userContext"].as_str() != Some(user_context) {
            continue;
        }
        let (Some(url), Some(context)) = (c["url"].as_str(), c["context"].as_str()) else {
            continue;
        };
        if let Some(origin) = origin_of(url) {
            pages.entry(origin).or_insert_with(|| context.to_owned());
        }
    }
    let mut origins = Vec::new();
    for (origin, context) in pages {
        let read: Value = call(bidi, &context, READ_STORAGE, json!(null)).await?;
        let mut o: SnapshotOrigin = serde_json::from_value(read)
            .map_err(|e| internal(format!("storage read at {origin}: {e}")))?;
        o.origin = origin;
        if !(o.local_storage.is_empty() && o.session_storage.is_empty() && o.indexed_db.is_empty())
        {
            origins.push(o);
        }
    }
    Ok(SnapshotState { cookies, origins })
}

/// Puts `state` into `user_context`, whose tab `context` the app has not
/// opened yet. Run it before the probe's preload scripts are added and
/// before the network is gated: the restore pages are Spul's own. It
/// leaves the tab at `about:blank`.
pub async fn restore(
    bidi: &BidiClient,
    user_context: &str,
    context: &str,
    state: &SnapshotState,
) -> ToolResult<()> {
    let now = unix_now();
    for c in &state.cookies {
        bidi.command(
            "storage.setCookie",
            json!({
                "cookie": cookie_to_bidi(c, now),
                "partition": {"type": "storageKey", "userContext": user_context},
            }),
        )
        .await
        .map_err(|e| {
            internal(format!(
                "cannot restore cookie {} for {}: {e}",
                c.name, c.domain
            ))
        })?;
    }
    if state.origins.is_empty() {
        return Ok(());
    }

    let mut blocked = bidi.events_where(is_blocked_request);
    let subscribed = bidi
        .command(
            "session.subscribe",
            json!({"events": ["network.beforeRequestSent"], "contexts": [context]}),
        )
        .await?;
    let patterns: Vec<Value> = state
        .origins
        .iter()
        .map(|o| json!({"type": "string", "pattern": format!("{}{RESTORE_PATH}", o.origin)}))
        .collect();
    let intercept = bidi
        .command(
            "network.addIntercept",
            json!({"phases": ["beforeRequestSent"], "urlPatterns": patterns, "contexts": [context]}),
        )
        .await;
    let result = match &intercept {
        Ok(_) => write_origins(bidi, context, state, &mut blocked).await,
        Err(e) => Err(internal(format!("cannot intercept the restore pages: {e}"))),
    };

    // Leave nothing of the restore behind, even after a failure.
    if let Ok(intercept) = &intercept {
        let _ = bidi
            .command(
                "network.removeIntercept",
                json!({"intercept": intercept["intercept"]}),
            )
            .await;
    }
    if let Some(id) = subscribed["subscription"].as_str() {
        let _ = bidi
            .command("session.unsubscribe", json!({"subscriptions": [id]}))
            .await;
    }
    result?;
    bidi.command(
        "browsingContext.navigate",
        json!({"context": context, "url": "about:blank", "wait": "complete"}),
    )
    .await?;
    Ok(())
}

/// Loads each origin's restore page in `context`, answers it, and writes
/// the origin's storage there.
async fn write_origins(
    bidi: &BidiClient,
    context: &str,
    state: &SnapshotState,
    blocked: &mut tokio::sync::mpsc::UnboundedReceiver<BidiEvent>,
) -> ToolResult<()> {
    for o in &state.origins {
        let url = format!("{}{RESTORE_PATH}", o.origin);
        let failed = |e: &dyn std::fmt::Display| {
            internal(format!("cannot open the restore page at {}: {e}", o.origin))
        };
        let navigate = bidi.command(
            "browsingContext.navigate",
            json!({"context": context, "url": url, "wait": "complete"}),
        );
        tokio::pin!(navigate);
        // Answer the restore page, unless the navigation ends first (it
        // failed before the request was sent).
        let answered = tokio::select! {
            loaded = &mut navigate => {
                let e = loaded.err().map_or("it loaded without Spul".to_string(), |e| e.to_string());
                return Err(failed(&e));
            }
            request = restore_request(blocked, context) => request,
        };
        let request = answered.map_err(|e| failed(&e))?;
        bidi.command(
            "network.provideResponse",
            json!({
                "request": request,
                "statusCode": 200,
                "reasonPhrase": "OK",
                "headers": [{"name": "content-type", "value": {"type": "string", "value": "text/html"}}],
                "body": {"type": "string", "value": RESTORE_PAGE},
            }),
        )
        .await
        .map_err(|e| failed(&e))?;
        navigate.await.map_err(|e| failed(&e))?;
        let storage = serde_json::to_value(o).map_err(|e| internal(e.to_string()))?;
        call(bidi, context, WRITE_STORAGE, storage)
            .await
            .map_err(|e| internal(format!("cannot restore storage at {}: {e}", o.origin)))?;
    }
    Ok(())
}

/// The id of the next blocked request for a restore page in `context`.
/// The browser may write the URL differently from the snapshot (a default
/// port, say), so it is matched by its path.
async fn restore_request(
    blocked: &mut tokio::sync::mpsc::UnboundedReceiver<BidiEvent>,
    context: &str,
) -> ToolResult<Value> {
    while let Some(event) = blocked.recv().await {
        let request = &event.params["request"];
        let url = request["url"].as_str().unwrap_or_default();
        if event.params["context"] == context && url.ends_with(RESTORE_PATH) {
            return Ok(request["request"].clone());
        }
    }
    Err(internal("the browser connection closed"))
}

/// The script sandbox snapshots run in.
const SANDBOX: &str = "spul-snapshot";

const RESTORE_PAGE: &str = "<!doctype html><title>Spul restores a snapshot</title>";

fn is_blocked_request(event: &BidiEvent) -> bool {
    event.method == "network.beforeRequestSent" && event.params["isBlocked"] == true
}

/// Calls `function` with one JSON argument in `context` and parses the JSON
/// text it resolves to.
async fn call(bidi: &BidiClient, context: &str, function: &str, arg: Value) -> ToolResult<Value> {
    let result = bidi
        .command(
            "script.callFunction",
            json!({
                "functionDeclaration": function,
                "arguments": [{"type": "string", "value": arg.to_string()}],
                // Spul's own globals, not ones the app may have replaced;
                // storage and IndexedDB are the page's own.
                "target": {"context": context, "sandbox": SANDBOX},
                "awaitPromise": true,
            }),
        )
        .await?;
    if result["type"] == "exception" {
        return Err(internal(format!(
            "the page threw: {}",
            result["exceptionDetails"]["text"]
                .as_str()
                .unwrap_or("unknown exception")
        )));
    }
    let text = result["result"]["value"]
        .as_str()
        .ok_or_else(|| internal(format!("expected JSON text, got {result}")))?;
    serde_json::from_str(text).map_err(|e| internal(e.to_string()))
}

/// The scheme, host and port of an http or https URL, as browsers write an
/// origin (`http://127.0.0.1:8080`); `None` for any other URL.
fn origin_of(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("http://")
        .map(|r| ("http", r))
        .or_else(|| url.strip_prefix("https://").map(|r| ("https", r)))?;
    let (scheme, rest) = rest;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    (!host.is_empty()).then(|| format!("{scheme}://{}", host.to_ascii_lowercase()))
}

/// `now` is the time of the save, in seconds since the epoch.
fn cookie_from_bidi(c: &Value, now: u64) -> ToolResult<SnapshotCookie> {
    let text = |field: &str| {
        c[field]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| internal(format!("a cookie with no {field}: {c}")))
    };
    let encoding = match c["value"]["type"].as_str() {
        Some("string") => None,
        Some("base64") => Some(BodyEncoding::Base64),
        _ => return Err(internal(format!("a cookie value of unknown type: {c}"))),
    };
    let same_site = match c["sameSite"].as_str() {
        Some("strict") => SameSite::Strict,
        Some("lax") => SameSite::Lax,
        Some("none") => SameSite::None,
        _ => SameSite::Default,
    };
    Ok(SnapshotCookie {
        name: text("name")?,
        value: c["value"]["value"].as_str().unwrap_or_default().to_owned(),
        domain: text("domain")?,
        path: text("path")?,
        http_only: c["httpOnly"].as_bool().unwrap_or(false),
        secure: c["secure"].as_bool().unwrap_or(false),
        same_site,
        encoding,
        expires_in: c["expiry"]
            .as_u64()
            .map(|at| rounded(at.saturating_sub(now))),
    })
}

/// A time a cookie has left, in seconds, without how long the setup took on
/// the machine's clock, so that the same setup saves the same state.
fn rounded(secs: u64) -> u64 {
    let to = match secs {
        0..60 => 1,
        60..600 => 10,
        _ => 60,
    };
    (secs + to / 2) / to * to
}

/// `now` is the time of the restore, in seconds since the epoch.
fn cookie_to_bidi(c: &SnapshotCookie, now: u64) -> Value {
    let kind = match c.encoding {
        Some(BodyEncoding::Base64) => "base64",
        _ => "string",
    };
    let same_site = match c.same_site {
        SameSite::Strict => "strict",
        SameSite::Lax => "lax",
        SameSite::None => "none",
        SameSite::Default => "default",
    };
    let mut cookie = json!({
        "name": c.name,
        "value": {"type": kind, "value": c.value},
        "domain": c.domain,
        "path": c.path,
        "httpOnly": c.http_only,
        "secure": c.secure,
        "sameSite": same_site,
    });
    if let Some(left) = c.expires_in {
        cookie["expiry"] = json!(now.saturating_add(left));
    }
    cookie
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn internal(msg: impl Into<String>) -> ToolError {
    ToolError::Internal(msg.into())
}

/// Reads this origin's storage as `SnapshotOrigin` JSON text (without its
/// `origin`). Every request of a transaction is made before any is awaited,
/// so the transaction stays open.
const READ_STORAGE: &str = r#"async () => {
  const items = (s) => {
    const out = {};
    for (let i = 0; i < s.length; i++) { const k = s.key(i); out[k] = s.getItem(k); }
    return out;
  };
  const done = (req) => new Promise((ok, fail) => {
    req.onsuccess = () => ok(req.result);
    req.onerror = () => fail(req.error);
  });
  // Only what JSON keeps exactly: anything else would come back changed.
  const plain = (x, what) => {
    if (x === null || typeof x === "string" || typeof x === "boolean") return;
    if (typeof x === "number" && Number.isFinite(x)) return;
    if (Array.isArray(x)) { x.forEach((y) => plain(y, what)); return; }
    // A plain object from any realm: the sandbox's Object.prototype is
    // not the page's.
    const proto = typeof x === "object" ? Object.getPrototypeOf(x) : undefined;
    if (proto === null || (proto && Object.getPrototypeOf(proto) === null)) {
      for (const y of Object.values(x)) {
        if (y !== undefined) plain(y, what);
      }
      return;
    }
    const kind = x === undefined ? "undefined" : (x?.constructor?.name ?? typeof x);
    throw new Error(`${what} is a ${kind}, which a snapshot cannot keep`);
  };
  const names = (await indexedDB.databases()).map((d) => d.name).sort();
  const indexed_db = [];
  for (const name of names) {
    const db = await done(indexedDB.open(name));
    const storeNames = [...db.objectStoreNames].sort();
    const stores = [];
    if (storeNames.length) {
      const tx = db.transaction(storeNames, "readonly");
      const reads = storeNames.map((n) => {
        const s = tx.objectStore(n);
        return [s, done(s.getAllKeys()), done(s.getAll())];
      });
      for (const [s, keys, values] of reads) {
        const k = await keys, v = await values;
        stores.push({
          name: s.name,
          key_path: s.keyPath ?? null,
          auto_increment: s.autoIncrement,
          indexes: [...s.indexNames].sort().map((n) => {
            const ix = s.index(n);
            return { name: n, key_path: ix.keyPath ?? null, unique: ix.unique, multi_entry: ix.multiEntry };
          }),
          records: k.map((key, i) => {
            const where = `IndexedDB database ${name}, store ${s.name}, key ${String(key)}`;
            plain(key, `the key in ${where}`);
            plain(v[i], `the value in ${where}`);
            return { key, value: v[i] };
          }),
        });
      }
    }
    indexed_db.push({ name, version: db.version, stores });
    db.close();
  }
  return JSON.stringify({
    origin: "",
    local_storage: items(localStorage),
    session_storage: items(sessionStorage),
    indexed_db,
  });
}"#;

/// Writes one `SnapshotOrigin` (given as JSON text) into this origin's
/// storage, then resolves to `null`.
const WRITE_STORAGE: &str = r#"async (text) => {
  const o = JSON.parse(text);
  for (const [k, v] of Object.entries(o.local_storage)) localStorage.setItem(k, v);
  for (const [k, v] of Object.entries(o.session_storage)) sessionStorage.setItem(k, v);
  for (const d of o.indexed_db) {
    await new Promise((ok, fail) => {
      const open = indexedDB.open(d.name, d.version);
      open.onupgradeneeded = () => { try {
        const db = open.result;
        for (const s of d.stores) {
          const options = { autoIncrement: s.auto_increment };
          if (s.key_path !== null) options.keyPath = s.key_path;
          const store = db.createObjectStore(s.name, options);
          for (const ix of s.indexes) {
            store.createIndex(ix.name, ix.key_path, { unique: ix.unique, multiEntry: ix.multi_entry });
          }
        }
      } catch (e) { open.transaction.abort(); fail(e); } };
      open.onerror = () => fail(open.error);
      open.onblocked = () => fail(new Error(`database ${d.name} is open elsewhere`));
      open.onsuccess = () => { const db = open.result; try {
        if (!d.stores.length) { db.close(); ok(); return; }
        const tx = db.transaction(d.stores.map((s) => s.name), "readwrite");
        for (const s of d.stores) {
          const store = tx.objectStore(s.name);
          for (const r of s.records) {
            if (s.key_path === null) store.put(r.value, r.key); else store.put(r.value);
          }
        }
        tx.oncomplete = () => { db.close(); ok(); };
        tx.onabort = () => { db.close(); fail(tx.error ?? new Error(`writing ${d.name} was aborted`)); };
      } catch (e) { db.close(); fail(e); } };
    });
  }
  return "null";
}"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origins_are_scheme_host_and_port() {
        assert_eq!(
            origin_of("http://127.0.0.1:8080/a?b#c").as_deref(),
            Some("http://127.0.0.1:8080")
        );
        assert_eq!(
            origin_of("https://Example.com").as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            origin_of("https://u:p@x.test/").as_deref(),
            Some("https://x.test")
        );
        assert_eq!(origin_of("about:blank"), None);
        assert_eq!(origin_of("data:text/html,x"), None);
    }

    #[test]
    fn cookies_go_both_ways() {
        let bidi = json!({
            "name": "n", "value": {"type": "base64", "value": "AA=="}, "domain": "x.test",
            "path": "/", "httpOnly": true, "secure": true, "sameSite": "lax", "expiry": 99, "size": 3,
        });
        let c = cookie_from_bidi(&bidi, 40).unwrap();
        assert_eq!(c.encoding, Some(BodyEncoding::Base64));
        assert_eq!(c.same_site, SameSite::Lax);
        assert_eq!(c.expires_in, Some(59));
        let back = cookie_to_bidi(&c, 1000);
        assert_eq!(back["value"], bidi["value"]);
        assert_eq!(back["sameSite"], "lax");
        assert_eq!(back["expiry"], 1059);
    }

    #[test]
    fn the_time_a_cookie_has_left_does_not_say_how_fast_the_setup_ran() {
        let left = |secs: u64| {
            let bidi = json!({
                "name": "n", "value": {"type": "string", "value": "v"}, "domain": "x.test",
                "path": "/", "sameSite": "none", "expiry": 1000 + secs,
            });
            cookie_from_bidi(&bidi, 1000).unwrap().expires_in.unwrap()
        };
        for secs in [3601, 3600, 3599, 3585] {
            assert_eq!(left(secs), 3600, "{secs}");
        }
        for secs in [301, 300, 296] {
            assert_eq!(left(secs), 300, "{secs}");
        }
        for secs in [59, 1, 0] {
            assert_eq!(left(secs), secs);
        }
    }

    #[test]
    fn a_session_cookie_stays_one() {
        let bidi = json!({
            "name": "n", "value": {"type": "string", "value": "v"}, "domain": "x.test",
            "path": "/", "httpOnly": false, "secure": false, "sameSite": "none",
        });
        let c = cookie_from_bidi(&bidi, 40).unwrap();
        assert_eq!(c.expires_in, None);
        assert!(cookie_to_bidi(&c, 1000).get("expiry").is_none());
    }
}
