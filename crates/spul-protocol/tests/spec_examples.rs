//! Every example under `spec/examples` must validate against its schema
//! definition and survive a round trip through the Rust types unchanged.
//! Every example under `spec/examples/invalid` must be rejected.

use std::path::{Path, PathBuf};

use serde::{de::DeserializeOwned, Serialize};
use serde_json::{json, Value};
use spul_protocol::{
    performance::{BudgetResult, BudgetsConfig, Gate, Unit},
    protocol::{
        ActPerformParams, ActPerformResult, AssertHistoryParams, ClockAdvanceParams,
        ClockAdvanceResult, ClockState, ContractCheckParams, ContractCheckResult, DivergeParams,
        DivergeResult, GraphGapsParams, GraphGapsResult, HandleReadParams, HandleReadResult,
        Locator, Node, ProbeChoice, ProbeClockConfig, ProbeClockState, ProbeCommand, ProbeFilling,
        ProbeFrame, ProbeHitTest, ProbeMessage, ProbeSnapshot, ProbeWheel, Request,
        RequestListParams, RequestListResult, Response, RunResult, ServiceProbeCommand,
        ServiceProbeMessage, SessionEndParams, SessionForkParams, SessionForkResult,
        SessionNewParams, SessionNewResult, SessionPromoteParams, SessionPromoteResult,
        SnapshotInfo, SnapshotKey, SnapshotRestoreParams, SnapshotSaveParams, SnapshotState,
        TreeDiff, TreeGetResult,
    },
    services::{Service, ServicesConfig},
    skills::{SkillHeader, Subagent, BLOCK_MARKERS},
    timeline::{ClockBody, Event, NetworkBody, Origin, Run, ServiceBody, SnapshotRestoredBody},
    world::{Tape, World},
};

fn spec_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec")
}

