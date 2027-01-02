//! The JavaScript projects a repository can hold: one package, a workspace of
//! npm's, pnpm's or Yarn's, and projects of their own below the root.

use std::fs;
use std::path::Path;

use spul_build::{driver::Driver, npm::Npm, BuildAdapter};
use spul_protocol::protocol::{BuildRunParams, ItemOutcome, RunItem, Selection, TestRunParams};
use tempfile::TempDir;

fn repo(files: &[(&str, &str)]) -> TempDir {
    let t = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = t.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    t
}

/// Each package, with the packages it depends on.
fn packages(root: &Path) -> Vec<(String, Vec<String>)> {
    let targets = Npm::new(root).targets().unwrap();
    let mut found: Vec<_> = targets.into_iter().map(|t| (t.id, t.deps)).collect();
    found.sort();
    found
}

fn names(root: &Path) -> Vec<String> {
    packages(root).into_iter().map(|(id, _)| id).collect()
}

fn inputs(root: &Path, id: &str) -> Vec<String> {
    let targets = Npm::new(root).targets().unwrap();
    let target = targets.into_iter().find(|t| t.id == id).unwrap();
    let rel = |p: &std::path::PathBuf| p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
    let inputs = target.inputs.iter().map(rel);
    inputs.map(|p| p.replace('\\', "/")).collect()
}

fn wrong(root: &Path) -> String {
    Npm::new(root).targets().unwrap_err().to_string()
}

