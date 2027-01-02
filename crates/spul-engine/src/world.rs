//! The `[world]` table of `spul.toml` (see `spec/world.md`), as the engine
//! reads it for each session, and the world each session's test runs in: the
//! table with the overrides that name the test applied. The clock, the seed
//! and the device are used. The network is read but not yet applied, and
//! so is `snapshot`: a client restores the snapshot a test starts from
//! with `snapshot.restore`.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

use serde::Deserialize;
use serde_json::{json, Value};
use spul_act::wall_ms;
use spul_daemon::{
    capability_denied,
    engine::{EngineResult, Session},
};
use spul_protocol::{
    protocol::Capability,
    services::{Service, ServicesConfig},
    timeline::ClockMode,
    tool::{ToolError, ToolResult},
    world::{ClockDecl, Fault, NetworkMode, World, DEFAULT_CLOCK_START, SOON_MS},
};
use spul_world::gate::Mode;

use crate::states::SavedState;

/// `spul.toml`, for the tables the engine reads. Other tables belong to
/// other parts of Spul (`[build]` to the build driver) and are ignored.
#[derive(Deserialize)]
struct Config {
    #[serde(default)]
    world: Option<World>,
}

/// The `[services]`, `[slices]` and `[databases]` tables of the repository
/// at `root`, empty when there are none. Read when a session needs them, so
/// a table that does not match `spec/services.schema.json` stops only the
/// sessions that run services.
pub(crate) fn services(root: &Path) -> ToolResult<ServicesConfig> {
    let path = root.join("spul.toml");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| ToolError::Internal(format!("cannot read {}: {e}", path.display())))?;
    let mut table: toml::Table =
        toml::from_str(&text).map_err(|e| ToolError::Internal(format!("bad spul.toml: {e}")))?;
    table.retain(|key, _| matches!(key, "services" | "slices" | "databases"));
    table
        .try_into()
        .map_err(|e| ToolError::Internal(format!("bad spul.toml: {e}")))
}

/// The services that `spul.toml` declares, by name. All of them, whatever
/// answers for each: a recording and its replay have the same browser.
pub(crate) fn declared(root: &Path) -> ToolResult<Vec<String>> {
    let services = services(root)?.services.unwrap_or_default();
    Ok(services.into_keys().collect())
}

/// The `[world]` table of the repository at `root`, or `None` when there
/// is no `spul.toml` or it has no `[world]`.
///
/// A `[world]` that does not match `spec/world.schema.json` is a tool
/// error. A `spul.toml` that is not TOML at all is one only if it seems to
/// have a `[world]` table: otherwise the engine starts as it would without
/// one, and the build driver reports the file when it reads its own table.
pub fn load(root: &Path) -> ToolResult<Option<World>> {
    let path = root.join("spul.toml");
    let text = match std::fs::read(&path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(ToolError::Internal(format!(
                "cannot read {}: {e}",
                path.display()
            )))
        }
    };
    let table: toml::Table = match toml::from_str(&text) {
        Ok(table) => table,
        Err(_) if !mentions_world(&text) => return Ok(None),
        Err(e) => return Err(ToolError::Internal(format!("bad spul.toml: {e}"))),
    };
    if !table.contains_key("world") {
        return Ok(None);
    }
    let config: Config = table
        .try_into()
        .map_err(|e| ToolError::Internal(format!("bad spul.toml: [world]: {e}")))?;
    Ok(config.world)
}

/// The `[world]` table of a repository, as it is now. A session or a check
/// reads it once, as it starts, so a change needs no restart and never
/// reaches one that is running.
pub(crate) struct Table {
    root: PathBuf,
    /// Whether there was one when it was last read.
    seen: AtomicBool,
}

impl Table {
    /// The table of the repository at `root`, which must be good.
    pub(crate) fn new(root: &Path) -> ToolResult<Table> {
        let table = Table {
            root: root.to_owned(),
            seen: AtomicBool::new(false),
        };
        table.now()?;
        Ok(table)
    }

