//! The world a test runs in: the `[world]` table of `spul.toml` and the
//! tape file format. Mirrors `spec/world.schema.json`; see `spec/world.md`.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::services::DatabaseEngine;

pub use crate::timeline::ClockMode;

/// The `[world]` table of `spul.toml`. Every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct World {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<NetworkMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixtures: Option<BTreeMap<String, Fixture>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tapes: Option<TapesDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_through: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polls: Option<Vec<RequestMatch>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<Device>,
    /// Headers the app's servers get with each request of the browser, by
    /// name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    /// Cookies the browser has as the app opens, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookies: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshots: Option<BTreeMap<String, SnapshotDecl>>,
    /// The snapshot each test starts from: a key of `snapshots`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    /// The slice whose services run for real: a key of `[slices]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slice: Option<String>,
    /// Faults the world injects, in order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faults: Option<Vec<Fault>>,
    /// What is never written. Holds for the whole repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redact: Option<Redact>,
    /// Applied in order: a later override wins field by field, and
    /// fixtures merge by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overrides: Option<Vec<WorldOverride>>,
}

/// Changes for the tests whose names match the glob in `tests`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldOverride {
    pub tests: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixtures: Option<BTreeMap<String, Fixture>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tapes: Option<TapesDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass_through: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polls: Option<Vec<RequestMatch>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockDecl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<Device>,
    /// Headers the app's servers get with each request of the browser, by
    /// name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    /// Cookies the browser has as the app opens, by name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookies: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slice: Option<String>,
    /// Replaces the table's list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub faults: Option<Vec<Fault>>,
}

/// Which calls a fault touches: a method and URL glob, narrowed to calls
/// made by `browser` or one service when `from` is given.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FaultMatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

/// One declared fault. See `spec/world.md`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Fault {
    /// Each matching call is answered `ms` later on the world's clock.
    Latency {
        #[serde(rename = "match")]
        matches: FaultMatch,
        ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_start: Option<bool>,
    },
    /// The first `times` matching calls (all without it) fail as a reset
    /// connection.
    Drop {
        #[serde(rename = "match")]
        matches: FaultMatch,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        times: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_start: Option<bool>,
    },
    /// The first `times` matching calls (all without it) get this answer
    /// before they reach the receiver. At most one of `body` and `json`.
    Answer {
        #[serde(rename = "match")]
        matches: FaultMatch,
        status: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        headers: Option<BTreeMap<String, String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        /// Any JSON value, `null` included.
        #[serde(
            default,
            deserialize_with = "present",
            skip_serializing_if = "Option::is_none"
        )]
        json: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        times: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_start: Option<bool>,
    },
    /// Up to `window` matching calls in flight together are answered in an
    /// order drawn from the seed.
    Reorder {
        #[serde(rename = "match")]
        matches: FaultMatch,
        window: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_start: Option<bool>,
    },
    /// The two sides (`browser` or service names) cannot reach each other.
    Partition {
        between: [String; 2],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        from_start: Option<bool>,
    },
}

impl Fault {
    /// Whether it also meets the calls that services make while the slice
    /// starts, and not only those from when it is ready.
    pub fn from_start(&self) -> bool {
        let (Fault::Latency { from_start, .. }
        | Fault::Drop { from_start, .. }
        | Fault::Answer { from_start, .. }
        | Fault::Reorder { from_start, .. }
        | Fault::Partition { from_start, .. }) = self;
        *from_start == Some(true)
    }

    /// What is wrong with how the fields are put together, which the schema
    /// refuses too.
    pub fn problem(&self) -> Option<&'static str> {
        let Fault::Answer {
            status, body, json, ..
        } = self
        else {
            return None;
        };
        if !(200..=599).contains(status) {
            return Some("an answer's status is from 200 to 599");
        }
        if body.is_some() && json.is_some() {
            return Some("an answer has at most one of body and json");
        }
        None
    }
}

/// Values Spul replaces with [`REDACTED`] at capture: header values by
/// name, URL query parameters by name, and JSON and form body fields (a
/// name anywhere, or a dotted path from the root). See `spec/world.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Redact {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<Vec<String>>,
    /// For a redacted request header, the environment variable whose
    /// value `contract.check` sends in its place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<String>>,
}