fn read_json(path: &Path) -> Value {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Serves the spec files from disk so cross-file `$ref`s resolve offline.
struct SpecFiles;

impl jsonschema::Retrieve for SpecFiles {
    fn retrieve(
        &self,
        uri: &jsonschema::Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        let file = uri
            .as_str()
            .strip_prefix("https://spul.dev/spec/")
            .ok_or_else(|| format!("unknown schema {}", uri.as_str()))?;
        Ok(read_json(&spec_dir().join(file)))
    }
}

fn validator(schema: &str, def: &str) -> jsonschema::Validator {
    let root = serde_json::json!({
        "$ref": format!("https://spul.dev/spec/{schema}.schema.json#/$defs/{def}")
    });
    jsonschema::options()
        .with_retriever(SpecFiles)
        .build(&root)
        .unwrap_or_else(|e| panic!("cannot build validator for {schema}#{def}: {e}"))
}

fn roundtrip_as<T: Serialize + DeserializeOwned>(value: &Value) -> Value {
    let typed: T = serde_json::from_value(value.clone()).expect("deserialize into Rust type");
    serde_json::to_value(typed).expect("serialize back to JSON")
}

fn roundtrip(def: &str, value: &Value) -> Value {
    match def {
        "Request" => roundtrip_as::<Request>(value),
        "Response" => roundtrip_as::<Response>(value),
        "Locator" => roundtrip_as::<Locator>(value),
        "ActPerformParams" => roundtrip_as::<ActPerformParams>(value),
        "AssertStateParams" => roundtrip_as::<spul_protocol::protocol::AssertStateParams>(value),
        "Node" => roundtrip_as::<Node>(value),
        "TreeDiff" => roundtrip_as::<TreeDiff>(value),
        "ProbeMessage" => roundtrip_as::<ProbeMessage>(value),
        "ProbeCommand" => roundtrip_as::<ProbeCommand>(value),
        "ProbeFrame" => roundtrip_as::<ProbeFrame>(value),
        "ProbeSnapshot" => roundtrip_as::<ProbeSnapshot>(value),
        "ProbeChoice" => roundtrip_as::<ProbeChoice>(value),
        "ProbeFilling" => roundtrip_as::<ProbeFilling>(value),
        "ProbeHitTest" => roundtrip_as::<ProbeHitTest>(value),
        "ProbeWheel" => roundtrip_as::<ProbeWheel>(value),
        "ActPerformResult" => roundtrip_as::<ActPerformResult>(value),
        "TreeGetResult" => roundtrip_as::<TreeGetResult>(value),
        "AssertHistoryParams" => roundtrip_as::<AssertHistoryParams>(value),
        "BuildRunParams" => roundtrip_as::<spul_protocol::protocol::BuildRunParams>(value),
        "RequestListParams" => roundtrip_as::<RequestListParams>(value),
        "RequestListResult" => roundtrip_as::<RequestListResult>(value),
        "RunResult" => roundtrip_as::<RunResult>(value),
        "AssertResult" => roundtrip_as::<spul_protocol::protocol::AssertResult>(value),
        "ClockAdvanceParams" => roundtrip_as::<ClockAdvanceParams>(value),
        "ClockAdvanceResult" => roundtrip_as::<ClockAdvanceResult>(value),
        "ClockState" => roundtrip_as::<ClockState>(value),
        "ProbeClockConfig" => roundtrip_as::<ProbeClockConfig>(value),
        "ProbeClockState" => roundtrip_as::<ProbeClockState>(value),
        "SnapshotKey" => roundtrip_as::<SnapshotKey>(value),
        "DivergeParams" => roundtrip_as::<DivergeParams>(value),
        "SessionNewParams" => roundtrip_as::<SessionNewParams>(value),
        "SessionEndParams" => roundtrip_as::<SessionEndParams>(value),
        "DivergeResult" => roundtrip_as::<DivergeResult>(value),
        "SnapshotSaveParams" => roundtrip_as::<SnapshotSaveParams>(value),
        "SnapshotRestoreParams" => roundtrip_as::<SnapshotRestoreParams>(value),
        "SnapshotInfo" => roundtrip_as::<SnapshotInfo>(value),
        "SessionNewResult" => roundtrip_as::<SessionNewResult>(value),
        "SnapshotState" => roundtrip_as::<SnapshotState>(value),
        "Event" => roundtrip_as::<Event>(value),
        "Run" => roundtrip_as::<Run>(value),
        "NetworkBody" => roundtrip_as::<NetworkBody>(value),
        "ClockBody" => roundtrip_as::<ClockBody>(value),
        "SnapshotRestoredBody" => roundtrip_as::<SnapshotRestoredBody>(value),
        "SpanBody" => roundtrip_as::<spul_protocol::timeline::SpanBody>(value),
        "HttpSentBody" => roundtrip_as::<spul_protocol::timeline::HttpSentBody>(value),
        "ComponentMountedBody" => {
            roundtrip_as::<spul_protocol::timeline::ComponentMountedBody>(value)
        }
        "Origin" => roundtrip_as::<Origin>(value),
        "ContractCheckParams" => roundtrip_as::<ContractCheckParams>(value),
        "HandleReadParams" => roundtrip_as::<HandleReadParams>(value),
        "HandleReadResult" => roundtrip_as::<HandleReadResult>(value),
        "SessionForkParams" => roundtrip_as::<SessionForkParams>(value),
        "SessionForkResult" => roundtrip_as::<SessionForkResult>(value),
        "SessionPromoteParams" => roundtrip_as::<SessionPromoteParams>(value),
        "SessionPromoteResult" => roundtrip_as::<SessionPromoteResult>(value),
        "GraphGapsParams" => roundtrip_as::<GraphGapsParams>(value),
        "GraphGapsResult" => roundtrip_as::<GraphGapsResult>(value),
        "ContractCheckResult" => roundtrip_as::<ContractCheckResult>(value),
        "ServiceBody" => roundtrip_as::<ServiceBody>(value),
        "ServiceProbeMessage" => roundtrip_as::<ServiceProbeMessage>(value),
        "ServiceProbeCommand" => roundtrip_as::<ServiceProbeCommand>(value),
        "ServicesConfig" => roundtrip_as::<ServicesConfig>(value),
        "Service" => roundtrip_as::<Service>(value),
        "World" => roundtrip_as::<World>(value),
        "Tape" => roundtrip_as::<Tape>(value),
        "HttpSendParams" => roundtrip_as::<spul_protocol::protocol::HttpSendParams>(value),
        "HttpSendResult" => roundtrip_as::<spul_protocol::protocol::HttpSendResult>(value),
        "ComponentMountParams" => {
            roundtrip_as::<spul_protocol::protocol::ComponentMountParams>(value)
        }
        "ComponentMountResult" => {
            roundtrip_as::<spul_protocol::protocol::ComponentMountResult>(value)
        }
        "BudgetsConfig" => roundtrip_as::<BudgetsConfig>(value),
        "Result" => roundtrip_as::<BudgetResult>(value),
        "SkillHeader" => roundtrip_as::<SkillHeader>(value),
        "Subagent" => roundtrip_as::<Subagent>(value),
        "ComponentsConfig" => roundtrip_as::<spul_protocol::components::ComponentsConfig>(value),
        "AppLifecycleParams" => roundtrip_as::<spul_protocol::protocol::AppLifecycleParams>(value),
        "AppLifecycleResult" => roundtrip_as::<spul_protocol::protocol::AppLifecycleResult>(value),
        "LifecycleBody" => roundtrip_as::<spul_protocol::timeline::LifecycleBody>(value),
        other => panic!("no Rust type registered for {other}; add it to roundtrip()"),
    }
}

/// JSON does not distinguish 300 from 300.0, so neither does the comparison.
fn numbers_as_f64(value: Value) -> Value {
    match value {
        Value::Number(n) => serde_json::json!(n.as_f64().expect("finite number")),
        Value::Array(items) => Value::Array(items.into_iter().map(numbers_as_f64).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| (k, numbers_as_f64(v)))
                .collect(),
        ),
        other => other,
    }
}

