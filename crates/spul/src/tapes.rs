//! `spul tapes check`: sends each tape's `GET` and `HEAD` requests to the
//! real source again, names the others, and reports the responses whose
//! shape drifted (spec/world.md, "Tapes"). The nightly drift job runs it.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use spul_browser::browser::{Browser, LaunchOptions};
use spul_world::{drift, tape};

use crate::{BAD_REQUEST, FAIL, TOOL_ERROR};

/// Directories never searched for tapes: build output and dependencies.
const SKIPPED: [&str; 3] = ["target", "node_modules", ".git"];

/// The tape files under `paths`: each `.json` file given, and each `.json`
/// file inside a `tapes` directory below each directory given.
pub fn find(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for path in paths {
        if path.is_dir() {
            walk(path, false, &mut found);
        } else {
            found.push(path.clone());
        }
    }
    found.sort();
    found.dedup();
    found
}

fn walk(dir: &Path, in_tapes: bool, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if !SKIPPED.iter().any(|s| name == *s) {
                walk(&path, in_tapes || name == "tapes", found);
            }
        } else if in_tapes && path.extension().is_some_and(|e| e == "json") {
            found.push(path);
        }
    }
}

/// Checks the tapes under `paths` (the repository when empty) and gives
/// the exit code: 0 when every tape still holds, 1 when one drifted, 2
/// when a path given is not there, 3 when Spul could not check one.
pub async fn check(root: &Path, paths: Vec<PathBuf>) -> u8 {
    let paths = if paths.is_empty() {
        vec![root.to_path_buf()]
    } else {
        paths
    };
    // Every problem is reported, and the run goes on with the tapes it
    // can read: one bad file must not hide drift in the rest.
    let mut failed = false;
    for path in &paths {
        if !path.exists() {
            eprintln!("spul: {} does not exist", shown(root, path));
            return BAD_REQUEST;
        }
    }
    let mut tapes = Vec::new();
    for path in find(&paths) {
        match tape::read(&path) {
            Ok(Some(t)) => tapes.push((path, t)),
            Ok(None) => {
                eprintln!("spul: no tape at {}", shown(root, &path));
                failed = true;
            }
            Err(e) => {
                eprintln!("spul: {e}");
                failed = true;
            }
        }
    }
    if tapes.is_empty() {
        if failed {
            return TOOL_ERROR;
        }
        println!("no tapes to check");
        return 0;
    }
    let mut left_out = 0;
    for (path, tape) in &tapes {
        for (i, request) in drift::left_out(tape) {
            println!(
                "{} #{i} {} {}: not sent again, as its source may act on it",
                shown(root, path),
                request.method,
                request.url
            );
            left_out += 1;
        }
    }
    let options = match LaunchOptions::try_from_env() {
        Ok(options) => options,
        Err(missing) => {
            eprintln!("spul: tapes check replays requests in a browser, but {missing}");
            return TOOL_ERROR;
        }
    };
    let browser = match Browser::launch(&options).await {
        Ok(b) => Arc::new(b),
        Err(e) => {
            eprintln!("spul: cannot start {}: {e}", options.browser.name());
            return TOOL_ERROR;
        }
    };
    let (mut entries, mut drifted, mut locked) = (0, 0, 0);
    for (path, tape) in &tapes {
        entries += tape.entries.len();
        match drift::replay(browser.clone(), browser.context(), tape).await {
            Ok(found) => {
                for d in &found {
                    for change in &d.changes {
                        println!(
                            "{} #{} {} {}: {change}",
                            shown(root, path),
                            d.entry,
                            d.method,
                            d.url
                        );
                    }
                }
                let keys = found.iter().filter(|d| d.needs_key()).count();
                locked += keys;
                drifted += found.len() - keys;
            }
            Err(e) => {
                eprintln!("spul: checking {}: {e}", shown(root, path));
                failed = true;
            }
        }
    }
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    println!(
        "{}, {}, {drifted} drifted, {left_out} not sent again, {locked} needing a key",
        plural(tapes.len(), "tape", "tapes"),
        plural(entries, "request", "requests")
    );
    if failed {
        TOOL_ERROR
    } else if drifted > 0 {
        FAIL
    } else {
        0
    }
}

/// A path as the user knows it: relative to the repository when inside it,
/// and then spelled the same on every system.
fn shown(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(inside) if cfg!(windows) => inside.display().to_string().replace('\\', "/"),
        Ok(inside) => inside.display().to_string(),
        Err(_) => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tapes_are_json_files_inside_tapes_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for file in [
            "e2e/tapes/suite/runs.test/lists-runs.json",
            "e2e/tapes/suite/a.json",
            "e2e/tapes/notes.md",
            "e2e/fixtures/data.json",
            "node_modules/x/tapes/y.json",
            "target/spul/tapes/z.json",
            "client/ts/tapes/c.json",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "{}").unwrap();
        }
        let found: Vec<_> = find(&[root.to_path_buf()])
            .into_iter()
            .map(|p| shown(root, &p))
            .collect();
        assert_eq!(
            found,
            vec![
                "client/ts/tapes/c.json",
                "e2e/tapes/suite/a.json",
                "e2e/tapes/suite/runs.test/lists-runs.json",
            ]
        );
        let one = root.join("e2e/fixtures/data.json");
        assert_eq!(find(std::slice::from_ref(&one)), vec![one]);
    }
}