#[test]
fn a_repository_that_is_one_package_is_one_target() {
    let t = repo(&[
        (
            "package.json",
            r#"{"name":"shop","dependencies":{"react":"^19"}}"#,
        ),
        ("package-lock.json", "{}"),
        ("vite.config.ts", ""),
        ("src/App.tsx", "import { useState } from 'react';\n"),
        ("node_modules/react/package.json", r#"{"name":"react"}"#),
        ("dist/index.html", ""),
    ]);
    assert_eq!(packages(t.path()), [("npm:shop".into(), vec![])]);
    assert_eq!(
        inputs(t.path(), "npm:shop"),
        [
            "package-lock.json",
            "package.json",
            "src/App.tsx",
            "vite.config.ts"
        ]
    );
}

#[test]
fn a_package_with_no_name_is_called_by_its_directory() {
    // As the package.json of a Rails or Django app often is.
    let t = repo(&[
        ("web/package.json", r#"{"private":true}"#),
        ("web/yarn.lock", ""),
    ]);
    assert_eq!(names(t.path()), ["npm:web"]);
}

#[test]
fn pnpm_says_where_its_packages_are_in_a_file_of_its_own() {
    for list in [
        "# ours\npackages:\n  - 'apps/*' # each app\n\n  - \"libs/**\"\n  - '!**/old'\ncatalog:\n  - x\n",
        "catalog: {}\npackages: ['apps/*', \"libs/**\",\n  '!**/old']\n",
    ] {
        let t = repo(&[
            ("package.json", r#"{"name":"root","private":true}"#),
            ("pnpm-workspace.yaml", list),
            ("pnpm-lock.yaml", ""),
            (
                "apps/web/package.json",
                r#"{"name":"web","dependencies":{"ui":"workspace:*"}}"#,
            ),
            ("libs/deep/ui/package.json", r#"{"name":"ui"}"#),
            ("libs/old/package.json", r#"{"name":"old"}"#),
            ("libs/deep/ui/node_modules/x/package.json", r#"{"name":"x"}"#),
        ]);
        assert_eq!(
            packages(t.path()),
            [
                ("npm:ui".into(), vec![]),
                ("npm:web".into(), vec!["npm:ui".to_string()]),
            ],
            "{list}"
        );
        let web = inputs(t.path(), "npm:web");
        for shared in ["package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml"] {
            assert!(web.iter().any(|i| i == shared), "{shared}: {web:?}");
        }
    }
}

#[test]
fn a_pnpm_settings_file_with_no_packages_is_no_workspace() {
    // As create-next-app writes it.
    let t = repo(&[
        ("package.json", r#"{"name":"next-app"}"#),
        (
            "pnpm-workspace.yaml",
            "ignoredBuiltDependencies:\n  - sharp\n",
        ),
    ]);
    assert_eq!(names(t.path()), ["npm:next-app"]);
}

#[test]
fn workspace_patterns_can_have_stars_anywhere() {
    let t = repo(&[
        (
            "package.json",
            r#"{"workspaces":{"packages":["./packages/*/","plugin-*","apps/*/web","!packages/c"]}}"#,
        ),
        ("yarn.lock", ""),
        ("packages/a/package.json", r#"{"name":"a"}"#),
        ("packages/c/package.json", r#"{"name":"c"}"#),
        ("packages/notes/README.md", ""),
        ("packages/a/example/package.json", r#"{"name":"example"}"#),
        ("plugin-x/package.json", r#"{"name":"x"}"#),
        ("other/package.json", r#"{"name":"other"}"#),
        ("apps/one/web/package.json", r#"{"name":"one-web"}"#),
        ("apps/one/api/package.json", r#"{"name":"one-api"}"#),
    ]);
    assert_eq!(names(t.path()), ["npm:a", "npm:one-web", "npm:x"]);
}

#[test]
fn a_directory_with_a_lockfile_of_its_own_is_a_project_of_its_own() {
    let t = repo(&[
        ("package.json", r#"{"workspaces":["lib"]}"#),
        ("package-lock.json", "{}"),
        // Left behind in a workspace's package, which npm does not read.
        ("lib/package-lock.json", "{}"),
        ("lib/package.json", r#"{"name":"lib"}"#),
        (
            "examples/shop/package.json",
            r#"{"name":"shop","dependencies":{"lib":"^1","api":"file:../api"}}"#,
        ),
        ("examples/shop/pnpm-lock.yaml", ""),
        ("examples/api/package.json", r#"{"name":"api"}"#),
        ("examples/api/yarn.lock", ""),
        ("examples/notes/package.json", r#"{"name":"notes"}"#),
        ("tests/fixtures/app/package.json", r#"{"name":"app"}"#),
        ("tests/fixtures/app/package-lock.json", "{}"),
    ]);
    // `lib` at ^1 is the registry's, not the one here.
    assert_eq!(
        packages(t.path()),
        [
            ("npm:api".into(), vec![]),
            ("npm:lib".into(), vec![]),
            ("npm:shop".into(), vec!["npm:api".to_string()]),
        ]
    );
    let shop = inputs(t.path(), "npm:shop");
    assert_eq!(
        shop,
        ["examples/shop/package.json", "examples/shop/pnpm-lock.yaml"]
    );
    let dir = Npm::new(t.path()).package_dir("shop").unwrap();
    assert_eq!(dir, Some(t.path().join("examples/shop")));
}

#[test]
fn a_repository_with_no_package_at_its_root_can_have_one_below() {
    let t = repo(&[("README.md", "")]);
    assert_eq!(names(t.path()), [""; 0]);
    assert!(!Npm::new(t.path()).has_projects());
    let t = repo(&[
        ("frontend/package.json", r#"{"name":"frontend"}"#),
        ("frontend/package-lock.json", "{}"),
    ]);
    assert_eq!(names(t.path()), ["npm:frontend"]);
    assert!(Npm::new(t.path()).has_projects());
}

#[test]
fn samples_of_one_name_are_told_apart_by_their_place() {
    let t = repo(&[
        ("package.json", r#"{"name":"app"}"#),
        ("a/package.json", r#"{"name":"app"}"#),
        ("a/package-lock.json", "{}"),
        ("b/package.json", r#"{"name":"app"}"#),
        ("b/package-lock.json", "{}"),
    ]);
    assert_eq!(names(t.path()), ["npm:app", "npm:app@a", "npm:app@b"]);
    // npm refuses these itself.
    let t = repo(&[
        ("package.json", r#"{"workspaces":["a","b"]}"#),
        ("a/package.json", r#"{"name":"app"}"#),
        ("b/package.json", r#"{"name":"app"}"#),
    ]);
    let why = wrong(t.path());
    assert!(
        why.contains("two JavaScript packages are called app"),
        "{why}"
    );
}

#[test]
fn a_manifest_that_is_not_as_it_should_be_spoils_only_its_own_package() {
    let t = repo(&[
        (
            "package.json",
            "\u{feff}{\"name\":\"\",\"scripts\":{\"//\":[\"a note\"]},\"bin\":null,\"dependencies\":null}",
        ),
        ("odd/package.json", r#"{"name":"odd","scripts":null}"#),
        ("odd/yarn.lock", ""),
        // What a generator fills in.
        ("template/package.json", r#"{"name":{{name}}}"#),
        ("template/yarn.lock", ""),
        ("wrong/package.json", r#"{"name":"wrong",}"#),
        ("wrong/yarn.lock", ""),
    ]);
    let names = names(t.path());
    assert_eq!(names.len(), 3, "{names:?}");
    assert!(names.contains(&"npm:odd".into()) && names.contains(&"npm:wrong".into()));
    let managers = managers();
    for items in [
        test(t.path(), managers.path()),
        driver(t.path(), managers.path())
            .build(&BuildRunParams {
                targets: Some(vec!["npm:wrong".into()]),
                filter: None,
                max_bytes: None,
            })
            .unwrap()
            .items,
    ] {
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].outcome, ItemOutcome::ToolError);
        let why = items[0].reason.as_deref().unwrap();
        assert!(why.contains("bad ") && why.contains("wrong"), "{why}");
    }
}

#[test]
fn what_a_workspace_builds_is_none_of_its_packages() {
    let cjs = r#"{"type":"commonjs"}"#;
    let t = repo(&[
        ("package.json", "{}"),
        ("pnpm-workspace.yaml", "packages: ['packages/**']\n"),
        ("packages/a/package.json", r#"{"name":"a"}"#),
        ("packages/a/dist/cjs/package.json", cjs),
        ("packages/a/lib/cjs/package.json", cjs),
        (
            "packages/a/test/app/package.json",
            r#"{"name":"in-a-test"}"#,
        ),
        (
            "packages/nameless/package.json",
            r#"{"scripts":{"test":"node --test"}}"#,
        ),
    ]);
    assert_eq!(names(t.path()), ["npm:a", "npm:nameless"]);
}

#[test]
fn a_directory_with_a_manifest_is_part_of_the_package_it_is_in() {
    let t = repo(&[
        ("package.json", r#"{"name":"app"}"#),
        ("src/esm/package.json", r#"{"type":"module"}"#),
        ("src/esm/index.js", ""),
        ("functions/package.json", r#"{"name":"functions"}"#),
        ("functions/a.test.js", ""),
        ("api/package.json", r#"{"name":"api"}"#),
        ("api/yarn.lock", ""),
    ]);
    assert_eq!(
        inputs(t.path(), "npm:app"),
        [
            "functions/a.test.js",
            "functions/package.json",
            "package.json",
            "src/esm/index.js",
            "src/esm/package.json",
        ]
    );
}

#[test]
fn a_directory_a_manifest_takes_a_package_from_is_read() {
    let t = repo(&[
        (
            "app/package.json",
            r#"{"name":"app","dependencies":{"shared":"file:../shared","kit":"link:../kit","p":"file:../p.tgz","out":"file:../../out"}}"#,
        ),
        ("app/yarn.lock", ""),
        ("shared/package.json", r#"{"name":"shared"}"#),
        ("shared/i.js", ""),
        ("shared/node_modules/x/index.js", ""),
        ("p.tgz", ""),
        ("kit/package.json", r#"{"name":"@x/kit"}"#),
        ("kit/yarn.lock", ""),
    ]);
    assert_eq!(packages(t.path())[1].1, ["npm:@x/kit"]);
    let inputs = inputs(t.path(), "npm:app");
    for file in ["p.tgz", "shared/i.js", "shared/package.json"] {
        assert!(inputs.iter().any(|i| i == file), "{file}: {inputs:?}");
    }
    assert!(!inputs.iter().any(|i| i.contains("node_modules")));
}

/// Package managers that run a script as the real ones do, and note how they
/// were asked to in `asked` beside them: CI's machines lack some of them.
fn managers() -> TempDir {
    let run = r#"
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
const [tool, ...args] = process.argv.slice(2);
const here = basename(process.cwd());
appendFileSync(join(import.meta.dirname, "asked"), `${here}: ${tool} ${args.join(" ")}\n`);
if (args[0] !== "run") {
  if (existsSync("broken")) {
    console.error(`${tool} warn old\n${tool} error the lockfile is out of date`);
    process.exit(1);
  }
  // As long as another needs to ask for the same.
  if (existsSync("slow")) spawnSync(process.execPath, ["-e", "setTimeout(() => {}, 1000)"]);
  mkdirSync("node_modules");
  process.exit(0);
}
const { scripts } = JSON.parse(readFileSync("package.json", "utf8"));
process.exit(spawnSync(scripts[args[1]], { shell: true, stdio: "inherit" }).status);
"#;
    let t = repo(&[("run.mjs", run)]);
    for tool in ["npm", "pnpm", "yarn"] {
        if cfg!(windows) {
            let text = format!("@node \"%~dp0run.mjs\" {tool} %*\r\n");
            fs::write(t.path().join(format!("{tool}.cmd")), text).unwrap();
        } else {
            let path = t.path().join(tool);
            let text =
                format!("#!/bin/sh\nexec node \"$(dirname \"$0\")/run.mjs\" {tool} \"$@\"\n");
            fs::write(&path, text).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
    }
    t
}

fn driver(root: &Path, managers: &Path) -> Driver {
    Driver::new(root).with_adapter(Npm::new(root).with_managers_in(managers))
}

fn test(root: &Path, managers: &Path) -> Vec<RunItem> {
    let params = TestRunParams {
        selection: Selection::Affected,
        filter: None,
        ..Default::default()
    };
    driver(root, managers).test(&params).unwrap().items
}

fn asked(managers: &Path) -> Vec<String> {
    let text = fs::read_to_string(managers.join("asked")).unwrap_or_default();
    text.lines().map(str::to_string).collect()
}

const APP: &str =
    r#"{"name":"app","type":"module","scripts":{"build":"node -e \"\"","test":"node --test"}}"#;
const TEST: &str = "import { test } from 'node:test';\ntest('opens', () => {});\n";

#[test]
fn scripts_run_with_the_package_manager_the_project_uses() {
    for (lockfile, tool) in [
        ("package-lock.json", "npm"),
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("README.md", "npm"),
    ] {
        let t = repo(&[("package.json", APP), (lockfile, ""), ("a.test.js", TEST)]);
        let managers = managers();
        let items = test(t.path(), managers.path());
        let found: Vec<_> = items.iter().map(|i| (i.name.as_str(), i.outcome)).collect();
        assert_eq!(
            found,
            [("app::opens", ItemOutcome::Pass)],
            "{lockfile}: {items:?}"
        );
        let asked = asked(managers.path());
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(
            asked[0].ends_with(&format!(": {tool} run build")),
            "{asked:?}"
        );
        assert!(
            asked[1].ends_with(&format!(": {tool} run test")),
            "{asked:?}"
        );
    }
}

#[test]
fn a_manifest_that_names_its_package_manager_is_believed() {
    let named = APP.replacen('{', r#"{"packageManager":"pnpm@10.28.0+sha512.ab","#, 1);
    let t = repo(&[
        ("package.json", &named),
        ("package-lock.json", "{}"),
        ("a.test.js", TEST),
    ]);
    let managers = managers();
    test(t.path(), managers.path());
    let asked = asked(managers.path());
    assert!(asked[0].ends_with(": pnpm run build"), "{asked:?}");
}

#[test]
fn a_workspace_package_runs_its_scripts_in_its_directory() {
    let t = repo(&[
        ("package.json", r#"{"private":true}"#),
        ("pnpm-workspace.yaml", "packages: [packages/*]\n"),
        ("packages/one/package.json", APP),
        ("packages/one/a.test.js", TEST),
    ]);
    let managers = managers();
    let items = test(t.path(), managers.path());
    assert_eq!(items[0].outcome, ItemOutcome::Pass, "{items:?}");
    assert_eq!(
        asked(managers.path()),
        ["one: pnpm run build", "one: pnpm run test"]
    );
}

#[test]
fn a_package_manager_that_is_not_installed_is_a_tool_error_that_says_so() {
    let t = repo(&[("package.json", APP), ("pnpm-lock.yaml", "")]);
    let none = tempfile::tempdir().unwrap();
    let report = driver(t.path(), none.path())
        .build(&BuildRunParams {
            targets: None,
            filter: None,
            max_bytes: None,
        })
        .unwrap();
    assert_eq!(report.items[0].outcome, ItemOutcome::ToolError);
    let why = report.items[0].reason.as_deref().unwrap();
    assert!(why.contains("cannot run pnpm for app"), "{why}");
    assert!(why.contains("corepack enable"), "{why}");
}

#[test]
fn starters_other_names_for_the_test_and_type_check_scripts_count() {
    // create-vue's.
    let t = repo(&[
        (
            "package.json",
            r#"{"name":"vue-app","type":"module","scripts":{"test:unit":"node --test","type-check":"node -e \"\""}}"#,
        ),
        ("a.test.js", TEST),
    ]);
    let managers = managers();
    let items = test(t.path(), managers.path());
    assert_eq!(items[0].name, "vue-app::opens");
    let checks = Npm::new(t.path())
        .check_targets(&["npm:vue-app".into()])
        .unwrap();
    assert_eq!(checks[0].name, "check: npm typecheck vue-app");
    assert_eq!(checks[0].outcome, ItemOutcome::Pass);
}

#[test]
fn what_spul_keeps_in_the_package_at_the_root_is_not_its_output() {
    let t = repo(&[
        (
            "package.json",
            r#"{"name":"app","type":"module","scripts":{"build":"node build.js"}}"#,
        ),
        (
            "build.js",
            "import { mkdirSync, writeFileSync } from 'node:fs';\n\
             mkdirSync('dist', { recursive: true });\nwriteFileSync('dist/app.js', '');\n",
        ),
    ]);
    let managers = managers();
    let build = || {
        let params = BuildRunParams {
            targets: None,
            filter: None,
            max_bytes: None,
        };
        let mut report = driver(t.path(), managers.path()).build(&params).unwrap();
        report.items.remove(0).outcome
    };
    assert_eq!(build(), ItemOutcome::Pass);
    // A run's timeline, as each run leaves one.
    fs::create_dir_all(t.path().join("target/spul/timelines")).unwrap();
    fs::write(t.path().join("target/spul/timelines/r-1.jsonl"), "").unwrap();
    assert_eq!(build(), ItemOutcome::Skipped);
}

/// `app`, which needs a package.
const NEEDS: &str = r#"{"name":"app","type":"module","scripts":{"build":"node -e \"\""},"devDependencies":{"vite":"^8"}}"#;

fn build(root: &Path, managers: &Path) -> RunItem {
    let params = BuildRunParams {
        targets: None,
        filter: None,
        max_bytes: None,
    };
    let mut report = driver(root, managers).build(&params).unwrap();
    report.items.remove(0)
}

#[test]
fn a_project_with_nothing_installed_gets_what_its_lockfile_says() {
    for (files, install) in [
        (vec![("package-lock.json", "{}")], "npm ci"),
        (
            vec![("pnpm-lock.yaml", "")],
            "pnpm install --frozen-lockfile",
        ),
        (
            vec![("yarn.lock", "# yarn lockfile v1\n")],
            "yarn install --frozen-lockfile",
        ),
        (
            vec![("yarn.lock", "__metadata:\n  version: 8\n")],
            "yarn install --immutable",
        ),
    ] {
        let mut all = vec![("package.json", NEEDS)];
        all.extend(&files);
        let t = repo(&all);
        let managers = managers();
        for _ in 0..2 {
            let built = build(t.path(), managers.path());
            assert_eq!(built.outcome, ItemOutcome::Pass, "{built:?}");
        }
        let asked = asked(managers.path());
        assert!(asked[0].ends_with(&format!(": {install}")), "{asked:?}");
        // Once: after that, what is installed is the person's to change.
        assert_eq!(asked.len(), 3, "{asked:?}");
    }
}

#[test]
fn a_workspace_is_installed_once_at_its_root() {
    let t = repo(&[
        ("package.json", r#"{"private":true,"workspaces":["a","b"]}"#),
        ("package-lock.json", "{}"),
        ("a/package.json", &NEEDS.replace("app", "a")),
        ("b/package.json", &NEEDS.replace("app", "b")),
    ]);
    let managers = managers();
    build(t.path(), managers.path());
    let asked = asked(managers.path());
    let installs = asked.iter().filter(|a| a.ends_with(": npm ci"));
    assert_eq!(installs.count(), 1, "{asked:?}");
    assert!(t.path().join("node_modules").is_dir());
}

#[test]
fn nothing_is_installed_without_a_lockfile_or_a_need() {
    let lock = ("package-lock.json", "{}");
    for files in [
        vec![("package.json", NEEDS)],
        vec![("package.json", APP), lock],
        // Yarn's Plug'n'Play has no node_modules.
        vec![("package.json", NEEDS), ("yarn.lock", ""), (".pnp.cjs", "")],
    ] {
        let t = repo(&files);
        let managers = managers();
        build(t.path(), managers.path());
        let asked = asked(managers.path());
        assert!(asked.iter().all(|a| a.contains(" run ")), "{asked:?}");
    }
}

#[test]
fn an_install_that_fails_is_a_tool_error_not_the_code_s() {
    let t = repo(&[
        ("package.json", NEEDS),
        ("package-lock.json", "{}"),
        ("broken", ""),
    ]);
    let managers = managers();
    let built = build(t.path(), managers.path());
    assert_eq!(built.outcome, ItemOutcome::ToolError);
    let why = built.reason.unwrap();
    assert!(why.contains("npm ci"), "{why}");
    assert!(why.contains("the lockfile is out of date"), "{why}");
}

/// Why a build whose tools say `out` and `err` failed.
fn reason(out: &str, err: &str) -> String {
    let t = repo(&[
        (
            "package.json",
            r#"{"name":"app","scripts":{"build":"node build.js"}}"#,
        ),
        (
            "build.js",
            &format!(
                "process.stdout.write({out:?}); process.stderr.write({err:?}); process.exit(1);"
            ),
        ),
    ]);
    let managers = managers();
    build(t.path(), managers.path()).reason.unwrap()
}

#[test]
fn a_failed_build_says_what_its_tools_said_was_wrong() {
    let coloured = "\u{1b}[96msrc/main.ts\u{1b}[0m:11 - \u{1b}[91merror\u{1b}[0m TS2322: no.\n";
    for (out, err, why) in [
        // Where tsc writes its errors, under what pnpm echoes.
        (
            "\n> app@0.0.0 build /repo\n> tsc -b\n\nsrc/a.ts(1,2): error TS2322: no.\n ELIFECYCLE  Command failed with exit code 2.\n",
            "",
            "src/a.ts(1,2): error TS2322: no.",
        ),
        (coloured, "", "src/main.ts:11 - error TS2322: no."),
        // Vite's, after a line that only says it failed.
        (
            "vite v8 building\n",
            "✗ Build failed in 124ms\nerror during build:\n[UNRESOLVED_IMPORT] Could not resolve './nope' in src/App.vue\n    at x (y.js:1:2)\n",
            "error during build: [UNRESOLVED_IMPORT] Could not resolve './nope' in src/App.vue",
        ),
        // Next.js's.
        (
            "",
            "\n> Build error occurred\nError: Turbopack build failed with 1 error:\n./app/page.tsx:70:1\nError: Module not found: Can't resolve './nope'\n",
            "Error: Turbopack build failed with 1 error: ./app/page.tsx:70:1 Error: Module not found: Can't resolve './nope'",
        ),
        // npm's own.
        (
            "",
            "npm warn old\nnpm error code EUSAGE\nnpm error\nnpm error `npm ci` can only install with a package.json and lock file in sync.\n",
            "npm error `npm ci` can only install with a package.json and lock file in sync.",
        ),
        ("", "something odd\n", "something odd"),
    ] {
        assert_eq!(reason(out, err), format!("exited with code 1: {why}"));
    }
    assert_eq!(reason("> build\n", ""), "exited with code 1");
}

#[test]
fn an_install_that_was_cut_off_starts_again() {
    let t = repo(&[
        ("package.json", NEEDS),
        ("package-lock.json", "{}"),
        // As Spul leaves them when it is killed during one.
        ("target/spul/installs/root", ""),
        ("node_modules/half/package.json", "{}"),
    ]);
    let managers = managers();
    for _ in 0..2 {
        assert_eq!(build(t.path(), managers.path()).outcome, ItemOutcome::Pass);
    }
    let asked = asked(managers.path());
    let installs = asked.iter().filter(|a| a.ends_with(": npm ci"));
    assert_eq!(installs.count(), 1, "{asked:?}");
    assert!(!t.path().join("node_modules/half").exists());
}

#[test]
fn what_a_person_installed_after_one_was_cut_off_stays() {
    let t = repo(&[
        ("package.json", NEEDS),
        ("package-lock.json", "{}"),
        ("target/spul/installs/root", ""),
        ("node_modules/.package-lock.json", "{}"),
    ]);
    let managers = managers();
    build(t.path(), managers.path());
    let asked = asked(managers.path());
    assert!(asked.iter().all(|a| a.contains(" run ")), "{asked:?}");
    assert!(t.path().join("node_modules/.package-lock.json").exists());
}

#[test]
fn two_that_need_the_same_packages_install_them_once() {
    // A command beside a daemon, which share nothing but the files.
    let t = repo(&[
        ("package.json", NEEDS),
        ("package-lock.json", "{}"),
        ("slow", ""),
    ]);
    let managers = managers();
    let built = || build(t.path(), managers.path());
    let (a, b) = std::thread::scope(|s| {
        let (a, b) = (s.spawn(built), s.spawn(built));
        (a.join().unwrap(), b.join().unwrap())
    });
    assert_eq!(a.outcome, ItemOutcome::Pass, "{a:?}");
    assert_eq!(b.outcome, ItemOutcome::Pass, "{b:?}");
    let asked = asked(managers.path());
    let installs = asked.iter().filter(|a| a.ends_with(": npm ci"));
    assert_eq!(installs.count(), 1, "{asked:?}");
}

#[test]
fn a_package_with_another_inside_it_runs_its_own_script_alone() {
    // With the real npm, to which a directory is every package in it.
    let t = repo(&[
        (
            "package.json",
            r#"{"private":true,"workspaces":["shop","shop/skills","bare"]}"#,
        ),
        (
            "shop/package.json",
            r#"{"name":"shop","version":"1.0.0","scripts":{"build":"node -e \"\""}}"#,
        ),
        (
            "shop/skills/package.json",
            r#"{"name":"skills","version":"1.0.0"}"#,
        ),
        (
            "bare/package.json",
            r#"{"scripts":{"build":"node -e \"\""}}"#,
        ),
    ]);
    let params = BuildRunParams {
        targets: Some(vec!["npm:shop".into(), "npm:bare".into()]),
        filter: None,
        max_bytes: None,
    };
    let driver = Driver::new(t.path()).with_adapter(Npm::new(t.path()));
    let items = driver.build(&params).unwrap().items;
    assert_eq!(items.len(), 2);
    for item in items {
        assert_eq!(item.outcome, ItemOutcome::Pass, "{item:?}");
    }
}
