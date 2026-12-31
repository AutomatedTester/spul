//! The sources in `skills/`, held to `spec/skills.md`.

use std::path::Path;

use serde_json::{json, Value};
use spul_protocol::{
    protocol::Method,
    validate::{errors, Schema, PROTOCOL_SCHEMA},
};
use spul_skills::{is_ours, Library, Protocol, SHIPPED};

fn lines(problems: &[spul_skills::Problem]) -> String {
    let lines: Vec<String> = problems.iter().map(|p| p.to_string()).collect();
    lines.join("\n")
}

#[test]
fn every_shipped_source_is_right() {
    if let Err(problems) = Library::read(&SHIPPED, &Protocol::current()) {
        panic!("\n{}", lines(&problems));
    }
}

/// The list is made when the crate is built: this fails if that missed one.
#[test]
fn every_folder_in_skills_is_shipped() {
    let skills = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills");
    let mut folders: Vec<String> = std::fs::read_dir(skills)
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.file_type().unwrap().is_dir() && e.file_name() != "subagents")
        .map(|e| e.file_name().into_string().unwrap())
        .collect();
    folders.sort();
    let shipped: Vec<&str> = Library::shipped()
        .skills
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(shipped, folders);
}

#[test]
fn what_is_written_out_is_marked_and_has_no_reference_left() {
    let library = Library::shipped();
    for skill in &library.skills {
        assert!(is_ours(&skill.file), "{}", skill.file);
        assert!(errors(
            Schema::Skills,
            "SkillHeader",
            &json!({"name": skill.name, "description": skill.description})
        )
        .is_empty());
        for text in [&skill.file, &skill.prompt] {
            // A workflow's own expressions are written `${{ ... }}`.
            assert!(!text.replace("${{", "").contains("{{"), "{text}");
        }
        assert!(!skill.prompt.contains("--json"), "{}", skill.prompt);
    }
    for subagent in &library.subagents {
        assert!(is_ours(&subagent.claude), "{}", subagent.claude);
    }
    let mut block = library.block.lines();
    assert_eq!(block.next(), Some("<!-- spul:begin -->"));
    let first = block.next().unwrap();
    assert!(first.contains("edits inside it are replaced"), "{first}");
    assert!(library.block.ends_with("\n<!-- spul:end -->\n"));
}

/// Outside a code span, a command runs into the sentence around it, and
/// Markdown takes `<run>` for an HTML tag and shows nothing.
#[test]
fn every_reference_and_placeholder_in_prose_is_in_a_code_span() {
    let mut bare = Vec::new();
    let block = std::iter::once(&SHIPPED.block);
    for (path, text) in SHIPPED.skills.iter().chain(SHIPPED.subagents).chain(block) {
        let mut fence = None;
        let mut code = false;
        for (i, line) in text.lines().enumerate() {
            let start = line.trim_start().get(..3);
            if let Some(mark @ ("```" | "~~~")) = start {
                if fence.is_none() {
                    fence = Some(mark);
                    continue;
                } else if fence == Some(mark) {
                    fence = None;
                    continue;
                }
            }
            if fence.is_some() {
                continue;
            }
            // A reference, and so its code span, may go over a line's end.
            for (n, part) in line.split('`').enumerate() {
                code ^= n > 0;
                if !code {
                    let found = shows_badly(part);
                    bare.extend(found.map(|what| format!("{path}:{}: {what}", i + 1)));
                }
            }
        }
        assert!(
            fence.is_none() && !code,
            "{path}: a code span or a block is left open"
        );
    }
    assert!(bare.is_empty(), "\n{}", bare.join("\n"));
}

/// Each reference and `<word>` in `prose` that belongs in a code span. The
/// name of a skill reads well without one.
fn shows_badly(prose: &str) -> impl Iterator<Item = String> + '_ {
    let references = prose.split("{{").skip(1).filter_map(|after| {
        let kind = after.split_whitespace().next()?;
        let named = ["tool", "param", "call", "field", "value", "command"].contains(&kind);
        named.then(|| format!("{{{{{kind} ...}}}}"))
    });
    let placeholders = prose.split('<').skip(1).filter_map(|after| {
        let (word, _) = after.split_once('>')?;
        let named = word.starts_with(|c: char| c.is_ascii_alphabetic());
        named.then(|| format!("<{word}>"))
    });
    references.chain(placeholders)
}

/// Renaming anything the skills use breaks them, in the same pull request.
#[test]
fn renaming_a_method_or_a_param_breaks_the_skills_that_use_it() {
    let schema: Value = serde_json::from_str(PROTOCOL_SCHEMA).unwrap();

    let mut renamed = schema.clone();
    let methods = renamed["$defs"]["Method"]["enum"].as_array_mut().unwrap();
    let at = methods.iter().position(|m| m == "test.run").unwrap();
    methods[at] = json!("test.start");
    let problems = Library::read(&SHIPPED, &Protocol::new(renamed)).unwrap_err();
    assert!(
        lines(&problems).contains("the protocol has no method test.run"),
        "{}",
        lines(&problems)
    );

    let mut renamed = schema;
    let params = Method::TestRun.params_def().unwrap();
    let params = renamed["$defs"][params]["properties"]
        .as_object_mut()
        .unwrap();
    let selection = params.remove("selection").unwrap();
    params.insert("which".into(), selection);
    let problems = Library::read(&SHIPPED, &Protocol::new(renamed)).unwrap_err();
    assert!(
        lines(&problems).contains("test.run's params has no selection there"),
        "{}",
        lines(&problems)
    );
}

/// A skill's own code calls a method by its name in the protocol. Written as
/// a `tool` reference it would come out as a command or an MCP tool instead.
#[test]
fn code_in_a_skill_calls_methods_by_their_names() {
    let protocol = Protocol::current();
    let mut wrong = Vec::new();
    for skill in &Library::shipped().skills {
        for text in [&skill.file, &skill.prompt] {
            for after in text.split("caller.call(\"").skip(1) {
                let name = after.split('"').next().unwrap();
                if protocol.method(name).is_err() {
                    wrong.push(format!("{}: {name}", skill.name));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "no such method:\n{}", wrong.join("\n"));
}