fn examples(dir: &Path) -> Vec<(String, Value, PathBuf)> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|p| {
            let file = p.file_name().unwrap().to_string_lossy().to_string();
            (file, read_json(&p), p)
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!out.is_empty(), "no examples in {}", dir.display());
    out
}

fn check_valid(schema: &str) {
    for (file, value, _) in examples(&spec_dir().join("examples").join(schema)) {
        let def = file.split('.').next().unwrap();
        let v = validator(schema, def);
        let errors: Vec<String> = v.iter_errors(&value).map(|e| e.to_string()).collect();
        assert!(errors.is_empty(), "{schema}/{file} is invalid: {errors:#?}");
        assert_eq!(
            numbers_as_f64(roundtrip(def, &value)),
            numbers_as_f64(value),
            "{schema}/{file} changed in a round trip"
        );
    }
}

#[test]
fn protocol_examples_are_valid_and_round_trip() {
    check_valid("protocol");
}

#[test]
fn timeline_examples_are_valid_and_round_trip() {
    check_valid("timeline");
}

#[test]
fn world_examples_are_valid_and_round_trip() {
    check_valid("world");
}

#[test]
fn services_examples_are_valid_and_round_trip() {
    check_valid("services");
}

#[test]
fn components_examples_are_valid_and_round_trip() {
    check_valid("components");
}

#[test]
fn skills_examples_are_valid_and_round_trip() {
    check_valid("skills");
}

#[test]
fn performance_examples_are_valid_and_round_trip() {
    check_valid("performance");
}

/// `budgets.toml` is written in TOML. Its TOML twin must parse to the same
/// value as the JSON example, and into the Rust types.
#[test]
fn the_budget_file_in_toml_matches_its_json_example() {
    let dir = spec_dir().join("examples/performance");
    let text = std::fs::read_to_string(dir.join("BudgetsConfig.spul.toml")).unwrap();
    let doc: toml::Table = toml::from_str(&text).expect("BudgetsConfig.spul.toml parses");
    let from_toml = numbers_as_f64(serde_json::to_value(&doc).unwrap());
    assert_eq!(
        from_toml,
        numbers_as_f64(read_json(&dir.join("BudgetsConfig.spul.json")))
    );
    let typed: BudgetsConfig = doc.try_into().expect("the file fits BudgetsConfig");
    assert_eq!(
        numbers_as_f64(serde_json::to_value(typed).unwrap()),
        from_toml
    );
}

#[test]
fn the_units_and_gates_match_the_schema() {
    let schema = read_json(&spec_dir().join("performance.schema.json"));
    let defs = &schema["$defs"];
    assert_eq!(defs["Unit"]["enum"], serde_json::json!(Unit::ALL));
    assert_eq!(defs["Gate"]["enum"], serde_json::json!(Gate::ALL));
}