/// What a redacted header value or field holds.
pub const REDACTED: &str = "spul:redacted";

/// Whether the network is gated (the default) or open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    Gated,
    Open,
}

/// Which requests a fixture answers or a poll covers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestMatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// A URL glob: `*` matches any run of characters.
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    #[serde(rename = "match")]
    pub matches: RequestMatch,
    pub response: FixtureResponse,
}

/// At most one of `body`, `json`, `file` and `dir`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixtureResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Any JSON value, `null` included.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub json: Option<Value>,
    /// A path relative to the directory of `spul.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// A directory a bundler wrote, relative to the directory of
    /// `spul.toml`, served as a static host serves it. A fixture with `dir`
    /// does not match a request it has no file for (see `spec/world.md`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// The path `dir` is served under; `/` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base: Option<String>,
    /// The file in `dir` that answers a page load of a path that names no
    /// file, such as a single-page app's `index.html`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<String>,
    /// Paths that never get the fallback, where `*` matches any run of
    /// characters, such as `/api/*`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub except: Option<Vec<String>>,
}

impl FixtureResponse {
    /// What is wrong with how the fields are put together, which the schema
    /// refuses too.
    pub fn problem(&self) -> Option<&'static str> {
        let bodies = [
            self.body.is_some(),
            self.json.is_some(),
            self.file.is_some(),
            self.dir.is_some(),
        ];
        if bodies.into_iter().filter(|b| *b).count() > 1 {
            return Some("a response has at most one of body, json, file and dir");
        }
        if self.dir.is_some() && self.status.is_some() {
            return Some("a response with dir cannot have a status");
        }
        if self.dir.is_none() && (self.base.is_some() || self.fallback.is_some()) {
            return Some("base and fallback need dir");
        }
        if self.fallback.is_none() && self.except.is_some() {
            return Some("except needs fallback");
        }
        None
    }
}

/// Keeps a present `null` as `Some(Value::Null)`.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
    Value::deserialize(d).map(Some)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapesDecl {
    /// Defaults to `tapes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// The slice whose services answer while a tape is recorded. Defaults
    /// to the world's `slice`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slice: Option<String>,
    /// What a replayed request that differs from the taped one does.
    /// Defaults to [`TapedRequests::Report`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<TapedRequests>,
    /// Body fields that are not compared with the tape's, named as in
    /// [`Redact::fields`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub varies: Option<Vec<String>>,
}

/// What a replayed request that differs from the taped one does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TapedRequests {
    /// The run says so.
    Report,
    /// The test fails.
    Fail,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockDecl {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<ClockMode>,
    /// RFC 3339; defaults to 2000-01-01T00:00:00Z.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<String>,
    /// How soon a timer the page sets must fall due for an action to run it
    /// before it settles. Defaults to [`SOON_MS`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soon_ms: Option<u32>,
}

/// The default of [`ClockDecl::soon_ms`]: long enough for the timers that
/// libraries use to gather work and for the 300 ms that React leaves between
/// two parts of a page.
pub const SOON_MS: u32 = 300;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<Viewport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_scheme: Option<ColorScheme>,
    /// Whether the person prefers less motion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reduced_motion: Option<bool>,
    /// What the browser says it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_agent: Option<String>,
    /// A touch screen: a tap is a finger's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub touch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<Location>,
    /// What the person answers when the app asks, by the permission's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permissions: Option<BTreeMap<String, PermissionAnswer>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorScheme {
    Light,
    Dark,
}

impl ColorScheme {
    pub fn name(self) -> &'static str {
        match self {
            ColorScheme::Light => "light",
            ColorScheme::Dark => "dark",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionAnswer {
    Granted,
    Denied,
}

impl PermissionAnswer {
    pub fn name(self) -> &'static str {
        match self {
            PermissionAnswer::Granted => "granted",
            PermissionAnswer::Denied => "denied",
        }
    }
}

/// Where the device is, in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Location {
    pub latitude: f64,
    pub longitude: f64,
    /// In metres; 1 when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accuracy: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_pixel_ratio: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SnapshotDecl {
    /// A module path relative to `spul.toml`, optionally `#export`.
    pub setup: String,
    /// Keys of `[databases]` the snapshot captures with the browser state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub databases: Option<Vec<String>>,
}