    /// The table, checked. One that is gone is a tool error: an editor may
    /// be saving the file, and without a world nothing would gate a session,
    /// which could then pass on the real network.
    pub(crate) fn now(&self) -> ToolResult<Option<World>> {
        let world = load(&self.root)?;
        check(world.as_ref())?;
        if world.is_some() {
            self.seen.store(true, Ordering::SeqCst);
        } else if self.seen.load(Ordering::SeqCst) {
            return Err(ToolError::Internal(
                "spul.toml has no [world] table that can be read, and had one before: if it was \
                 taken out on purpose, restart the daemon"
                    .into(),
            ));
        }
        Ok(world)
    }
}

/// Each service's declared periodic work, by name, from the `[services]`
/// table of the repository at `root`. Best effort: a table that cannot be
/// read declares none here, and is reported where its services start.
pub(crate) fn periodic_work(root: &Path) -> BTreeMap<String, Vec<String>> {
    #[derive(Deserialize)]
    struct Declared {
        #[serde(default)]
        services: BTreeMap<String, Service>,
    }
    let declared = std::fs::read_to_string(root.join("spul.toml"))
        .ok()
        .and_then(|text| toml::from_str::<Declared>(&text).ok());
    let services = declared.map(|d| d.services).unwrap_or_default();
    services
        .into_iter()
        .filter_map(|(name, s)| Some((name, s.periodic?.into_iter().map(|p| p.name).collect())))
        .collect()
}

/// Whether TOML text that did not parse has a line that opens `[world]` or
/// one of its subtables, or sets a `world` key.
fn mentions_world(text: &str) -> bool {
    text.lines().map(str::trim_start).any(|line| {
        let key = match line.strip_prefix('[') {
            Some(rest) => rest.trim_start_matches('[').trim_start(),
            None => line,
        };
        key.strip_prefix("world")
            .is_some_and(|rest| rest.trim_start().starts_with([']', '.', '=']))
    })
}

/// The clock sessions run on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SessionClock {
    /// No `[world]`: time is real and the run records no clock events.
    Unset,
    /// `[world]` with `clock.mode = "real"`: time is real, and the run says
    /// so in its first clock event.
    Real,
    Virtual(ClockConfig),
}

/// A virtual clock as `[world]` declares it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ClockConfig {
    /// `clock.start`, as written.
    pub wall: String,
    /// `clock.start` as a `Date.now` value.
    pub start_ms: f64,
    pub seed: u32,
    /// `clock.soon_ms`.
    pub soon_ms: u32,
}

/// The clock `world` runs sessions on: virtual unless there is no
/// `[world]` or its `clock.mode` is `real`. A `clock.start` that is not an
/// RFC 3339 time is a tool error.
///
/// Overrides are not applied here: see [`for_session`].
pub(crate) fn clock(world: Option<&World>) -> ToolResult<SessionClock> {
    let Some(world) = world else {
        return Ok(SessionClock::Unset);
    };
    let decl = world.clock.clone().unwrap_or_default();
    if decl.mode == Some(ClockMode::Real) {
        return Ok(SessionClock::Real);
    }
    let wall = decl
        .start
        .unwrap_or_else(|| DEFAULT_CLOCK_START.to_string());
    let start_ms = start_ms(&wall)?;
    Ok(SessionClock::Virtual(ClockConfig {
        wall,
        start_ms,
        seed: world.seed.unwrap_or(0),
        soon_ms: decl.soon_ms.unwrap_or(SOON_MS),
    }))
}

/// A `clock.start` as a `Date.now` value, or a tool error naming it.
fn start_ms(wall: &str) -> ToolResult<f64> {
    wall_ms(wall).ok_or_else(|| {
        ToolError::Internal(format!(
            "spul.toml: [world] clock.start {wall:?} is not an RFC 3339 time, such as {DEFAULT_CLOCK_START}"
        ))
    })
}

