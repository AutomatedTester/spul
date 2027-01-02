//! Which line of the project's own code a failure's stack names.

use std::path::{Component, Path, PathBuf};

use spul_protocol::protocol::Place;

/// Directories whose code the project did not write.
const NOT_OWN: [&str; 5] = ["node_modules", "site-packages", ".venv", "venv", ".git"];

/// The same, of a directory at the top of the repository or of a project in
/// it: further down these are names like any other.
const NOT_OWN_AT_TOP: [&str; 2] = ["vendor", "target"];

/// Spul's own client, which Spul's tests import by its path: what a test
/// calls, and not the line that failed.
const CLIENT: &str = "client/ts/src/";
/// What only Spul's repository has.
const CLIENT_S_OWN: &str = "crates/spul-build/Cargo.toml";

/// Which end of a stack the innermost call is at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Innermost {
    First,
    Last,
}

/// Whose code a report is of.
#[derive(Debug, Clone, Copy)]
pub struct Code<'a> {
    /// The repository.
    pub root: &'a Path,
    /// Where its tests ran, which a stack's paths can start from.
    pub dir: &'a Path,
    pub innermost: Innermost,
}

impl Code<'_> {
    /// The innermost line of the repository's own that `stack` names.
    pub(crate) fn place(&self, stack: &str) -> Option<Place> {
        let mut places = stack.lines().filter_map(|line| self.in_line(line));
        match self.innermost {
            Innermost::First => places.next(),
            Innermost::Last => places.next_back(),
        }
    }

    /// The innermost line of a test file that `stack` names. Of a test of the
    /// app that is what failed: helpers and page objects only make its calls.
    pub(crate) fn place_in_test(&self, stack: &str) -> Option<Place> {
        let mut places = stack.lines().filter_map(|line| self.in_line(line));
        places.find(|place| is_test(&place.file))
    }

    fn in_line(&self, line: &str) -> Option<Place> {
        let indented = line.starts_with(char::is_whitespace);
        let line = line.trim();
        // Python's own tracebacks.
        if let Some((file, rest)) = line
            .strip_prefix("File \"")
            .and_then(|l| l.split_once("\", line "))
        {
            let digits = rest.find(|c: char| !c.is_ascii_digit());
            return self.own(file, rest[..digits.unwrap_or(rest.len())].parse().ok()?);
        }
        // `at pay (/shop/pay.js:3:9)`, `at async /shop/pay.js:3:9`, `thread 'a'
        // panicked at src/pay.rs:3:9:` and `src/pay.py:3: ValueError`. Other
        // lines can be of the error's message, and name any file.
        let after = |mark: &str| line.rfind(mark).map(|at| &line[at + mark.len()..]);
        let places = if is_frame(line) {
            [after(" ("), after("at async "), after("at ")]
        } else if line.contains("panicked at ") {
            [after("panicked at "), None, None]
        } else if !indented && (self.innermost == Innermost::Last || names_only_a_place(line)) {
            [Some(line), None, None]
        } else {
            return None;
        };
        places.into_iter().flatten().find_map(|text| {
            text.match_indices(':').find_map(|(colon, _)| {
                let rest = &text[colon + 1..];
                let end = rest.find(|c: char| !c.is_ascii_digit());
                let digits = &rest[..end.unwrap_or(rest.len())];
                self.own(&text[..colon], digits.parse().ok()?)
            })
        })
    }

    /// `line` of `file`, when that is a file of the repository's own.
    fn own(&self, file: &str, line: u64) -> Option<Place> {
        let path = match file.strip_prefix("file://") {
            Some(url) => from_url(url)?,
            None => PathBuf::from(file),
        };
        // An absolute path stays as it is.
        let path = [self.dir.join(&path), self.root.join(&path)]
            .into_iter()
            .find(|p| p.is_file())?;
        let real = |p: &Path| p.canonicalize().ok();
        let within = match path.strip_prefix(self.root) {
            Ok(within) => within.to_path_buf(),
            Err(_) => real(&path)?
                .strip_prefix(real(self.root)?)
                .ok()?
                .to_path_buf(),
        };
        let is_one = |p: Option<Component>, of: &[&str]| {
            p.is_some_and(|p| of.iter().any(|n| p.as_os_str() == *n))
        };
        let in_project = self.dir.strip_prefix(self.root).ok();
        let in_project = in_project.and_then(|dir| within.strip_prefix(dir).ok());
        let others = within.components().any(|p| is_one(Some(p), &NOT_OWN))
            || is_one(within.components().next(), &NOT_OWN_AT_TOP)
            || is_one(
                in_project.and_then(|p| p.components().next()),
                &NOT_OWN_AT_TOP,
            );
        // What a file such as `.env` holds can be a secret.
        let dotfile = within.file_name()?.to_string_lossy().starts_with('.');
        if line == 0 || others || dotfile {
            return None;
        }
        let file = within.to_string_lossy().replace('\\', "/");
        if file.starts_with(CLIENT) && self.root.join(CLIENT_S_OWN).is_file() {
            return None;
        }
        let text = std::fs::read(&path).ok()?;
        let text = String::from_utf8_lossy(&text);
        let source = text.lines().nth(usize::try_from(line - 1).ok()?);
        Some(Place {
            file,
            line,
            source: source
                .map(|s| clip(s.trim(), LONGEST))
                .filter(|s| !s.is_empty()),
        })
    }
}

