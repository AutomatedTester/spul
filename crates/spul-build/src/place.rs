//! Which line of the project's own code a failure's stack names.

use std::path::{Path, PathBuf};

use spul_protocol::protocol::Place;

/// Directories whose code the project did not write.
const NOT_OWN: [&str; 7] = [
    "node_modules",
    "site-packages",
    ".venv",
    "venv",
    "vendor",
    "target",
    ".git",
];

/// Spul's own client, which Spul's tests import by its path: what a test
/// calls, and not the line that failed.
const CLIENT: &str = "client/ts/src/";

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

    fn in_line(&self, line: &str) -> Option<Place> {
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
        // panicked at src/pay.rs:3:9:` and `src/pay.py:3: ValueError`.
        let after = |mark: &str| line.rfind(mark).map(|at| &line[at + mark.len()..]);
        [
            after(" ("),
            after("panicked at "),
            after("at async "),
            after("at "),
            Some(line),
        ]
        .into_iter()
        .flatten()
        .find_map(|text| {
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
        let mut parts = within.components();
        if line == 0 || parts.any(|p| NOT_OWN.iter().any(|n| p.as_os_str() == *n)) {
            return None;
        }
        let file = within.to_string_lossy().replace('\\', "/");
        if file.starts_with(CLIENT) {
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
        assert_eq!(place("pay.ts:2: ValueError"), pay(2, Some("two")));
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
            "error: 12:30",
            "",
        ] {
            assert_eq!(place(none), None, "{none}");
        }
    }
}
