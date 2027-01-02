//! `spul <noun> <verb>`: one command for every protocol method, as
//! spec/agents.md fixes it. Each top-level param is an option of the same
//! name with `_` read as `-`; text params take the text, the others JSON.
//! `--json` prints the result, or the protocol's error, as JSON. The
//! options and help come from `spec/protocol.schema.json`, so a new method
//! has its command with no change here.

use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

use serde_json::{Map, Value};
use spul_protocol::{
    protocol::{DivergeResult, Error, ErrorKind, GraphGapsResult, Method, RunResult},
    validate::{PROTOCOL_SCHEMA, SERVICES_SCHEMA, TIMELINE_SCHEMA, WORLD_SCHEMA},
};

use crate::{
    client::{Client, Failure},
    BAD_REQUEST, FAIL, TOOL_ERROR,
};

/// The method `args` (after `spul`) name, if they start with a noun and
/// a verb of one.
pub fn method_of(args: &[String]) -> Option<Method> {
    let [noun, verb, ..] = args else {
        return None;
    };
    Method::ALL
        .into_iter()
        .find(|m| m.cli_command() == [noun.as_str(), verb.as_str()])
}

/// The method commands, for `spul --help`.
pub fn listing() -> String {
    let mut text =
        String::from("Protocol methods, one command each (see `spul <noun> <verb> --help`):\n");
    for method in Method::ALL {
        let [noun, verb] = method.cli_command();
        text.push_str(&format!("  {noun} {verb}\n"));
    }
    text
}

/// The spec's schema files by name, parsed once.
fn schemas() -> &'static [(&'static str, Value); 4] {
    static SCHEMAS: OnceLock<[(&'static str, Value); 4]> = OnceLock::new();
    SCHEMAS.get_or_init(|| {
        let parse = |text: &str| serde_json::from_str(text).expect("the schemas are JSON");
        [
            ("protocol.schema.json", parse(PROTOCOL_SCHEMA)),
            ("timeline.schema.json", parse(TIMELINE_SCHEMA)),
            ("world.schema.json", parse(WORLD_SCHEMA)),
            ("services.schema.json", parse(SERVICES_SCHEMA)),
        ]
    })
}

fn defs_of(file: &str) -> &'static Value {
    schemas()
        .iter()
        .find(|(name, _)| *name == file)
        .map_or(&Value::Null, |(_, schema)| &schema["$defs"])
}

fn defs() -> &'static Value {
    defs_of("protocol.schema.json")
}

/// How an option's value becomes a param.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Taken as it is.
    Text,
    /// Given alone, it is `true`; with a value, JSON.
    Flag,
    /// Parsed as JSON: numbers, objects, arrays.
    Json,
}

/// The method's params: name, kind, whether required, and description.
fn params(method: Method) -> Vec<(String, Kind, bool, Option<String>)> {
    let Some(def) = method.params_def() else {
        return Vec::new();
    };
    let def = &defs()[def];
    let required: Vec<&str> = def["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut found: Vec<_> = def["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, schema)| {
            let schema = resolve(schema);
            let description = schema["description"].as_str().map(str::to_string);
            (
                name.clone(),
                kind(schema),
                required.contains(&name.as_str()),
                description,
            )
        })
        .collect();
    // Required first, then by name.
    found.sort_by(|a, b| (!a.2, &a.0).cmp(&(!b.2, &b.0)));
    found
}

