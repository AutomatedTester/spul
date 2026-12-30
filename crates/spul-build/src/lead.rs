//! Leading what runs in a copy of a repository to the copy, where the
//! environment names the original.

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    process::Command,
};

#[cfg_attr(windows, path = "lead/spelling_windows.rs")]
#[cfg_attr(not(windows), path = "lead/spelling_unix.rs")]
mod spelling;

use spelling::{
    after_place, drive_at, either_of, is_program, on_this_drive, plain, same_name, spelled,
};

/// Lists of directories, each led only where it was copied: the original's
/// `target` is not, and may hold a tool that is needed.
const LISTS: [&str; 11] = [
    "PATH",
    "VIRTUAL_ENV",
    "PYTHONPATH",
    "NODE_PATH",
    "CLASSPATH",
    "RUBYLIB",
    "GEM_HOME",
    "GEM_PATH",
    "LD_LIBRARY_PATH",
    "DYLD_LIBRARY_PATH",
    "PKG_CONFIG_PATH",
];

/// From what was copied to its copy.
#[derive(Debug)]
pub(crate) struct Lead {
    places: Vec<(PathBuf, PathBuf)>,
    set: Vec<(OsString, OsString)>,
}

impl Lead {
    /// From the repository at `root`, and what else is in `places`.
    pub(crate) fn new(root: &Path, copy: &Path, places: &[(PathBuf, PathBuf)]) -> Lead {
        let mut all = Vec::new();
        // The original as it was named, and as it really is.
        for from in [Some(root.to_path_buf()), real(root)] {
            all.extend(
                from.filter(|f| f.is_absolute())
                    .map(|f| (plain(&f), plain(copy))),
            );
        }
        all.extend(places.iter().map(|(from, to)| (plain(from), plain(to))));
        Lead {
            places: all,
            set: Vec::new(),
        }
    }

    /// Also gives each command this variable, whatever it had.
    pub(crate) fn set(mut self, name: &str, value: &str) -> Lead {
        self.set.push((name.into(), value.into()));
        self
    }

    /// Leads what `cmd` is given, and what it would inherit.
    pub(crate) fn apply(&self, cmd: &mut Command) {
        let given: Vec<(OsString, Option<OsString>)> = cmd
            .get_envs()
            .map(|(name, value)| (name.to_owned(), value.map(OsStr::to_owned)))
            .collect();
        let inherited = std::env::vars_os()
            .filter(|(name, _)| !given.iter().any(|(g, _)| same_name(g, name)))
            .map(|(name, value)| (name, Some(value)));
        let all: Vec<_> = inherited.chain(given.iter().cloned()).collect();
        for (name, value) in all {
            let Some(value) = value else { continue };
            let led = self.value(&name, &value);
            if led != value {
                cmd.env(name, led);
            }
        }
        if let Some(dir) = cmd.get_current_dir().map(Path::to_path_buf) {
            cmd.env("PWD", dir);
        }
        cmd.envs(self.set.iter().map(|(name, value)| (name, value)));
    }

    /// The variables of this process that name the original, naming the
    /// copy.
    pub(crate) fn led(&self) -> BTreeMap<String, String> {
        std::env::vars_os()
            .filter_map(|(name, value)| {
                let led = self.value(&name, &value);
                let changed = led != value;
                changed.then(|| Some((name.into_string().ok()?, led.into_string().ok()?)))?
            })
            .collect()
    }

    fn value(&self, name: &OsStr, value: &OsStr) -> OsString {
        if LISTS.iter().any(|l| same_name(name, OsStr::new(l))) {
            let led = std::env::split_paths(value).map(|p| led(p, &self.places));
            return std::env::join_paths(led).unwrap_or_else(|_| value.to_owned());
        }
        match value.to_str() {
            Some(text) => {
                let there = moved_through_links(&moved(text, &self.places), &self.places);
                // A tool in what is not copied, such as `target`. Data there
                // could be written.
                if is_program(Path::new(text)) && !Path::new(&there).exists() {
                    return value.to_owned();
                }
                there.into()
            }
            None => value.to_owned(),
        }
    }
}

/// Where `path` really is, if it is there.
fn real(path: &Path) -> Option<PathBuf> {
    Some(plain(&path.canonicalize().ok()?))
}