/// One test's recorded traffic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tape {
    /// Always 1.
    pub version: u32,
    pub test: String,
    pub recorded_at: String,
    pub entries: Vec<TapeEntry>,
}

/// The service that answered a tape entry, the dependency hash of the code
/// of the slice it was recorded in, and whether a person has accepted it.
/// The schema requires `accepted_by` exactly when the status is accepted;
/// that is not checked here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapeProvenance {
    pub service: String,
    pub code: String,
    pub status: TapeStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_by: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TapeStatus {
    /// Re-recorded since its code changed, and not yet accepted.
    Provisional,
    Accepted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapeEntry {
    /// For an entry a service answered: where it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provenance: Option<TapeProvenance>,
    pub request: TapeRequest,
    pub response: TapeResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapeRequest {
    pub method: String,
    pub url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<TapeHeaders>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<BodyEncoding>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TapeResponse {
    pub status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<TapeHeaders>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<BodyEncoding>,
}

/// How a tape body is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyEncoding {
    Utf8,
    Base64,
}

/// A tape's headers, by lower-case name.
pub type TapeHeaders = BTreeMap<String, HeaderValue>;

/// One header value, or each value of a header sent more than once (such
/// as `set-cookie`), in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum HeaderValue {
    One(String),
    Many(Vec<String>),
}

/// The wall time a virtual clock starts at when `[world]` gives none.
pub const DEFAULT_CLOCK_START: &str = "2000-01-01T00:00:00Z";

/// A snapshot's `inputs`: the setup function's dependency hash folded
/// with the test's device, clock and seed, since each can change what the
/// setup function stores. `sha256:<hex>` of the lines
/// `spul.snapshot-inputs.v1`, `setup=<hash>`, `locale=..`, `timezone=..`,
/// `viewport=<w>x<h>[@<dpr>]`, one for each other device field that is given,
/// `clock=<mode>@<start>` and `seed=<n>`,
/// joined by newlines, with absent device fields empty and the clock and
/// seed at their defaults. See `spec/world.md`.
pub fn snapshot_inputs(
    setup_hash: &str,
    device: Option<&Device>,
    clock: Option<&ClockDecl>,
    seed: Option<u32>,
    headers: Option<&BTreeMap<String, String>>,
    cookies: Option<&BTreeMap<String, String>>,
) -> String {
    use sha2::{Digest, Sha256};
    let device = device.cloned().unwrap_or_default();
    let viewport = device.viewport.map_or(String::new(), |v| {
        let dpr = v
            .device_pixel_ratio
            .map_or(String::new(), |d| format!("@{d}"));
        format!("{}x{}{dpr}", v.width, v.height)
    });
    let clock = clock.cloned().unwrap_or_default();
    let mode = match clock.mode.unwrap_or(ClockMode::Virtual) {
        ClockMode::Virtual => "virtual",
        ClockMode::Real => "real",
    };
    let start = clock.start.as_deref().unwrap_or(DEFAULT_CLOCK_START);
    let soon = clock.soon_ms.unwrap_or(SOON_MS);
    let mut lines = vec![
        "spul.snapshot-inputs.v1".to_string(),
        format!("setup={setup_hash}"),
        format!("locale={}", device.locale.unwrap_or_default()),
        format!("timezone={}", device.timezone.unwrap_or_default()),
        format!("viewport={viewport}"),
    ];
    // Only where given, so that the snapshots of before keep their ids.
    lines.extend(
        device
            .color_scheme
            .map(|s| format!("color_scheme={}", s.name())),
    );
    lines.extend(device.reduced_motion.map(|r| format!("reduced_motion={r}")));
    lines.extend(device.user_agent.map(|ua| format!("user_agent={ua}")));
    lines.extend(device.touch.map(|t| format!("touch={t}")));
    lines.extend(device.location.map(|l| {
        let accuracy = l.accuracy.unwrap_or(1.0);
        format!("location={},{},{accuracy}", l.latitude, l.longitude)
    }));
    for (name, answer) in device.permissions.iter().flatten() {
        lines.push(format!("permission={name}:{}", answer.name()));
    }
    let headers = headers.into_iter().flatten();
    let headers: BTreeMap<_, _> = headers.map(|(k, v)| (k.to_ascii_lowercase(), v)).collect();
    for (name, value) in headers {
        lines.push(format!("header={name}:{value}"));
    }
    for (name, value) in cookies.into_iter().flatten() {
        lines.push(format!("cookie={name}={value}"));
    }
    lines.push(format!("clock={mode}@{start}+{soon}"));
    lines.push(format!("seed={}", seed.unwrap_or(0)));
    let text = lines.join("\n");
    let hex: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

fn sha256_of(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let hex: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("sha256:{hex}")
}

/// A database's inputs: `sha256:<hex>` of `spul.database-inputs.v1`,
/// `migrations=<hash>` and `seed=<hash, or empty>`, joined by newlines.
/// See `spec/world.md`.
pub fn database_inputs(migrations_hash: &str, seed_hash: Option<&str>) -> String {
    sha256_of(&format!(
        "spul.database-inputs.v1\nmigrations={migrations_hash}\nseed={}",
        seed_hash.unwrap_or_default()
    ))
}

/// The inputs of a Redis database, which starts empty: `sha256:<hex>` of
/// `spul.database-inputs.v1` and `engine=redis`, joined by a newline. See
/// `spec/world.md`.
pub fn redis_inputs() -> String {
    sha256_of("spul.database-inputs.v1\nengine=redis")
}

/// The inputs of a database of `engine`. Those of Postgres and Redis are
/// [`database_inputs`] and [`redis_inputs`]. Any other's: `sha256:<hex>` of
/// `spul.database-inputs.v1`, `engine=<name>`, `migrations=<hash, or empty>`
/// and `seed=<hash, or empty>`, joined by newlines. See `spec/world.md`.
pub fn engine_inputs(
    engine: DatabaseEngine,
    migrations_hash: Option<&str>,
    seed_hash: Option<&str>,
) -> String {
    let built = migrations_hash.unwrap_or_default();
    match engine {
        DatabaseEngine::Postgres => return database_inputs(built, seed_hash),
        DatabaseEngine::Redis => return redis_inputs(),
        DatabaseEngine::Mongodb
        | DatabaseEngine::Mysql
        | DatabaseEngine::Mariadb
        | DatabaseEngine::Sqlite => {}
    }
    sha256_of(&format!(
        "spul.database-inputs.v1\nengine={}\nmigrations={}\nseed={}",
        engine.name(),
        built,
        seed_hash.unwrap_or_default()
    ))
}

/// A snapshot's inputs with the databases it captures folded in:
/// `sha256:<hex>` of `spul.snapshot-databases.v1`, `inputs=<inputs>`, then
/// `<name>=<database inputs>` for each database by name, joined by
/// newlines. Names must be distinct. See `spec/world.md`.
pub fn fold_databases(inputs: &str, databases: &[(&str, &str)]) -> String {
    let mut databases = databases.to_vec();
    databases.sort();
    let mut lines = vec![
        "spul.snapshot-databases.v1".to_string(),
        format!("inputs={inputs}"),
    ];
    lines.extend(
        databases
            .iter()
            .map(|(name, hash)| format!("{name}={hash}")),
    );
    sha256_of(&lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_response_whose_fields_do_not_go_together_says_so() {
        let problem = |response: serde_json::Value| {
            serde_json::from_value::<FixtureResponse>(response)
                .unwrap()
                .problem()
        };
        use serde_json::json;
        for good in [
            json!({}),
            json!({ "json": null, "status": 404 }),
            json!({ "dir": "dist", "base": "/shop/", "fallback": "index.html", "except": ["/api/*"] }),
        ] {
            assert_eq!(problem(good.clone()), None, "{good}");
        }
        for bad in [
            json!({ "dir": "dist", "file": "dist/index.html" }),
            json!({ "body": "", "json": null }),
            json!({ "dir": "dist", "status": 404 }),
            json!({ "file": "dist/index.html", "fallback": "index.html" }),
            json!({ "base": "/shop/" }),
            json!({ "dir": "dist", "except": ["/api/*"] }),
        ] {
            assert!(problem(bad.clone()).is_some(), "{bad}");
        }
    }
}