/// A limit is one number wherever the budget is measured, or one for each
/// place. A budget with no limit has none anywhere.
#[test]
fn a_budget_gives_its_limit_for_a_place() {
    let config: BudgetsConfig = serde_json::from_value(read_json(
        &spec_dir().join("examples/performance/BudgetsConfig.spul.json"),
    ))
    .unwrap();
    let limit = |id: &str, on| config.budgets[id].limit_on(on);
    assert_eq!(limit("tap-round-trips", Some("firefox")), Some(12.0));
    assert_eq!(limit("tap-round-trips", Some("ios")), None);
    assert_eq!(limit("tap-round-trips", None), None);
    assert_eq!(limit("tap-to-settled", Some("firefox")), Some(50.0));
    assert_eq!(limit("tap-to-settled", Some("ios")), None);
    assert_eq!(limit("slowest-ci-job", None), Some(600_000.0));
    assert_eq!(limit("warm-memory", Some("chrome")), None);
    assert!(config.budgets["tap-round-trips"].blocks());
    assert!(!config.budgets["tap-to-settled"].blocks());
}

/// The schema cannot say that a limit's places are ones its budget is
/// measured on. Without this check a misspelt one would switch its gate off.
#[test]
fn a_limit_for_a_place_the_budget_is_not_measured_is_a_problem() {
    let mut value = read_json(&spec_dir().join("examples/performance/BudgetsConfig.spul.json"));
    let config: BudgetsConfig = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(config.problems(), Vec::<String>::new());
    value["budgets"]["tap-round-trips"]["limit"] = serde_json::json!({"chrmoe": 9});
    let config: BudgetsConfig = serde_json::from_value(value).unwrap();
    assert_eq!(
        config.problems(),
        ["budgets.tap-round-trips: limit names chrmoe, which is not in on"]
    );
}

/// A result names the place its budget's `on` lists: the browser on the web,
/// the platform elsewhere, and nowhere when no app ran.
#[test]
fn a_result_says_where_it_was_measured() {
    let on = |file: &str| {
        let result: BudgetResult = serde_json::from_value(read_json(
            &spec_dir().join("examples/performance").join(file),
        ))
        .unwrap();
        result.on().map(str::to_owned)
    };
    assert_eq!(on("Result.tap-on-chrome.json").as_deref(), Some("chrome"));
    assert_eq!(on("Result.reset-on-a-mac.json").as_deref(), Some("ios"));
    assert_eq!(on("Result.no-app.json"), None);
}

/// A subagent's source is written in TOML. Its TOML twin must parse to the
/// same value as the JSON example, and into the Rust types.
#[test]
fn a_subagent_in_toml_matches_its_json_example() {
    let dir = spec_dir().join("examples/skills");
    let text = std::fs::read_to_string(dir.join("Subagent.flake-investigator.toml")).unwrap();
    let doc: toml::Table = toml::from_str(&text).expect("Subagent.flake-investigator.toml parses");
    let from_toml = serde_json::to_value(&doc).unwrap();
    assert_eq!(
        from_toml,
        read_json(&dir.join("Subagent.flake-investigator.json"))
    );
    let typed: Subagent = doc.try_into().expect("the source fits Subagent");
    assert_eq!(serde_json::to_value(typed).unwrap(), from_toml);
}

#[test]
fn the_block_markers_match_the_schema() {
    let schema = read_json(&spec_dir().join("skills.schema.json"));
    assert_eq!(
        schema["$defs"]["BlockMarkers"]["const"],
        serde_json::json!(BLOCK_MARKERS)
    );
}

/// The `[components]` table is written in TOML. Its TOML twin must parse to
/// the same value as the JSON example, and into the Rust types.
#[test]
fn the_components_table_in_toml_matches_its_json_example() {
    let dir = spec_dir().join("examples/components");
    let text = std::fs::read_to_string(dir.join("ComponentsConfig.liveview.toml")).unwrap();
    let doc: toml::Table = toml::from_str(&text).expect("ComponentsConfig.liveview.toml parses");
    let from_toml = serde_json::to_value(&doc).unwrap();
    assert_eq!(
        from_toml,
        read_json(&dir.join("ComponentsConfig.liveview.json"))
    );
    let typed: spul_protocol::components::ComponentsConfig =
        doc.try_into().expect("the table fits ComponentsConfig");
    assert_eq!(serde_json::to_value(typed).unwrap(), from_toml);
}

/// The `[services]`, `[slices]` and `[databases]` tables are written in
/// TOML. Their TOML twin must parse to the same value as the JSON example,
/// and into the Rust types.
#[test]
fn the_services_tables_in_toml_match_their_json_example() {
    let dir = spec_dir().join("examples/services");
    let text = std::fs::read_to_string(dir.join("ServicesConfig.checkout.toml")).unwrap();
    let doc: toml::Table = toml::from_str(&text).expect("ServicesConfig.checkout.toml parses");
    let from_toml = serde_json::to_value(&doc).unwrap();
    assert_eq!(
        from_toml,
        read_json(&dir.join("ServicesConfig.checkout.json"))
    );
    let typed: ServicesConfig = doc.try_into().expect("the tables fit ServicesConfig");
    assert_eq!(serde_json::to_value(typed).unwrap(), from_toml);
}