/// `text` with each path that leads into one of `places` through links, as
/// one through `~/app` to `/data/app` does, leading to its copy.
fn moved_through_links(text: &str, places: &[(PathBuf, PathBuf)]) -> String {
    let splits = |c: char| c.is_whitespace() || ":=,;?&'\"()<>|".contains(c);
    let mut out = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        let drive = drive_at(rest);
        // The `:` of a drive is not the end of a path.
        let end = rest[drive..].find(splits).map_or(rest.len(), |at| {
            let at = drive + at;
            at + rest[at..].chars().next().map_or(0, char::len_utf8)
        });
        let (piece, after) = rest.split_at(end);
        rest = after;
        let path = piece.trim_end_matches(splits);
        let from = if drive > 0 {
            // Without the slashes of `file:///C:/x`.
            Some(drive - "C:".len())
        } else {
            // `///x` comes after `file:`, and `//x` names a host.
            match path.len() - path.trim_start_matches('/').len() {
                // One on the current drive.
                0 if on_this_drive(path) => Some(0),
                0 | 2 => None,
                1 => Some(0),
                slashes => Some(slashes - 1),
            }
        };
        let copy = from.and_then(|from| {
            let copy = copy_of(Path::new(&path[from..]), places)?;
            Some((from, copy))
        });
        match copy {
            Some((from, copy)) => {
                out.push_str(&path[..from]);
                let separator = separator_in(&path[from..]);
                out.push_str(&spelled(&copy.to_string_lossy(), separator));
                out.push_str(&piece[path.len()..]);
            }
            None => out.push_str(piece),
        }
    }
    out
}

/// What stands between the names in `path`: on Windows `\`, `/`, or the
/// `\\` of a `\` in quotes.
fn separator_in(path: &str) -> &'static str {
    match path.find(['/', '\\']).map(|at| &path[at..]) {
        Some(first) if first.starts_with(r"\\") => r"\\",
        Some(first) if first.starts_with('\\') => r"\",
        _ => "/",
    }
}

/// Where in the copy `path`, of which the end may not be there yet, is.
fn copy_of(path: &Path, places: &[(PathBuf, PathBuf)]) -> Option<PathBuf> {
    let (there, real) = path.ancestors().find_map(|a| Some((a, real(a)?)))?;
    let rest = path.strip_prefix(there).ok()?;
    places.iter().find_map(|(from, to)| {
        let inside = real.strip_prefix(from).ok()?.join(rest);
        // Not joined to nothing, which would end it in a `/`.
        Some(to.components().chain(inside.components()).collect())
    })
}

/// Where the copy of `path` is, if it was copied.
fn led(path: PathBuf, places: &[(PathBuf, PathBuf)]) -> PathBuf {
    // A relative one is read from where a command runs, in the copy.
    if !path.is_absolute() {
        return path;
    }
    let real = real(&path);
    let named = [Some(&path), real.as_ref()];
    let copy = named.into_iter().flatten().find_map(|path| {
        let at = |(from, to): &(PathBuf, PathBuf)| Some(to.join(path.strip_prefix(from).ok()?));
        places.iter().filter_map(at).find(|at| at.exists())
    });
    copy.unwrap_or(path)
}