/// Checks what of `world` would otherwise fail only when a session starts:
/// its clock and each override's. A real clock's too: an override that
/// turns the clock virtual for some tests uses the rest of it.
pub(crate) fn check(world: Option<&World>) -> ToolResult<()> {
    let Some(world) = world else { return Ok(()) };
    let overrides = world.overrides.iter().flatten();
    let clocks = overrides.map(|o| &o.clock).chain([&world.clock]);
    for clock in clocks.flatten() {
        if let Some(start) = &clock.start {
            start_ms(start)?;
        }
        if let Some(soon @ 1001..) = clock.soon_ms {
            return Err(ToolError::Internal(format!(
                "spul.toml: [world] clock.soon_ms {soon} is more than a second (1000)"
            )));
        }
    }
    let overrides = world.overrides.iter().flatten();
    let cookies = overrides.map(|o| &o.cookies).chain([&world.cookies]);
    for (name, value) in cookies.flatten().flatten() {
        if let Some(why) = spul_world::cookies::unfit(name, value) {
            return Err(ToolError::Internal(format!(
                "spul.toml: [world] cookies cannot have {name:?}: {why}"
            )));
        }
    }
    Ok(())
}

/// The world a session runs in: `world` with the overrides whose `tests`
/// glob matches the session's test applied, or none of them when the
/// session names no test.
pub(crate) fn for_session(world: Option<&World>, test: Option<&str>) -> Option<World> {
    let world = world?;
    Some(match test {
        Some(test) => spul_world::overrides::for_test(world, test),
        None => World {
            overrides: None,
            ..world.clone()
        },
    })
}

/// `world` for a session whose databases start with what `held` has: its
/// clock, if it is a virtual one, goes on from where it stood then.
pub(crate) fn from_held(world: Option<World>, held: Option<&Arc<SavedState>>) -> Option<World> {
    let Some(now_ms) = held.and_then(|held| held.left.clock_ms) else {
        return world;
    };
    let world = world?;
    let clock = ClockDecl {
        start: Some(crate::rfc3339_ms(now_ms)),
        ..world.clock.clone().unwrap_or_default()
    };
    Some(World {
        clock: Some(clock),
        ..world
    })
}

/// The slice whose services answer while the tape of a test in `world` is
/// recorded.
pub(crate) fn recorded_from(world: &World) -> Option<&str> {
    let named = world.tapes.as_ref().and_then(|t| t.slice.as_deref());
    named.or(world.slice.as_deref())
}

/// Checks that the slice `world` has its tapes recorded from is declared,
/// also in replay, which does not run it.
pub(crate) fn check_recorded_from(root: &Path, world: &World) -> ToolResult<()> {
    let Some(name) = world.tapes.as_ref().and_then(|t| t.slice.as_ref()) else {
        return Ok(());
    };
    let slices = services(root)?.slices.unwrap_or_default();
    if slices.contains_key(name) {
        return Ok(());
    }
    Err(ToolError::Internal(format!(
        "spul.toml: the test's world records its tape from slice {name}, which [slices] does \
         not declare"
    )))
}

/// A session's world, once the session was found to hold every capability
/// it needs.
pub(crate) struct Admitted {
    pub world: Option<World>,
    pub clock: SessionClock,
    /// The world's pass-through hosts, closed because the session was not
    /// granted `pass_through`: their requests are refused by name, like any
    /// undeclared request.
    pub closed: Vec<String>,
    /// Whether the session's tape is recorded.
    pub recording: bool,
    /// Whether the world is open, so nothing gates its network.
    pub open: bool,
}

/// Whether a declared fault could meet a request the browser makes.
fn faults_a_browser(world: &World) -> bool {
    const BROWSER: &str = "browser";
    world.faults.iter().flatten().any(|fault| match fault {
        Fault::Latency { matches, .. }
        | Fault::Drop { matches, .. }
        | Fault::Answer { matches, .. }
        | Fault::Reorder { matches, .. } => {
            matches.from.as_deref().map_or(true, |from| from == BROWSER)
        }
        Fault::Partition { between, .. } => between.iter().any(|side| side == BROWSER),
    })
}

