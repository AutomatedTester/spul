//! What a JavaScript package takes from the rest of its repository: by a
//! relative path, by the project's own aliases, and in every kind of file
//! that imports.

use std::fs;
use std::path::Path;

use spul_build::{driver::Driver, npm::Npm, BuildAdapter};
use tempfile::TempDir;

/// A workspace of `app`, `ui` and `kit`, with `files` over it.
fn repo(files: &[(&str, &str)]) -> TempDir {
    let t = tempfile::tempdir().unwrap();
    let base = [
        ("package.json", r#"{"workspaces":["packages/*"]}"#),
        ("packages/app/package.json", r#"{"name":"app"}"#),
        ("packages/ui/package.json", r#"{"name":"ui"}"#),
        (
            "packages/ui/src/button.ts",
            "import { colour } from './colour';\n",
        ),
        ("packages/ui/src/colour.ts", "import 'kit';\n"),
        ("packages/ui/src/unused.ts", ""),
        ("packages/kit/package.json", r#"{"name":"kit"}"#),
    ];
    for (path, text) in base.iter().chain(files) {
        let path = t.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    t
}

/// What `app` depends on, and its inputs from outside it.
fn app(root: &Path) -> (Vec<String>, Vec<String>) {
    let targets = Npm::new(root).targets().unwrap();
    let app = targets.into_iter().find(|t| t.id == "npm:app").unwrap();
    let inputs = app.inputs.iter().map(|p| {
        let path = p.strip_prefix(root).unwrap();
        path.to_string_lossy().replace('\\', "/")
    });
    let outside = inputs.filter(|p| !p.starts_with("packages/app/") && p != "package.json");
    (app.deps, outside.collect())
}

fn deps(root: &Path) -> Vec<String> {
    app(root).0
}

const BUTTON: [&str; 2] = ["packages/ui/src/button.ts", "packages/ui/src/colour.ts"];

#[test]
fn components_of_every_framework_import_too() {
    for (file, text) in [
        (
            "App.vue",
            "<script setup lang=\"ts\">\nimport { Button } from 'ui'\n</script>\n\
             <template><p>it's from \"kit\" or so</p></template>\n",
        ),
        (
            "App.svelte",
            "<script>import { Button } from \"ui\";</script>\n<Button />\n",
        ),
        (
            "index.astro",
            "---\nimport { Button } from \"ui\";\n---\n<Button />\n",
        ),
        (
            "Style.vue",
            "<template><p/></template>\n<style>@import \"ui/theme.css\";</style>\n",
        ),
    ] {
        let path = format!("packages/app/src/{file}");
        let t = repo(&[(&path, text)]);
        assert!(deps(t.path()).contains(&"npm:ui".to_string()), "{file}");
    }
}

#[test]
fn code_taken_from_another_package_by_its_path_is_an_input() {
    let t = repo(&[(
        "packages/app/src/main.ts",
        "import { Button } from '../../ui/src/button.js';\nimport './local';\n",
    )]);
    // The files it reads and what they need, not the package as built.
    let (deps, outside) = app(t.path());
    assert_eq!(outside, BUTTON);
    assert_eq!(deps, ["npm:kit"]);
}

#[test]
fn what_another_package_builds_is_that_package() {
    // Whether or not it has been built yet.
    let t = repo(&[(
        "packages/app/src/main.ts",
        "import { Button } from '../../ui/dist/button.js';\n",
    )]);
    let expected = (vec!["npm:ui".to_string()], Vec::new());
    assert_eq!(app(t.path()), expected);
    let built = t.path().join("packages/ui/dist/button.js");
    fs::create_dir_all(built.parent().unwrap()).unwrap();
    fs::write(built, "").unwrap();
    assert_eq!(app(t.path()), expected);
}

#[test]
fn a_directory_with_a_manifest_of_its_own_is_read_by_its_path() {
    let t = repo(&[
        ("packages/app/src/main.ts", "import '../vendored/x.js';\n"),
        ("packages/app/vendored/package.json", r#"{"type":"module"}"#),
        ("packages/app/vendored/x.js", ""),
    ]);
    let targets = Npm::new(t.path()).targets().unwrap();
    let app = targets.iter().find(|t| t.id == "npm:app").unwrap();
    let read = |f: &str| app.inputs.iter().any(|i| i.ends_with(f));
    assert!(read("vendored/x.js"));
}

#[test]
fn an_alias_is_the_file_it_stands_for() {
    let main = (
        "packages/app/src/main.ts",
        "import { Button } from '#ui/button';\n",
    );
    for config in [
        vec![(
            "packages/app/tsconfig.json",
            "{\n  // Ours.\n  \"compilerOptions\": { /* \"paths\": */ \"paths\": { \"#ui/*\": [\"../ui/src/*\",], }, },\n}",
        )],
        vec![(
            "packages/app/jsconfig.json",
            r##"{"compilerOptions":{"baseUrl":"..","paths":{"#ui/*":["nowhere/*","ui/src/*"]}}}"##,
        )],
        // As create-vite's and create-vue's: the root one only refers.
        vec![
            (
                "packages/app/tsconfig.json",
                r#"{"files":[],"references":[{"path":"./tsconfig.node.json"},{"path":"./tsconfig.app.json"}]}"#,
            ),
            ("packages/app/tsconfig.node.json", r#"{"compilerOptions":{"strict":true}}"#),
            ("packages/app/tsconfig.app.json", r#"{"extends":["@vue/tsconfig","../../tsconfig.paths"]}"#),
            (
                "tsconfig.paths.json",
                r##"{"compilerOptions":{"paths":{"#ui/*":["./packages/ui/src/*"]}}}"##,
            ),
        ],
        vec![(
            "packages/app/package.json",
            r##"{"name":"app","imports":{"#ui/*":{"types":"./types/*.d.ts","default":"./../ui/src/*.ts"}}}"##,
        )],
    ] {
        let mut files = vec![main];
        files.extend(&config);
        let t = repo(&files);
        let (deps, outside) = app(t.path());
        for file in BUTTON {
            assert!(outside.iter().any(|o| o == file), "{config:?}: {outside:?}");
        }
        assert_eq!(deps, ["npm:kit"], "{config:?}");
    }
}

#[test]
fn the_most_exact_alias_wins_and_one_that_leads_nowhere_is_a_package() {
    let t = repo(&[
        (
            "packages/app/tsconfig.json",
            r#"{"compilerOptions":{"paths":{"*":["./types/*"],"@/*":["../ui/src/*"],"@/own/*":["./src/*"]}}}"#,
        ),
        ("packages/app/src/colour.ts", ""),
        (
            "packages/app/src/main.ts",
            "import '@/own/colour';\nimport 'kit';\n",
        ),
    ]);
    assert_eq!(app(t.path()), (vec!["npm:kit".to_string()], Vec::new()));
}

#[test]
fn a_snapshot_s_setup_reads_what_its_aliases_name() {
    let t = repo(&[
        (
            "spul.toml",
            "[world.snapshots.full]\nsetup = \"packages/app/setup/full.ts#full\"\n",
        ),
        (
            "packages/app/setup/full.ts",
            "import { add } from '@/cart';\n",
        ),
        (
            "packages/app/tsconfig.json",
            r#"{"compilerOptions":{"paths":{"@/*":["./src/*"]}}}"#,
        ),
        ("packages/app/src/cart.ts", "one"),
        ("packages/app/src/other.ts", "one"),
    ]);
    let hash = || {
        let graph = Driver::for_repo(t.path()).graph().unwrap();
        graph.node_of("world:snapshot:full").unwrap().hash.clone()
    };
    let changes = |file: &str, text: &str| {
        let before = hash();
        fs::write(t.path().join(file), text).unwrap();
        hash() != before
    };
    assert!(!changes("packages/app/src/other.ts", "two"));
    assert!(changes("packages/app/src/cart.ts", "two"));
    // Which file the alias names is up to this one.
    assert!(changes("packages/app/tsconfig.json", "{}"));
}

#[test]
fn sveltekit_s_lib_is_known_without_a_word() {
    let t = repo(&[
        ("packages/app/svelte.config.js", ""),
        (
            "packages/app/src/lib/ui.ts",
            "import '../../../ui/src/button';\n",
        ),
        ("packages/app/setup.ts", "import { x } from '$lib/ui';\n"),
        (
            "spul.toml",
            "[world.snapshots.full]\nsetup = \"packages/app/setup.ts#full\"\n",
        ),
    ]);
    let hash = || {
        let graph = Driver::for_repo(t.path()).graph().unwrap();
        graph.node_of("world:snapshot:full").unwrap().hash.clone()
    };
    let before = hash();
    fs::write(t.path().join("packages/app/src/lib/ui.ts"), "").unwrap();
    assert_ne!(hash(), before);
}

#[test]
fn what_a_bundler_is_told_after_a_path_is_no_part_of_it() {
    let t = repo(&[
        ("packages/ui/src/icon.svg", "<svg/>"),
        (
            "packages/app/main.ts",
            "import icon from '../ui/src/icon.svg?raw';\nimport '../ui/src/button.ts?worker&inline';\n",
        ),
    ]);
    let icon = "packages/ui/src/icon.svg";
    assert_eq!(app(t.path()).1, [BUTTON[0], BUTTON[1], icon]);
}

#[test]
fn a_file_outside_the_repository_is_no_input() {
    let t = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("above.ts", ""),
        (
            "repo/package.json",
            r#"{"name":"app","packageManager":"npm@11.0.0"}"#,
        ),
        ("repo/shared/tsconfig.json", "{}"),
        (
            "repo/tsconfig.json",
            r#"{"compilerOptions":{"paths":{"up":["../above"]}}}"#,
        ),
        (
            "repo/main.ts",
            "import '../above';\nimport 'up';\nimport './own';\n",
        ),
        ("repo/own.ts", ""),
    ] {
        let path = t.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let targets = Npm::new(t.path().join("repo")).targets().unwrap();
    assert_eq!(targets.len(), 1);
    let repo = t.path().join("repo");
    for input in &targets[0].inputs {
        assert!(input.starts_with(&repo), "{input:?}");
    }
}
