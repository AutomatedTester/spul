//! The projects measurements run on: small ones kept in this crate, a
//! generated large one, and this repository itself, whose files an edit puts
//! back.

use std::path::{Path, PathBuf};

use tempfile::TempDir;

/// Copies the sample project `name` out of `repo` to a directory of its own. A
/// file kept as `<name>.sample` becomes `<name>`: under its own name, a
/// `pyproject.toml` or a `Gemfile` would make the sample one of this
/// repository's projects.
pub fn copy(repo: &Path, name: &str) -> Result<TempDir, String> {
    let from = repo.join("crates/spul-bench/samples").join(name);
    let to = temp()?;
    copy_dir(&from, to.path()).map_err(|e| format!("cannot copy {}: {e}", from.display()))?;
    Ok(to)
}

fn temp() -> Result<TempDir, String> {
    tempfile::Builder::new()
        .prefix("spul-bench-")
        .tempdir()
        .map_err(|e| format!("cannot make a temp directory: {e}"))
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let to = to.join(name.strip_suffix(".sample").unwrap_or(&name));
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

/// An npm workspace of `packages` packages with `tests` tests and `modules`
/// source modules of about a hundred lines each. Each
/// package but the first depends on the one before it in its group of ten, so
/// the graph has edges to follow.
pub fn large(packages: u32, tests: u32, modules: u32) -> Result<TempDir, String> {
    let repo = temp()?;
    let write = |path: String, text: String| {
        let path = repo.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a file is in a directory"))
            .and_then(|()| std::fs::write(&path, text))
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    };
    write("spul.toml".into(), String::new())?;
    write(
        "package.json".into(),
        r#"{ "name": "large", "private": true, "workspaces": ["packages/*"] }"#.into(),
    )?;
    for p in 0..packages {
        let deps = match p % 10 {
            0 => String::new(),
            _ => format!(r#", "dependencies": {{ "@large/p{}": "1.0.0" }}"#, p - 1),
        };
        write(
            format!("packages/p{p}/package.json"),
            format!(
                r#"{{ "name": "@large/p{p}", "version": "1.0.0", "type": "module", "scripts": {{ "test": "node --test" }}{deps} }}"#
            ),
        )?;
        write(
            format!("packages/p{p}/add.js"),
            format!("export const add = (n) => n + {p};\n"),
        )?;
        for m in 0..modules {
            let mut module = String::new();
            for f in 0..33 {
                module.push_str(&format!(
                    "/** Adds {f}, as module {m} of package {p} does. */\nexport const add{f} = (n) => n + {f};\n\n"
                ));
            }
            write(format!("packages/p{p}/src/module{m}.js"), module)?;
        }
        let mut suite = String::from(
            "import { test } from \"node:test\";\nimport assert from \"node:assert/strict\";\nimport { add } from \"./add.js\";\n\n",
        );
        for t in 0..tests {
            suite.push_str(&format!(
                "test(\"adds to {t}\", () => assert.equal(add({t}), {}));\n",
                t + p
            ));
        }
        write(format!("packages/p{p}/add.test.js"), suite)?;
    }
    Ok(repo)
}

/// A file being edited over and over, put back as it was when this is dropped.
pub struct Edit {
    path: PathBuf,
    original: String,
    find: String,
    replace: String,
    /// What the next edit writes for `{n}`.
    n: u64,
}

impl Edit {
    pub fn new(path: PathBuf, find: &str, replace: &str) -> Result<Self, String> {
        let original = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        if original.matches(find).count() != 1 {
            return Err(format!("{} does not have {find:?} once", path.display()));
        }
        // Later than any earlier run's, so none of its passes answer for it.
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        Ok(Self {
            path,
            original,
            find: find.to_owned(),
            replace: replace.to_owned(),
            n,
        })
    }

    /// Saves the file with a change no earlier edit made.
    pub fn save(&mut self) -> Result<(), String> {
        let change = self.replace.replace("{n}", &self.n.to_string());
        self.n += 1;
        std::fs::write(&self.path, self.original.replace(&self.find, &change))
            .map_err(|e| format!("cannot edit {}: {e}", self.path.display()))
    }
}

impl Drop for Edit {
    fn drop(&mut self) {
        if let Err(e) = std::fs::write(&self.path, &self.original) {
            eprintln!("spul-bench: cannot put {} back: {e}", self.path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_edit_is_new_and_the_file_is_put_back() {
        let dir = temp().unwrap();
        let path = dir.path().join("a.js");
        std::fs::write(&path, "const n = 0;\n").unwrap();
        let read = || std::fs::read_to_string(&path).unwrap();
        let mut edit = Edit::new(path.clone(), "n = 0", "n = {n}").unwrap();
        edit.save().unwrap();
        let first = read();
        edit.save().unwrap();
        assert!(
            first.starts_with("const n = 1") && first != read(),
            "{first}"
        );
        drop(edit);
        assert_eq!(read(), "const n = 0;\n");
        assert!(Edit::new(path, "absent", "x").is_err());
    }

    #[test]
    fn a_copy_gives_a_sample_its_files_own_names() {
        let repo = temp().unwrap();
        let from = repo.path().join("crates/spul-bench/samples/one/inner");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join("pyproject.toml.sample"), "a").unwrap();
        std::fs::write(from.join("b.py"), "b").unwrap();
        let copy = copy(repo.path(), "one").unwrap();
        assert!(copy.path().join("inner/pyproject.toml").is_file());
        assert!(copy.path().join("inner/b.py").is_file());
    }

    #[test]
    fn the_large_workspace_has_the_packages_and_tests_asked_for() {
        let repo = large(12, 3, 2).unwrap();
        let read = |path: &str| std::fs::read_to_string(repo.path().join(path)).unwrap();
        assert_eq!(
            read("packages/p11/add.test.js").matches("test(\"").count(),
            3
        );
        assert!(read("packages/p11/package.json").contains("@large/p10"));
        assert!(!read("packages/p10/package.json").contains("dependencies"));
        assert!(read("packages/p11/src/module1.js").lines().count() > 90);
        assert!(!repo.path().join("packages/p11/src/module2.js").exists());
        assert!(!repo.path().join("packages/p12").exists());
    }
}