/// Checks what `session` was granted against `world`, before anything
/// starts: a denial is the caller's to fix, not Spul's failure.
pub(crate) fn admit(
    session: &Session,
    world: Option<World>,
    tapes: Mode,
) -> EngineResult<Admitted> {
    let clock = clock(world.as_ref())?;
    // Better no run than one that passes without the faults it names.
    let browser = session.client == spul_protocol::protocol::SessionClient::Browser;
    // Not one that only records its tape in front of a slice: it could never
    // be replayed.
    let gated = |w: &World| w.slice.is_some() && w.network != Some(NetworkMode::Open);
    if browser
        && world
            .as_ref()
            .is_some_and(|w| faults_a_browser(w) && !gated(w))
    {
        let what = "faults on the requests of a browser with no slice behind its page";
        return Err(ToolError::NotImplemented(what).into());
    }
    let granted = |c: Capability| session.capabilities.contains(&c);
    let open = world
        .as_ref()
        .is_some_and(|w| w.network == Some(NetworkMode::Open));
    let uncontrolled = open || world.is_none();
    let real_clock = !matches!(clock, SessionClock::Virtual(_));
    // Without a world nothing is gated, so nothing is recorded.
    let recording = tapes == Mode::Record && world.is_some();
    // One denial names every capability the session lacks, in
    // Capability::ALL order, each with its reason.
    let needs = [
        (
            Capability::PassThrough,
            uncontrolled,
            if world.is_none() {
                "the repository's spul.toml has no [world], so every request goes to the \
                 real network"
            } else {
                "the session's world is open (network = \"open\"), so every request goes \
                 to the real network"
            },
        ),
        (
            Capability::Record,
            recording,
            "this daemon records tapes from the real network",
        ),
        (
            Capability::RealClock,
            real_clock,
            if world.is_none() {
                "the repository's spul.toml has no [world], so the session runs on a real \
                 clock"
            } else {
                "the session's world runs on a real clock"
            },
        ),
    ];
    let lacking: Vec<(Capability, &str)> = needs
        .into_iter()
        .filter(|&(c, needed, _)| needed && !granted(c))
        .map(|(c, _, why)| (c, why))
        .collect();
    if !lacking.is_empty() {
        let capabilities: Vec<Capability> = lacking.iter().map(|&(c, _)| c).collect();
        let why = lacking
            .iter()
            .map(|&(_, why)| why)
            .collect::<Vec<_>>()
            .join("; ");
        return Err(capability_denied(
            &capabilities,
            &session.capabilities,
            &why,
        ));
    }
    let mut closed = Vec::new();
    let world = world.map(|mut w| {
        if !granted(Capability::PassThrough) {
            closed = w.pass_through.take().unwrap_or_default();
        }
        // A fork or an open world is never taped, so it runs its own slice.
        if recording && !open && session.fork.is_none() {
            w.slice = recorded_from(&w).map(str::to_owned);
        }
        w
    });
    Ok(Admitted {
        world,
        clock,
        closed,
        recording,
        open,
    })
}

/// Refuses what of `world` a native app would not be held to: better no run
/// than one that says it was.
pub(crate) fn check_native(world: &World) -> ToolResult<()> {
    let what = if world.network != Some(NetworkMode::Open) {
        "a [world] for a native app whose network is not \"open\""
    } else if world.slice.is_some() {
        "a slice behind a native app"
    } else if world.device.is_some() {
        "a [world] device for a native app"
    } else if world.headers.is_some() {
        "headers on the requests of a native app"
    } else if world.cookies.is_some() {
        "cookies in a native app"
    } else if world.faults.iter().flatten().next().is_some() {
        "faults on the requests of a native app"
    } else if world.snapshot.is_some() {
        "starting a native app from a snapshot"
    } else {
        return Ok(());
    };
    Err(ToolError::NotImplemented(what))
}