/// Each action's trace ids are derived from the seed and its cause, the
/// same in every language. The vectors are also in spec/services.md.
#[test]
fn trace_ids_derive_from_the_seed_and_the_cause() {
    use spul_protocol::timeline::trace_context;
    let a1 = trace_context(0, "a1");
    assert_eq!(a1.trace_id, "a21624277586e6a45bcb144877366f07");
    assert_eq!(a1.span_id, "fa0a615d3301a694");
    assert_eq!(
        a1.traceparent(),
        "00-a21624277586e6a45bcb144877366f07-fa0a615d3301a694-01"
    );
    let a7 = trace_context(1234, "a7");
    assert_eq!(a7.trace_id, "b3d66dbcbdd898e39f0d0fa524616fef");
    assert_eq!(a7.span_id, "2ac45da375abd8c8");
}

#[test]
fn the_service_probe_variables_match_the_schema() {
    let schema = read_json(&spec_dir().join("protocol.schema.json"));
    assert_eq!(
        schema["$defs"]["ServiceProbeEnv"]["const"],
        serde_json::json!(spul_protocol::protocol::SERVICE_PROBE_ENV)
    );
}

/// The `[world]` table is written in TOML. Its TOML twin must parse to the
/// same value as the JSON example, and into the Rust types.
#[test]
fn the_world_table_in_toml_matches_its_json_example() {
    let dir = spec_dir().join("examples/world");
    let text = std::fs::read_to_string(dir.join("World.full.toml")).unwrap();
    let doc: toml::Table = toml::from_str(&text).expect("World.full.toml parses");
    let from_toml = serde_json::to_value(&doc["world"]).unwrap();
    assert_eq!(
        numbers_as_f64(from_toml.clone()),
        numbers_as_f64(read_json(&dir.join("World.full.json")))
    );
    let typed: World = doc["world"].clone().try_into().expect("[world] fits World");
    assert_eq!(
        numbers_as_f64(serde_json::to_value(typed).unwrap()),
        numbers_as_f64(from_toml)
    );
}

#[test]
fn invalid_examples_are_rejected() {
    for (file, value, _) in examples(&spec_dir().join("examples/invalid")) {
        let mut parts = file.split('.');
        let (schema, def) = (parts.next().unwrap(), parts.next().unwrap());
        assert!(
            !validator(schema, def).is_valid(&value),
            "invalid/{file} should be rejected by {schema}#{def}"
        );
    }
}

