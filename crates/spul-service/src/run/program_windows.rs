//! Finding the program a service starts on Windows, so that one `start` in
//! `spul.toml` works on every system. Windows looks for a relative program
//! in Spul's own directory rather than the service's, finds a script such as
//! `npm.cmd` only by its whole name, and has a Python environment's programs
//! in `Scripts` rather than `bin`.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// What a program's name may end in, the first that is there being it.
const ENDINGS: [&str; 4] = ["exe", "com", "cmd", "bat"];

/// Where `program`, started in `dir` with `vars` added to Spul's own
/// environment, is.
pub(super) fn found(program: &str, dir: &Path, vars: &BTreeMap<String, String>) -> PathBuf {
    let path = vars
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("PATH"));
    let path = path.map_or_else(|| std::env::var_os("PATH"), |(_, p)| Some(p.into()));
    on_path(program, dir, path.as_deref())
}

/// The same, where `path` is the service's `PATH`. Without one, `program`
/// itself is for the system to find, or to say that it cannot.
fn on_path(program: &str, dir: &Path, path: Option<&OsStr>) -> PathBuf {
    if !program.contains(['/', '\\']) {
        return path
            .into_iter()
            .flat_map(std::env::split_paths)
            .find_map(|dir| runnable(&dir.join(program)))
            .unwrap_or_else(|| program.into());
    }
    let at = dir.join(program);
    runnable(&at).or_else(|| in_scripts(&at)).unwrap_or(at)
}

/// The file `at` names, with the ending it leaves out.
fn runnable(at: &Path) -> Option<PathBuf> {
    let ending = at.extension().and_then(OsStr::to_str).unwrap_or_default();
    if ENDINGS.iter().any(|e| ending.eq_ignore_ascii_case(e)) {
        return at.is_file().then(|| at.to_path_buf());
    }
    // Added, not set: python3.12 has no ending.
    let ended = |ending| {
        let mut name = at.as_os_str().to_owned();
        name.push(".");
        name.push(ending);
        PathBuf::from(name)
    };
    ENDINGS.into_iter().map(ended).find(|p| p.is_file())
}

/// The program of a Python environment that `at` names as it is on other
/// systems: `.venv/bin/pytest` is `.venv/Scripts/pytest.exe`. The
/// interpreter has only the one name there, not `python3` too.
fn in_scripts(at: &Path) -> Option<PathBuf> {
    let bin = at.parent().filter(|bin| bin.ends_with("bin"))?;
    let env = bin.parent()?;
    if !env.join("pyvenv.cfg").is_file() {
        return None;
    }
    let scripts = env.join("Scripts");
    let name = at.file_name()?;
    runnable(&scripts.join(name)).or_else(|| {
        let version = name.to_str()?.strip_prefix("python")?;
        let versioned = version.chars().all(|c| c.is_ascii_digit() || c == '.');
        versioned.then(|| runnable(&scripts.join("python")))?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory with these files.
    fn holding(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let file = dir.path().join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "").unwrap();
        }
        dir
    }

    #[test]
    fn a_relative_program_is_in_the_services_directory() {
        let dir = holding(&["tools/billing.exe", "run.cmd", "run.sh", "v1.2.exe"]);
        for (program, file) in [
            ("tools/billing", "tools/billing.exe"),
            ("tools/billing.exe", "tools/billing.exe"),
            ("./run", "run.cmd"),
            ("./v1.2", "v1.2.exe"),
            // Not there, or not a program: the error names it.
            ("tools/none", "tools/none"),
            ("./run.sh", "run.sh"),
        ] {
            let found = on_path(program, dir.path(), None);
            assert_eq!(found, dir.path().join(file), "{program}");
        }
    }

    #[test]
    fn an_environments_programs_are_in_its_scripts() {
        let dir = holding(&[
            ".venv/pyvenv.cfg",
            ".venv/Scripts/python.exe",
            ".venv/Scripts/pytest.exe",
            "go/bin/python/none",
            "go/Scripts/tool.exe",
        ]);
        for (program, file) in [
            (".venv/bin/python", ".venv/Scripts/python.exe"),
            (".venv/bin/python3", ".venv/Scripts/python.exe"),
            (".venv/bin/python3.12", ".venv/Scripts/python.exe"),
            (".venv/bin/pytest", ".venv/Scripts/pytest.exe"),
            (".venv/Scripts/pytest", ".venv/Scripts/pytest.exe"),
            (".venv/bin/pythonic", ".venv/bin/pythonic"),
            // No environment, so what it says.
            ("go/bin/tool", "go/bin/tool"),
        ] {
            let found = on_path(program, dir.path(), None);
            assert_eq!(found, dir.path().join(file), "{program}");
        }
    }

    #[test]
    fn a_bare_name_is_the_first_on_the_path() {
        let dir = holding(&["a/other.exe", "b/npm", "b/npm.cmd", "c/npm.exe"]);
        let dirs = ["a", "b", "c"].map(|d| dir.path().join(d));
        let path = std::env::join_paths(&dirs).unwrap();
        let find = |program| on_path(program, dir.path(), Some(&path));
        assert_eq!(find("npm"), dirs[1].join("npm.cmd"));
        assert_eq!(find("npm.exe"), dirs[2].join("npm.exe"));
        assert_eq!(find("none"), Path::new("none"));
    }
}