/// The run's note that `closed` pass-through hosts are closed.
pub(crate) fn closed_hosts(closed: &[String], recording: bool) -> Value {
    json!({
        "level": "info",
        "source": "spul",
        "text": format!(
            "pass-through hosts {} are closed, so their requests are {}: the session was not \
             granted the pass_through capability",
            closed.join(", "),
            if recording { "recorded to the tape" } else { "refused by name" },
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn world(toml: &str) -> World {
        toml::from_str::<Config>(toml).unwrap().world.unwrap()
    }

    #[test]
    fn a_world_with_no_clock_runs_a_virtual_one_from_the_defaults() {
        let SessionClock::Virtual(clock) = clock(Some(&world("[world]\n"))).unwrap() else {
            panic!("a [world] with no clock is not virtual");
        };
        assert_eq!(clock.wall, DEFAULT_CLOCK_START);
        assert_eq!(clock.start_ms, 946_684_800_000.0);
        assert_eq!(clock.seed, 0);
    }

    #[test]
    fn a_real_clock_or_no_world_is_not_virtual() {
        assert_eq!(clock(None).unwrap(), SessionClock::Unset);
        let real = world("[world]\nclock = { mode = \"real\" }\n");
        assert_eq!(clock(Some(&real)).unwrap(), SessionClock::Real);
    }

    #[test]
    fn a_clock_says_how_soon_a_timer_must_fall_due_for_an_action_to_run_it() {
        let with = |soon: &str| {
            let world = world(&format!("[world]\nclock = {{ {soon} }}\n"));
            match clock(Some(&world)).unwrap() {
                SessionClock::Virtual(config) => config.soon_ms,
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(with(""), 300);
        assert_eq!(with("soon_ms = 0"), 0);
        assert_eq!(with("soon_ms = 1000"), 1000);
    }

    #[test]
    fn a_soon_ms_past_a_second_stops_the_engine_also_in_an_override() {
        for toml in [
            "[world]\nclock = { soon_ms = 1001 }\n",
            "[world]\n[[world.overrides]]\ntests = \"*\"\nclock = { soon_ms = 1001 }\n",
        ] {
            let error = check(Some(&world(toml))).unwrap_err().to_string();
            assert!(error.contains("clock.soon_ms 1001"), "{error}");
        }
    }

    #[test]
    fn a_cookie_no_browser_takes_as_it_is_stops_the_engine_also_in_an_override() {
        for toml in [
            "[world]\ncookies = { a = \"\u{e9}\" }\n",
            "[world]\n[[world.overrides]]\ntests = \"*\"\ncookies = { a = \"1; b=2\" }\n",
        ] {
            let error = check(Some(&world(toml))).unwrap_err().to_string();
            assert!(error.contains("cookies cannot have \"a\""), "{error}");
        }
    }

    #[test]
    fn no_spul_toml_means_no_world() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
        std::fs::write(dir.path().join("spul.toml"), "[build]\n").unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
    }

    #[test]
    fn a_spul_toml_that_does_not_parse_stops_the_engine_only_if_it_has_a_world() {
        let dir = tempfile::tempdir().unwrap();
        let toml = dir.path().join("spul.toml");
        std::fs::write(&toml, "[build\n").unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
        std::fs::write(&toml, "[worldly]\n[build\n").unwrap();
        assert_eq!(load(dir.path()).unwrap(), None);
        for text in [
            "[build\n[world]\n",
            "[world.fixtures.a]\nx = \n",
            "[[ world.overrides ]]\n=\n",
            "world = {\n",
        ] {
            std::fs::write(&toml, text).unwrap();
            assert!(load(dir.path()).is_err(), "{text:?}");
        }
    }

    #[test]
    fn a_world_that_does_not_match_the_schema_stops_the_engine() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("spul.toml"), "[world]\nclok = 1\n").unwrap();
        let err = load(dir.path()).unwrap_err();
        assert!(err.to_string().contains("clok"), "{err}");
    }

    #[test]
    fn a_fault_that_could_reach_a_browser_s_requests_is_told_apart() {
        let reaches = |fault: serde_json::Value| {
            let world: World = serde_json::from_value(json!({"faults": [fault]})).unwrap();
            faults_a_browser(&world)
        };
        for (fault, expected) in [
            (json!({"kind": "drop", "match": {"url": "*"}}), true),
            (
                json!({"kind": "drop", "match": {"url": "*", "from": "browser"}}),
                true,
            ),
            (
                json!({"kind": "latency", "ms": 1, "match": {"url": "*", "from": "cart"}}),
                false,
            ),
            (
                json!({"kind": "partition", "between": ["browser", "cart"]}),
                true,
            ),
            (
                json!({"kind": "partition", "between": ["cart", "pricing"]}),
                false,
            ),
        ] {
            assert_eq!(reaches(fault.clone()), expected, "{fault}");
        }
        assert!(!faults_a_browser(&World::default()));
    }
}