/// `text` with each path into one of `places` leading to its copy. A path
/// that only starts with the same letters, `/x/app-lib` for `/x/app`, is
/// another place, and so is one that only ends with them, `/home/app` for
/// `/app`. On Windows a path is found whatever its case and separators, and
/// its copy is given the same separators.
pub fn moved(text: &str, places: &[(PathBuf, PathBuf)]) -> String {
    let places: Vec<_> = places
        .iter()
        .map(|(from, to)| (plain(from), plain(to)))
        .collect();
    let places: Vec<_> = places
        .iter()
        .map(|(from, to)| (from.to_string_lossy(), to.to_string_lossy()))
        .collect();
    let firsts: BTreeSet<char> = places
        .iter()
        .filter_map(|(f, _)| f.chars().next())
        .flat_map(either_of)
        .collect();
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        // Most places start alike, and most of a text is in none.
        let at = if firsts.contains(&c) {
            &places[..]
        } else {
            &[]
        };
        let here = at.iter().find_map(|(from, to)| {
            let (after, separator) = after_place(rest, from)?;
            let goes_on = |c: char| c.is_alphanumeric() || "-_.".contains(c);
            (!after.starts_with(goes_on)).then_some((after, separator, to))
        });
        let here = here.filter(|_| {
            let before = &text[..text.len() - rest.len()];
            starts_a_path(before)
                || (drive_at(rest) > 0 && (before.ends_with(r"\\?\") || ends_in_an_option(before)))
        });
        match here {
            Some((after, separator, to)) => {
                out.push_str(&spelled(to, separator));
                rest = after;
            }
            None => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    out
}

/// Whether a path can start after `before`: `file://`, `a=` and `-I`, but
/// not `/home` or `https://example.com`.
fn starts_a_path(before: &str) -> bool {
    let parts = |c: char| !(c.is_alphanumeric() || "/\\-_.~%$@{}+".contains(c));
    let word = before.rsplit(parts).next().unwrap_or(before);
    let slashes = word.len() > 1 && word.bytes().all(|b| b == b'/');
    let option = word.starts_with('-') && !word.contains(['/', '\\', '.']);
    word.is_empty() || slashes || option
}

/// Whether `before` ends in an option as Microsoft's tools have them, such
/// as `/Fo`, which a drive can follow.
fn ends_in_an_option(before: &str) -> bool {
    let letters = before.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let word = letters.strip_suffix('/');
    letters.len() < before.len()
        && word.is_some_and(|w| w.is_empty() || w.ends_with([' ', '\t', '\n', '"', '=']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_into_the_repository_leads_to_what_was_copied_of_it() {
        let dir = tempfile::tempdir().unwrap();
        let (root, copy) = (dir.path().join("app"), dir.path().join("copy"));
        for d in ["app/.venv/bin", "app/target", "copy/.venv/bin", "app-2/bin"] {
            std::fs::create_dir_all(dir.path().join(d)).unwrap();
        }
        let places = [(root.clone(), copy.clone())];
        let led = |path: PathBuf| led(path, &places);
        assert_eq!(led(root.join(".venv/bin")), copy.join(".venv/bin"));
        assert_eq!(led(root.join("target")), root.join("target"), "not copied");
        let other = dir.path().join("app-2/bin");
        assert_eq!(led(other.clone()), other);
        assert_eq!(led("src".into()), PathBuf::from("src"));
    }

    #[test]
    fn what_a_command_is_given_and_inherits_names_the_copy() {
        let [r, c] = ["/r", "/c"].map(|dir| format!("{}{dir}", spelling::DRIVE));
        let root = format!("{r}/app");
        let lead = Lead::new(Path::new(&root), Path::new(&c), &[]).set("SPUL_URL", "none");
        let mut cmd = Command::new("true");
        cmd.current_dir(format!("{c}/web"))
            .env("OUT_DIR", format!("{r}/app/data"))
            .env("DATABASE_URL", format!("file:{r}/app/db.sqlite?mode=rw"))
            .env("OTHER", format!("{r}/app-2/data"))
            .env("SPUL_URL", "ws://here")
            .env_remove("GONE");
        lead.apply(&mut cmd);
        let of = |name: &str| {
            let mut all = cmd.get_envs();
            let (_, value) = all.find(|(n, _)| *n == name).unwrap();
            value.map(|v| v.to_string_lossy().into_owned())
        };
        assert_eq!(of("OUT_DIR").unwrap(), format!("{c}/data"));
        assert_eq!(
            of("DATABASE_URL").unwrap(),
            format!("file:{c}/db.sqlite?mode=rw")
        );
        assert_eq!(of("OTHER").unwrap(), format!("{r}/app-2/data"));
        assert_eq!(of("PWD").unwrap(), format!("{c}/web"));
        assert_eq!(of("SPUL_URL").unwrap(), "none");
        assert_eq!(of("GONE"), None);
    }

    #[test]
    fn only_a_whole_path_is_moved() {
        let places = [("/app".into(), "/c".into())];
        for (text, led) in [
            ("/app/x:/app", "/c/x:/c"),
            ("file:///app/x", "file:///c/x"),
            ("-I/app/inc --out=/app", "-I/c/inc --out=/c"),
            ("#!/app/bin/python", "#!/c/bin/python"),
            ("'/app'", "'/c'"),
        ] {
            assert_eq!(moved(text, &places), led);
        }
        for text in [
            "/home/app",
            "/usr/src/app/x",
            "https://example.com/app",
            "./app",
            "$HOME/app",
            "/app-2",
        ] {
            assert_eq!(moved(text, &places), text);
        }
    }

    #[test]
    fn a_long_text_is_gone_through_once() {
        let places: Vec<_> = (0..2000)
            .map(|n| (format!("/app/{n}").into(), "/c".into()))
            .collect();
        let start = std::time::Instant::now();
        moved(&"x".repeat(300_000), &places);
        moved(&"x/app".repeat(2_000), &places);
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
    }
}
