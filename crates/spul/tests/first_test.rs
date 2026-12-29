//! What `spul init` leaves in a project that had no `spul.toml`, held to
//! what `spec/skills.md` says of it ("A first test").

use std::{fs, path::Path, process::Command};

use tempfile::TempDir;

/// A repository named `shop` holding `files`.
fn repo(files: &[(&str, &str)]) -> (TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("shop");
    fs::create_dir_all(root.join(".git")).unwrap();
    for (path, text) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    (dir, root)
}

fn init(root: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_spul"))
        .arg("init")
        .args(args)
        .current_dir(root)
        .output()
        .unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.code().unwrap(), String::from_utf8(text).unwrap())
}

fn read(root: &Path, path: &str) -> String {
    fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// A Vite app whose build fails at once, so that no browser is needed.
const VITE: &str = r#"{
  "name": "web",
  "type": "module",
  "scripts": {
    "build": "node -e \"process.exit(1)\""
  },
  "dependencies": { "react": "19" },
  "devDependencies": { "vite": "7", "typescript": "5", "spul": "0.1.0" }
}
"#;
const PAGE: (&str, &str) = ("index.html", "<h1>Shop</h1>");
const CONFIG: (&str, &str) = ("vite.config.ts", "export default {}");

#[test]
fn a_new_project_gets_its_settings_a_script_and_a_test() {
    let (_dir, root) = repo(&[("package.json", VITE), PAGE, CONFIG]);
    let (code, said) = init(&root, &["--check"]);
    assert_eq!(code, 1, "{said}");
    for file in ["spul.toml", ".gitignore", "e2e/first.test.ts"] {
        assert!(said.contains(&format!("would write {file}\n")), "{said}");
        assert!(!root.join(file).exists());
    }
    assert!(said.contains("would change package.json\n"), "{said}");
    assert_eq!(read(&root, "package.json"), VITE);

    let (code, said) = init(&root, &[]);
    assert_eq!(code, 0, "{said}");
    assert!(read(&root, "spul.toml").contains("Tests open http://"));
    assert_eq!(read(&root, ".gitignore"), "target/spul/\n");
    assert_eq!(
        read(&root, "package.json"),
        VITE.replace(
            "exit(1)\\\"\"\n",
            "exit(1)\\\"\",\n    \"test\": \"node --test \\\"e2e/**/*.test.ts\\\"\"\n"
        )
    );
    let test = read(&root, "e2e/first.test.ts");
    assert!(
        test.starts_with("import { test } from \"spul\";\n"),
        "{test}"
    );
    assert!(test.contains("await session.open(\"http://"), "{test}");
    assert!(said.contains("it only opens the app"), "{said}");
    assert!(said.contains("build failed"), "{said}");

    // Later runs leave all of it to the project.
    fs::remove_dir_all(root.join("e2e")).unwrap();
    fs::write(root.join("package.json"), VITE).unwrap();
    fs::remove_file(root.join(".gitignore")).unwrap();
    for args in [&["--check"][..], &[], &["--config"]] {
        let (code, said) = init(&root, args);
        assert_eq!(code, 0, "{said}");
        assert_eq!(read(&root, "package.json"), VITE);
        assert!(!root.join("e2e").exists() && !root.join(".gitignore").exists());
    }
}

#[test]
fn no_test_leaves_the_script_and_the_test_out() {
    let (_dir, root) = repo(&[("package.json", VITE), PAGE, CONFIG]);
    let (code, said) = init(&root, &["--no-test"]);
    assert_eq!(code, 0, "{said}");
    assert!(root.join("spul.toml").exists());
    assert_eq!(read(&root, ".gitignore"), "target/spul/\n");
    assert_eq!(read(&root, "package.json"), VITE);
    assert!(!root.join("e2e").exists());
}

#[test]
fn a_project_with_tests_or_without_the_package_gets_no_test() {
    let unit = VITE.replace("\"build\"", "\"test:unit\": \"vitest\",\n    \"build\"");
    let without = VITE.replace(", \"spul\": \"0.1.0\"", "");
    let old = ("e2e/old.spec.ts", "");
    for (manifest, more, why) in [
        (unit.as_str(), None, "test:unit script"),
        (without.as_str(), None, "npm install --save-dev spul"),
        (VITE, Some(old), "e2e has files already"),
    ] {
        let mut files = vec![("package.json", manifest), PAGE, CONFIG];
        files.extend(more);
        let (_dir, root) = repo(&files);
        let (code, said) = init(&root, &[]);
        assert_eq!(code, 0, "{said}");
        assert!(said.contains("wrote no first test: "), "{said}");
        assert!(said.contains(why), "{said}");
        assert_eq!(read(&root, "package.json"), manifest);
        assert!(!root.join("e2e/first.test.ts").exists());
        assert!(root.join("spul.toml").exists());
    }
}

#[test]
fn the_test_is_in_the_language_of_the_app() {
    let script = VITE.replace(", \"typescript\": \"5\"", "");
    let common = |manifest: &str| manifest.replace("  \"type\": \"module\",\n", "");
    for (manifest, extension) in [
        (script.clone(), "js"),
        (common(&script), "mjs"),
        (common(VITE), "mts"),
    ] {
        let (_dir, root) = repo(&[("web/package.json", &manifest), ("web/index.html", "")]);
        let (code, said) = init(&root, &["--check"]);
        assert_eq!(code, 1, "{said}");
        let test = format!("would write web/e2e/first.test.{extension}\n");
        assert!(said.contains(&test), "{said}");
    }
}

#[test]
fn git_is_told_once_to_ignore_what_spul_records() {
    for (old, new) in [
        ("node_modules", "node_modules\ntarget/spul/\n"),
        ("dist\r\n", "dist\r\ntarget/spul/\r\n"),
        ("/target\n", "/target\n"),
        ("target/spul\n", "target/spul\n"),
        ("# target\n", "# target\ntarget/spul/\n"),
    ] {
        let (_dir, root) = repo(&[("package.json", VITE), PAGE, CONFIG, (".gitignore", old)]);
        let (code, said) = init(&root, &["--no-test"]);
        assert_eq!(code, 0, "{said}");
        assert_eq!(read(&root, ".gitignore"), new);
    }
    let (_dir, root) = repo(&[("package.json", VITE), PAGE, CONFIG]);
    fs::remove_dir(root.join(".git")).unwrap();
    let (code, said) = init(&root, &["--no-test"]);
    assert_eq!(code, 0, "{said}");
    assert!(!root.join(".gitignore").exists(), "{said}");
}