/// Follows `$ref`s from the protocol schema, into the other spec files too.
fn resolve(schema: &'static Value) -> &'static Value {
    let mut schema = schema;
    let mut file = "protocol.schema.json";
    for _ in 0..8 {
        let Some(reference) = schema["$ref"].as_str() else {
            break;
        };
        let (target, pointer) = reference.split_once('#').unwrap_or((reference, ""));
        if !target.is_empty() {
            file = schemas()
                .iter()
                .map(|(name, _)| *name)
                .find(|name| *name == target)
                .unwrap_or(file);
        }
        match pointer.strip_prefix("/$defs/") {
            Some(name) if defs_of(file).get(name).is_some() => schema = &defs_of(file)[name],
            _ => break,
        }
    }
    schema
}

fn kind(schema: &Value) -> Kind {
    let strings = |values: &Value| {
        values
            .as_array()
            .is_some_and(|v| v.iter().all(Value::is_string))
    };
    if schema["type"] == "string" || schema["const"].is_string() || strings(&schema["enum"]) {
        Kind::Text
    } else if schema["type"] == "boolean" {
        Kind::Flag
    } else {
        Kind::Json
    }
}

/// A command line, read.
struct Parsed {
    params: Map<String, Value>,
    json: bool,
    daemon: Option<String>,
    help: bool,
}

fn parse(method: Method, args: &[String]) -> Result<Parsed, String> {
    let known = params(method);
    let mut parsed = Parsed {
        params: Map::new(),
        json: false,
        daemon: None,
        help: false,
    };
    // Help wins over anything else on the line, even a bad option.
    if args.iter().any(|a| a == "-h" || a == "--help") {
        parsed.help = true;
        return Ok(parsed);
    }
    let mut args = args.iter().peekable();
    while let Some(arg) = args.next() {
        let Some(option) = arg.strip_prefix("--") else {
            return Err(format!("unexpected {arg:?}: every param is an --option"));
        };
        let (name, inline) = match option.split_once('=') {
            Some((name, value)) => (name, Some(value.to_string())),
            None => (option, None),
        };
        match name {
            "json" if inline.is_some() => return Err("--json takes no value".into()),
            "json" => {
                parsed.json = true;
                continue;
            }
            "daemon" => {
                let url = inline
                    .or_else(|| args.next().cloned())
                    .ok_or("--daemon needs a URL")?;
                parsed.daemon = Some(crate::parse_daemon_url(&url)?);
                continue;
            }
            _ => {}
        }
        let param = name.replace('-', "_");
        let Some((_, kind, _, _)) = known.iter().find(|(n, ..)| *n == param) else {
            let options: Vec<String> = known
                .iter()
                .map(|(n, ..)| format!("--{}", n.replace('_', "-")))
                .collect();
            let [noun, verb] = method.cli_command();
            return Err(format!(
                "spul {noun} {verb} has no option --{name}; its options are {}, --json and --daemon",
                if options.is_empty() {
                    "none".to_string()
                } else {
                    options.join(", ")
                }
            ));
        };
        let value = match (kind, inline) {
            (Kind::Flag, None) if args.peek().map_or(true, |a| a.starts_with("--")) => {
                Value::Bool(true)
            }
            (kind, inline) => {
                let text = match inline {
                    Some(v) => v,
                    None => args
                        .next()
                        .cloned()
                        .ok_or_else(|| format!("--{name} needs a value"))?,
                };
                to_value(text, *kind, name)?
            }
        };
        if parsed.params.insert(param, value).is_some() {
            return Err(format!("--{name} is given twice"));
        }
    }
    Ok(parsed)
}

/// The params a command line gives, for the tests that hold what Spul's
/// skills write to what this reads.
#[cfg(all(test, unix))]
pub fn params_of(method: Method, args: &[String]) -> Result<Map<String, Value>, String> {
    parse(method, args).map(|parsed| parsed.params)
}

fn to_value(text: String, kind: Kind, name: &str) -> Result<Value, String> {
    match kind {
        Kind::Text => Ok(Value::String(text)),
        Kind::Flag | Kind::Json => serde_json::from_str(&text)
            .map_err(|e| format!("--{name} takes JSON, such as 5, true, [\"a\"] or {{}}: {e}")),
    }
}

fn help(method: Method) -> String {
    let [noun, verb] = method.cli_command();
    let mut text = format!(
        "spul {noun} {verb}: calls the protocol method {}.",
        method.as_str()
    );
    let said = method
        .params_def()
        .and_then(|d| defs()[d]["description"].as_str());
    if let Some(said) = said {
        text.push_str(&format!("\n\n{said}"));
    }
    text.push_str(&format!(
        "\n\nUsage: spul {noun} {verb} [OPTIONS]\n\nOptions:\n"
    ));
    let props = method
        .params_def()
        .map(|d| &defs()[d]["properties"])
        .unwrap_or(&Value::Null);
    for (name, kind, required, description) in params(method) {
        let schema = resolve(&props[&name]);
        let values: Vec<&str> = schema["enum"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let value = match kind {
            Kind::Text if !values.is_empty() => format!(" <{}>", values.join("|")),
            Kind::Text => " <TEXT>".into(),
            Kind::Flag => String::new(),
            Kind::Json if matches!(schema["type"].as_str(), Some("integer" | "number")) => {
                " <NUMBER>".into()
            }
            Kind::Json => " <JSON>".into(),
        };
        let mut line = format!("  --{}{value}", name.replace('_', "-"));
        if required {
            line.push_str("  (required)");
        }
        if let Some(d) = description {
            line.push_str(&format!("\n      {d}"));
        }
        text.push_str(&line);
        text.push('\n');
    }
    text.push_str(
        "  --json\n      Print the result, or the protocol's error, as JSON on stdout\n  \
         --daemon <URL>\n      The daemon to talk to, such as ws://127.0.0.1:7777. Without \
         it, the command runs its own daemon for as long as it runs\n  -h, --help\n      Print \
         this help\n\nExit codes: 0 pass, 1 fail, 2 bad request, 3 tool error (Spul itself \
         failed).\n",
    );
    text
}

/// Runs `spul <noun> <verb> <args>` and returns its exit code.
pub async fn command(method: Method, args: &[String]) -> u8 {
    let parsed = match parse(method, args) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("spul: {e}");
            return BAD_REQUEST;
        }
    };
    if parsed.help {
        print!("{}", help(method));
        return 0;
    }
    let params = Value::Object(parsed.params);
    let started = Instant::now();
    let answer = match call(method, parsed.daemon.clone(), params.clone(), parsed.json).await {
        Ended::Answered(answer) => answer,
        // The daemon has shut down already. Work still running on the
        // blocking pool, such as a test command, would hold the process
        // open as it ends: exit now.
        Ended::Stopped(code) => std::process::exit(i32::from(code)),
    };
    match (answer, parsed.json) {
        (Ok(result), true) => {
            println!("{result}");
            outcome_code(&result)
        }
        (Ok(result), false) => show(
            method,
            &params,
            parsed.daemon.as_deref(),
            result,
            started.elapsed(),
        ),
        (Err(failure), true) => {
            let error = match &failure {
                Failure::Rpc(e) => e.clone(),
                Failure::Transport(why) => Error::new(ErrorKind::ToolError, why.clone()),
            };
            println!(
                "{}",
                serde_json::to_string(&error).expect("errors always serialize")
            );
            failure.exit_code()
        }
        (Err(failure), false) => {
            eprintln!("{}", failure.report());
            failure.exit_code()
        }
    }
}