/// Whether `file` is named as tests are: `basket.test.ts`, `basket.e2e.mjs`.
fn is_test(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    let mut parts = name.rsplit('.').skip(1);
    parts.any(|part| matches!(part, "test" | "spec" | "e2e"))
}

/// Whether `line`, trimmed, is one of a JavaScript stack.
pub(crate) fn is_frame(line: &str) -> bool {
    let Some(at) = line.strip_prefix("at ") else {
        return false;
    };
    let at = at.strip_suffix(" {").unwrap_or(at);
    let at = at.strip_suffix(')').unwrap_or(at);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let mut ends = at.rsplitn(3, ':');
    let place = (0..2).all(|_| ends.next().is_some_and(digits)) && ends.next().is_some();
    place || at.ends_with("(<anonymous>") || at.ends_with("(native")
}

/// Whether `line` is `/shop/pay.js:3`, as Node writes above the code it cannot
/// read, or starts a line of a Ruby backtrace, `/shop/pay.rb:3:in 'pay'`.
fn names_only_a_place(line: &str) -> bool {
    let place = line.split_once(":in ").map_or(line, |(place, _)| place);
    let absolute = place.starts_with("file://") || Path::new(place).is_absolute();
    let ruby = place.len() < line.len();
    (absolute || ruby)
        && place
            .rsplit_once(':')
            .is_some_and(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// The longest line that is shown: one of a bundle can be all of it.
const LONGEST: usize = 300;

fn clip(line: &str, most: usize) -> String {
    match line.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_string(),
    }
}

/// The path of a file URL, without its `file://`.
fn from_url(url: &str) -> Option<PathBuf> {
    let mut bytes = Vec::with_capacity(url.len());
    let mut rest = url.bytes();
    while let Some(b) = rest.next() {
        bytes.push(match b {
            b'%' => {
                let hex = [rest.next()?, rest.next()?];
                u8::from_str_radix(std::str::from_utf8(&hex).ok()?, 16).ok()?
            }
            b => b,
        });
    }
    let path = String::from_utf8(bytes).ok()?;
    // `/C:/shop/pay.js`
    let drive = path.as_bytes().get(2) == Some(&b':') && cfg!(windows);
    Some(PathBuf::from(if drive { &path[1..] } else { &path }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_read_however_the_line_says_it() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        for file in [
            "a b.ts",
            "src/pay.ts",
            "node_modules/x/i.js",
            "client/ts/src/session.ts",
            "crates/spul-build/Cargo.toml",
            "target/out.js",
            "src/x/target/own.ts",
            ".env",
        ] {
            let path = root.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "one\n  two\n\n").unwrap();
        }
        let code = Code {
            root,
            dir: &root.join("src"),
            innermost: Innermost::First,
        };
        let dir = root.to_string_lossy().replace('\\', "/");
        let slash = if dir.starts_with('/') { "" } else { "/" };
        let place = |line: &str| {
            let line = line
                .replace("URL", &format!("file://{slash}{dir}"))
                .replace("DIR", &dir);
            code.place(&line).map(|p| (p.file, p.line, p.source))
        };
        let pay = |line, source: Option<&str>| {
            Some(("src/pay.ts".to_string(), line, source.map(str::to_string)))
        };
        assert_eq!(
            place("    at pay (DIR/src/pay.ts:2:3)"),
            pay(2, Some("two"))
        );
        assert_eq!(
            place("    at async URL/src/pay.ts:1:1"),
            pay(1, Some("one"))
        );
        assert_eq!(
            place("    at async pay (URL/src/pay.ts:3:1) {"),
            pay(3, None)
        );
        // What a message says is no place, unless it is Python's.
        assert_eq!(place("pay.ts:2: ValueError"), None);
        let python = Code {
            innermost: Innermost::Last,
            ..code
        };
        let found = python
            .place("pay.ts:2: ValueError\nE   a b.ts:1: no\n")
            .unwrap();
        assert_eq!((found.file.as_str(), found.line), ("src/pay.ts", 2));
        assert_eq!(python.place(".env:1: x"), None);
        assert_eq!(place("URL/src/pay.ts:2"), pay(2, Some("two")));
        assert_eq!(
            place("at URL/src/x/target/own.ts:1:1").map(|p| p.0),
            Some("src/x/target/own.ts".into())
        );
        assert_eq!(place("src/pay.ts:2:in 'pay'"), pay(2, Some("two")));
        assert_eq!(
            place("at URL/a%20b.ts:1:1"),
            Some(("a b.ts".into(), 1, Some("one".into())))
        );
        for none in [
            "at x (DIR/node_modules/x/i.js:1:1)",
            "at Session.tap (DIR/client/ts/src/session.ts:1:1)",
            "at node:internal/process:1:1",
            "at /nowhere/else.js:1:1",
            "at pay (DIR/src/pay.ts:0:0)",
            "at x (DIR/target/out.js:1:1)",
            "no such thing at src/pay.ts:2",
            "error: 12:30",
            "",
        ] {
            assert_eq!(place(none), None, "{none}");
        }
    }
}