#[test]
fn every_schema_method_has_a_rust_method_and_back() {
    let schema = read_json(&spec_dir().join("protocol.schema.json"));
    let in_schema: Vec<&str> = schema["$defs"]["Method"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    let in_rust: Vec<&str> = spul_protocol::protocol::Method::ALL
        .iter()
        .map(|m| m.as_str())
        .collect();
    assert_eq!(in_schema, in_rust);
    for m in spul_protocol::protocol::Method::ALL {
        assert_eq!(serde_json::to_value(m).unwrap(), Value::from(m.as_str()));
    }
}

#[test]
fn error_kinds_match_the_schema_and_codes_are_unique() {
    use spul_protocol::protocol::ErrorKind;
    let schema = read_json(&spec_dir().join("protocol.schema.json"));
    let kinds = schema["$defs"]["ErrorKind"]["enum"].as_array().unwrap();
    let mut codes = std::collections::HashSet::new();
    for kind in kinds {
        let k: ErrorKind =
            serde_json::from_value(kind.clone()).expect("schema kind has a Rust variant");
        assert!(codes.insert(k.code()), "duplicate code for {kind}");
    }
}

#[test]
fn every_method_points_at_definitions_that_exist() {
    let schema = read_json(&spec_dir().join("protocol.schema.json"));
    for m in spul_protocol::protocol::Method::ALL {
        for def in [m.params_def(), m.result_def()].into_iter().flatten() {
            assert!(
                schema["$defs"].get(def).is_some(),
                "{} names missing $defs/{def}",
                m.as_str()
            );
        }
    }
}

#[test]
fn the_probe_channel_and_global_match_the_schema() {
    let schema = read_json(&spec_dir().join("protocol.schema.json"));
    assert_eq!(
        schema["$defs"]["ProbeChannel"]["const"],
        spul_protocol::protocol::PROBE_CHANNEL
    );
    assert_eq!(
        schema["$defs"]["ProbeGlobal"]["const"],
        spul_protocol::protocol::PROBE_GLOBAL
    );
    assert_eq!(
        schema["$defs"]["ProbeBusyReason"]["enum"],
        serde_json::json!([
            spul_protocol::protocol::BUSY_LOAD,
            spul_protocol::protocol::BUSY_INPUT,
            spul_protocol::protocol::BUSY_TIMER,
            spul_protocol::protocol::BUSY_CLOCK,
            spul_protocol::protocol::BUSY_LIFECYCLE,
            spul_protocol::protocol::BUSY_HYDRATION
        ])
    );
}

/// The snapshot id is a hash of its key, the same in every language. The
/// test vector is also in spec/world.md.
#[test]
fn a_snapshot_id_is_the_hash_of_its_key() {
    let key: SnapshotKey = serde_json::from_value(read_json(
        &spec_dir().join("examples/protocol/SnapshotKey.two-runs.json"),
    ))
    .unwrap();
    assert_eq!(
        key.id(),
        "sha256:9dc12e71cacab0c1104acfedeb8bad258803e6f9ce565b97efeacf4b75133d6d"
    );
    let other = SnapshotKey {
        inputs: format!("sha256:{}", "cd".repeat(32)),
        ..key.clone()
    };
    assert_ne!(other.id(), key.id(), "changed inputs give a new id");
}

/// Fields the schema requires but allows to be null must be present in
/// Rust too: a missing one is not read as null.
#[test]
fn required_nullable_fields_must_be_present() {
    let missing = serde_json::json!({"now_ms": 0, "fired": 0, "pending": 0});
    assert!(serde_json::from_value::<ProbeClockState>(missing).is_err());
    let null = serde_json::json!({"now_ms": 0, "fired": 0, "pending": 0, "next_due_ms": null});
    assert!(serde_json::from_value::<ProbeClockState>(null).is_ok());
}

/// A snapshot's inputs fold the device, the clock and the seed into the
/// setup function's hash, the same in every language. The vectors are
/// also in spec/world.md.
#[test]
fn snapshot_inputs_fold_in_the_device_clock_and_seed() {
    use spul_protocol::world::{snapshot_inputs, ClockDecl, ClockMode, Device, Viewport};
    let setup = format!("sha256:{}", "ab".repeat(32));
    assert_eq!(
        snapshot_inputs(&setup, None, None, None, None, None),
        "sha256:24001651b8ec4f10c819a99a2b48932c0e6c89ade65b2341287845bb57db7115"
    );
    let device = Device {
        locale: Some("en-GB".into()),
        timezone: Some("Europe/London".into()),
        viewport: Some(Viewport {
            width: 1280,
            height: 720,
            device_pixel_ratio: Some(1.5),
        }),
        ..Device::default()
    };
    let clock = ClockDecl {
        mode: Some(ClockMode::Virtual),
        start: Some("2026-01-01T09:00:00Z".into()),
        soon_ms: None,
    };
    assert_eq!(
        snapshot_inputs(&setup, Some(&device), Some(&clock), Some(1234), None, None),
        "sha256:707ce5bedc6907ccf5bcbf2e33050c5205547b6e5a50716107111ef5c98038a2"
    );
    // The default written out is the same clock; another value is not.
    let soon = |ms| {
        let clock = ClockDecl {
            soon_ms: Some(ms),
            ..clock.clone()
        };
        snapshot_inputs(&setup, Some(&device), Some(&clock), Some(1234), None, None)
    };
    assert_eq!(
        soon(300),
        "sha256:707ce5bedc6907ccf5bcbf2e33050c5205547b6e5a50716107111ef5c98038a2"
    );
    assert_eq!(
        soon(0),
        "sha256:a62e133b3164162923a61aaa0d1004eed17ef20c343ed397d7f0274533614e30"
    );
    let person: Device = serde_json::from_value(serde_json::json!({
        "color_scheme": "dark", "reduced_motion": true, "user_agent": "Spul/1.0", "touch": true,
        "location": {"latitude": 51.5, "longitude": -0.12},
        "permissions": {"geolocation": "granted", "camera": "denied"},
    }))
    .unwrap();
    let headers = [("X-Tenant".to_owned(), "acme".to_owned())].into();
    assert_eq!(
        snapshot_inputs(&setup, Some(&person), None, None, Some(&headers), None),
        "sha256:d9753b7bd9dea50be6b91bf1932259ea882085551e06162f1e393549be54210c"
    );
    let cookies = [("consent", "all"), ("Flag", "a=1, b")];
    let cookies = cookies.map(|(name, value)| (name.to_owned(), value.to_owned()));
    assert_eq!(
        snapshot_inputs(&setup, None, None, None, None, Some(&cookies.into())),
        "sha256:c0e5ed61000357c9f9087f0129c9b4b4aa5190d2275030676223fe94d93b3068"
    );
}

/// A database's inputs hash its migrations and seed, and a snapshot that
/// captures databases folds theirs into its own, the same in every
/// language. The vectors are also in spec/world.md.
#[test]
fn database_inputs_fold_into_a_snapshots_inputs() {
    use spul_protocol::services::DatabaseEngine;
    use spul_protocol::world::{database_inputs, engine_inputs, fold_databases, redis_inputs};
    let migrations = format!("sha256:{}", "ab".repeat(32));
    let seed = format!("sha256:{}", "cd".repeat(32));
    let checkout = database_inputs(&migrations, Some(&seed));
    assert_eq!(
        checkout,
        "sha256:18d25bd7bf4b74c8bd703eb0f286c6269d7e58992e3c0472dd3181e9d6496713"
    );
    assert_eq!(
        redis_inputs(),
        "sha256:76425d09b2fce9a97e08c994d36b3b15c6d20db73a6476ebec80d20992683956"
    );
    let mongodb = DatabaseEngine::Mongodb;
    assert_eq!(
        engine_inputs(mongodb, Some(&migrations), None),
        "sha256:39d2324d568155bc02031232f89f5c6ae6ccfa5814672ad3042d5311412f4b1c"
    );
    assert_eq!(
        engine_inputs(mongodb, None, None),
        "sha256:737db473c43f44440f830b726e5554c2a83ea3e5e735c75ea31cc5c9d14e73b4"
    );
    assert_eq!(
        engine_inputs(DatabaseEngine::Mysql, Some(&migrations), None),
        "sha256:cd6c9a91e916e79edfa5e36c6d9b734d4bf4c58bea50b29be75f40f21e0541d8"
    );
    assert_eq!(
        engine_inputs(DatabaseEngine::Mariadb, Some(&migrations), None),
        "sha256:f5f5a6f8df477cb289f421f5ef5889c89cd0bfcbfd3d64b0c2f474d9cf661203"
    );
    assert_eq!(
        engine_inputs(DatabaseEngine::Sqlite, Some(&migrations), None),
        "sha256:4c4df4daba67da3fabf648dd11cd4167d88a44f76fd2247c09b00693734fb0bf"
    );
    let audit = database_inputs(&migrations, None);
    assert_eq!(
        audit,
        "sha256:8ed8a1c34f4fa10522370a6e99a8b114ae888c34c6da5b7105e32f18cc227f0b"
    );
    let inputs = "sha256:24001651b8ec4f10c819a99a2b48932c0e6c89ade65b2341287845bb57db7115";
    assert_eq!(
        fold_databases(inputs, &[("checkout", checkout.as_str())]),
        "sha256:0dcfde8d1b25ce45fda31855d775c5cd61554e414a8c6ffa712e4d01366682ba"
    );
    assert_eq!(
        fold_databases(
            inputs,
            &[("checkout", checkout.as_str()), ("audit", audit.as_str())]
        ),
        "sha256:24e8a63e3a3e004b943893868ff08c7833068aafc8f666dc75cf2b8ce18281c2",
        "databases fold in by name, whatever order they are given in"
    );
}

/// Every method has exactly one MCP tool and one CLI command, and each maps
/// back to it. See spec/agents.md.
#[test]
fn every_method_has_one_mcp_tool_and_one_cli_command() {
    use spul_protocol::protocol::Method;
    let tool_name = validator("protocol", "McpToolName");
    let mut tools = std::collections::HashSet::new();
    let mut commands = std::collections::HashSet::new();
    for m in Method::ALL {
        let tool = m.mcp_tool();
        assert!(tool_name.is_valid(&Value::from(tool.clone())), "{tool}");
        assert_eq!(Method::from_mcp_tool(&tool), Some(m));
        assert!(tools.insert(tool));
        let [noun, verb] = m.cli_command();
        assert_eq!(format!("{noun}.{verb}"), m.as_str());
        assert!(commands.insert((noun, verb)));
    }
    assert_eq!(Method::SessionNew.mcp_tool(), "session_new");
    assert_eq!(Method::from_mcp_tool("no_such_tool"), None);
}

/// Each method whose reply can grow takes max_bytes, and its reply
/// reports bytes and handles.
#[test]
fn bounded_methods_take_a_limit_and_report_size_and_handles() {
    use spul_protocol::protocol::Method;
    let schema = read_json(&spec_dir().join("protocol.schema.json"));
    let defs = &schema["$defs"];
    let bounded: Vec<&str> = defs["BoundedMethods"]["const"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m.as_str().unwrap())
        .collect();
    for m in Method::ALL {
        assert_eq!(
            m.is_bounded(),
            bounded.contains(&m.as_str()),
            "{}",
            m.as_str()
        );
        if !m.is_bounded() {
            continue;
        }
        let name = m.as_str();
        let params = &defs[m.params_def().unwrap()]["properties"];
        assert!(
            params.get("max_bytes").is_some(),
            "{name} takes no max_bytes"
        );
        let result = &defs[m.result_def().unwrap()]["properties"];
        assert!(result.get("bytes").is_some(), "{name} reports no bytes");
        assert!(result.get("handles").is_some(), "{name} lists no handles");
    }
    assert_eq!(
        bounded.len(),
        Method::ALL.iter().filter(|m| m.is_bounded()).count()
    );
}

/// Each method's params are an object, so its MCP tool's input schema is one,
/// and no param takes a name the CLI keeps for itself.
#[test]
fn every_method_takes_an_object_the_cli_can_spell() {
    use spul_protocol::protocol::Method;
    let schema = read_json(&spec_dir().join("protocol.schema.json"));
    let defs = &schema["$defs"];
    for m in Method::ALL {
        let name = m.as_str();
        let [noun, verb] = m.cli_command();
        for word in [noun, verb] {
            assert!(
                !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase()),
                "{name}: {word}"
            );
        }
        let Some(def) = m.params_def() else { continue };
        assert_eq!(defs[def]["type"], "object", "{name}");
        for reserved in ["json", "daemon", "help"] {
            assert!(
                defs[def]["properties"].get(reserved).is_none(),
                "{name} has a param named {reserved}"
            );
        }
    }
}