/// How a call ended: with the daemon's answer, or stopped by a signal, with
/// the exit code for it.
enum Ended {
    Answered(Result<Value, Failure>),
    Stopped(u8),
}

/// Calls `method`. The reply to one that runs builds or tests comes whole,
/// unless it is printed `as_sent`.
async fn call(method: Method, daemon: Option<String>, params: Value, as_sent: bool) -> Ended {
    let (url, ours) = match daemon {
        Some(url) => (url, None),
        None => match crate::in_process(crate::Limits::default()).await {
            Ok((url, daemon)) => (url, Some(daemon)),
            Err(failure) => return Ended::Answered(Err(failure)),
        },
    };
    let work = async {
        let mut client = Client::connect(&url).await?;
        if as_sent || !matches!(method, Method::BuildRun | Method::TestRun) {
            return client.call(method, params).await;
        }
        let run = client.call_run(method, params).await?;
        Ok(serde_json::to_value(run).expect("results always serialize"))
    };
    // A daemon of its own stops with the command, even one stopped by a
    // signal: its shutdown ends what the engine started and keeps, such as
    // warm browsers, which a process killed outright leaves behind.
    let ended = match &ours {
        Some(_) => tokio::select! {
            result = work => Ended::Answered(result),
            code = crate::stopped() => Ended::Stopped(code),
        },
        None => Ended::Answered(work.await),
    };
    if let Some(daemon) = ours {
        daemon.shutdown().await;
    }
    ended
}

/// 1 for a failed or diverged result, 3 for a tool error, else 0.
fn outcome_code(result: &Value) -> u8 {
    match result["outcome"].as_str() {
        Some("fail" | "diverged") => FAIL,
        Some("tool_error") => TOOL_ERROR,
        _ => 0,
    }
}

/// Prints a result for people: a run as the short commands print it, a
/// divergence in one line, gaps as lists, anything else as indented JSON.
/// `params` and `daemon` are what was asked, and of which daemon; it `took`
/// this long.
fn show(method: Method, params: &Value, daemon: Option<&str>, result: Value, took: Duration) -> u8 {
    let unreadable = |e: serde_json::Error| {
        eprintln!(
            "spul: daemon sent an unreadable {} result: {e}",
            method.as_str()
        );
        TOOL_ERROR
    };
    match method {
        Method::BuildRun | Method::TestRun => match serde_json::from_value::<RunResult>(result) {
            Ok(run) => crate::report::print(method.cli_command()[0], &run, took),
            Err(e) => unreadable(e),
        },
        Method::TimelineDiverge => match serde_json::from_value::<DivergeResult>(result) {
            Ok(d) => crate::print_diverge(d).unwrap_or_else(|f| {
                eprintln!("{}", f.report());
                f.exit_code()
            }),
            Err(e) => unreadable(e),
        },
        Method::GraphGaps => match serde_json::from_value::<GraphGapsResult>(result) {
            Ok(found) => {
                print!("{}", crate::gaps::report(&found, &params["lists"], daemon));
                0
            }
            Err(e) => unreadable(e),
        },
        _ => {
            println!(
                "{}",
                serde_json::to_string_pretty(&result).expect("JSON always prints")
            );
            outcome_code(&result)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_param_resolves_and_every_text_param_is_read_as_text() {
        for method in Method::ALL {
            let Some(def) = method.params_def() else {
                continue;
            };
            for (name, schema) in defs()[def]["properties"].as_object().unwrap() {
                let schema = resolve(schema);
                assert!(
                    schema.get("$ref").is_none(),
                    "{}: --{name} is left at {schema}",
                    method.as_str()
                );
                if schema["type"] == "string" {
                    assert_eq!(kind(schema), Kind::Text, "{}: --{name}", method.as_str());
                }
            }
        }
    }

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn json_takes_no_value() {
        let e = parse(Method::SessionNew, &args(&["--json=true"]))
            .err()
            .unwrap();
        assert!(e.contains("--json takes no value"), "{e}");
    }

    #[test]
    fn an_option_given_twice_is_refused() {
        let e = parse(
            Method::TestRun,
            &args(&["--filter", "x", "--filter", "y", "--selection", "all"]),
        )
        .err()
        .unwrap();
        assert!(e.contains("--filter is given twice"), "{e}");
    }

    #[test]
    fn help_wins_over_a_bad_option() {
        let parsed = parse(Method::SessionNew, &args(&["--bogus", "--help"])).unwrap();
        assert!(parsed.help);
    }
}