#[test]
fn capabilities_match_the_schema() {
    use spul_protocol::protocol::Capability;
    let schema = read_json(&spec_dir().join("protocol.schema.json"));
    let names: Vec<Value> = Capability::ALL
        .iter()
        .map(|c| serde_json::to_value(c).unwrap())
        .collect();
    assert_eq!(schema["$defs"]["Capability"]["enum"], Value::Array(names));
}

#[test]
fn platform_owner_and_lifecycle_names_match_the_schema() {
    use spul_protocol::protocol::{Form, Lifecycle, Owner, PlatformName};
    fn names<T: Serialize>(all: &[T]) -> Value {
        all.iter()
            .map(|v| serde_json::to_value(v).unwrap())
            .collect()
    }
    let schema = read_json(&spec_dir().join("protocol.schema.json"));
    let defs = &schema["$defs"];
    assert_eq!(defs["Owner"]["enum"], names(&Owner::ALL));
    assert_eq!(defs["Lifecycle"]["enum"], names(&Lifecycle::ALL));
    let platform = &defs["Platform"]["properties"];
    assert_eq!(platform["name"]["enum"], names(&PlatformName::ALL));
    assert_eq!(platform["form"]["enum"], names(&Form::ALL));
}

#[test]
fn a_fault_that_the_schema_refuses_is_a_problem() {
    let problem = |answer: Value| {
        let mut fault = json!({"kind": "answer", "match": {"url": "*"}});
        let fields = answer.as_object().unwrap().clone();
        fault.as_object_mut().unwrap().extend(fields);
        serde_json::from_value::<spul_protocol::world::Fault>(fault)
            .unwrap()
            .problem()
    };
    assert_eq!(problem(json!({"status": 503, "json": null})), None);
    for wrong in [
        json!({"status": 199}),
        json!({"status": 600}),
        json!({"status": 500, "body": "", "json": null}),
    ] {
        assert!(problem(wrong.clone()).is_some(), "{wrong}");
    }
}
