//! Components a test mounts alone (`spec/components.md`): each entry of
//! `spul.toml`'s `[components]` table is a node of the build graph, and
//! building it writes the component's harness page.

use std::fs;
use std::path::Path;

use spul_build::components::{page_dir, page_url, Components, Page, PREFIX};
use spul_build::driver::Driver;
use spul_build::BuildAdapter;
use spul_protocol::protocol::{BuildRunParams, ItemOutcome};

fn write(root: &Path, p: &str, c: &str) {
    let p = root.join(p);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, c).unwrap();
}

const TOML: &str = r#"
[components.badge]
module = "web/src/badge.ts"
export = "Badge"
harness = "web/test/harness.ts"
css = ["web/src/style.css"]
tests = ["web/test/badge.component.mjs"]
"#;

/// A repo with one component: a badge that imports a helper, a harness
/// that imports the same helper, a stylesheet, and a file nothing imports.
fn repo() -> tempfile::TempDir {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(r, "spul.toml", TOML);
    write(
        r,
        "web/src/badge.ts",
        "import { h, type VNode } from \"./vnode.ts\";\n\
         export interface Props { outcome: string }\n\
         export function Badge(props: Props): VNode {\n  return h(\"span\", props.outcome);\n}\n",
    );
    write(
        r,
        "web/src/vnode.ts",
        "export type VNode = { tag: string; text: string };\n\
         export const h = (tag: string, text: string): VNode => ({ tag, text });\n",
    );
    write(
        r,
        "web/test/harness.ts",
        "import type { VNode } from \"../src/vnode.ts\";\n\
         export function mount(root: HTMLElement, component: unknown, props: Record<string, unknown>): void {\n\
         \x20 const node = (component as (p: unknown) => VNode)(props);\n\
         \x20 root.textContent = node.text;\n}\n",
    );
    write(r, "web/src/style.css", ".badge { color: red }\n");
    write(r, "web/src/other.ts", "export const unrelated = 1;\n");
    write(
        r,
        "web/test/badge.component.mjs",
        "import test from \"node:test\";\n\
         import { strictEqual } from \"node:assert\";\n\
         import { sides } from \"./sides.mjs\";\n\
         test(\"shows the outcome\", () => strictEqual(sides, 2));\n\
         test(\"sees its node's hash\", () => strictEqual(process.env.SPUL_DEP_HASH?.startsWith(\"sha256:\"), true));\n\
         test(\"sees what it is a test of\", () => strictEqual(process.env.SPUL_PACKAGE, \"component:badge\"));\n",
    );
    write(r, "web/test/sides.mjs", "export const sides = 2;\n");
    t
}

fn driver(root: &Path) -> Driver {
    Driver::new(root).with_adapter(Components::new(root))
}

fn hash(root: &Path) -> String {
    driver(root)
        .graph()
        .unwrap()
        .node_of("component:badge")
        .unwrap()
        .hash
        .clone()
}

#[test]
fn each_component_is_a_node_over_its_module_harness_css_and_tests() {
    let t = repo();
    let r = t.path();
    let targets = Components::new(r).targets().unwrap();
    assert_eq!(targets.len(), 1);
    let target = &targets[0];
    assert_eq!(target.id, format!("{PREFIX}badge"));
    assert_eq!(target.kind, spul_build::TargetKind::Test);
    let mut inputs: Vec<String> = target
        .inputs
        .iter()
        .map(|p| {
            p.strip_prefix(r)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/")
        })
        .collect();
    inputs.sort();
    assert_eq!(
        inputs,
        [
            "web/src/badge.ts",
            "web/src/style.css",
            "web/src/vnode.ts",
            "web/test/badge.component.mjs",
            "web/test/harness.ts",
            "web/test/sides.mjs"
        ]
    );
}

#[test]
fn the_hash_moves_with_what_the_component_imports_and_nothing_else() {
    let t = repo();
    let r = t.path();
    let before = hash(r);
    write(r, "web/src/other.ts", "export const unrelated = 2;\n");
    assert_eq!(hash(r), before, "a file the component does not use");
    write(
        r,
        "web/src/vnode.ts",
        "export type VNode = { tag: string; text: string };\n\
         export const h = (tag: string, text: string): VNode => ({ tag, text: text.trim() });\n",
    );
    let moved = hash(r);
    assert_ne!(moved, before, "a module the component imports");
    write(r, "web/src/style.css", ".badge { color: blue }\n");
    let styled = hash(r);
    assert_ne!(styled, moved, "its stylesheet");
    write(r, "web/test/sides.mjs", "export const sides = 3;\n");
    assert_ne!(hash(r), styled, "what its tests import");
}

#[test]
fn a_components_tapes_are_its_inputs() {
    let t = repo();
    let r = t.path();
    write(r, "package.json", r#"{"workspaces":["web"]}"#);
    write(r, "web/package.json", r#"{"name":"@x/web"}"#);
    let before = hash(r);
    // Another test's tapes are not.
    write(r, "web/tapes/shows-it.json", "{}");
    write(r, "web/tapes/component-other--shows-it.json", "{}");
    assert_eq!(hash(r), before);
    write(r, "web/tapes/component-badge--shows-it.json", "{}");
    let recorded = hash(r);
    assert_ne!(recorded, before);
    write(r, "web/tapes/component-badge--shows-it.json", "{ }");
    assert_ne!(hash(r), recorded);
    // Any test of the package can be the one to build a snapshot.
    let before = hash(r);
    write(r, "web/tapes/snapshot-signed-in.json", "{}");
    assert_ne!(hash(r), before);
    // An override can keep some tests' tapes elsewhere.
    let world = "[[world.overrides]]\ntests = \"component:badge::*\"\ntapes = { dir = \"kept\" }\n";
    write(r, "spul.toml", &format!("{TOML}{world}"));
    let before = hash(r);
    write(r, "web/kept/component-badge--shows-it.json", "{}");
    assert_ne!(hash(r), before);
}

#[test]
fn a_changed_entry_in_the_table_changes_the_hash() {
    let t = repo();
    let r = t.path();
    let before = hash(r);
    write(r, "spul.toml", &TOML.replace("\"Badge\"", "\"default\""));
    assert_ne!(hash(r), before);
}

#[test]
fn building_writes_a_harness_page_that_mounts_the_component() {
    let t = repo();
    let r = t.path();
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].outcome, ItemOutcome::Pass, "{:?}", items[0].reason);

    let dir = page_dir(r, "badge");
    let page = Page::read(&dir).unwrap();
    assert_eq!(page_url("badge"), "/__spul/components/badge");
    assert_eq!(
        page.lookup("/__spul/components/badge/"),
        page.lookup("/__spul/components/badge"),
        "the page answers with or without its trailing slash"
    );
    assert!(page.lookup("/__spul/components/badge/nothing.js").is_none());
    let served = |url: &str| {
        let file = page
            .files
            .get(url)
            .unwrap_or_else(|| panic!("{url} is not served: {:?}", page.files.keys()));
        (
            file.content_type.as_str(),
            fs::read_to_string(dir.join(&file.file)).unwrap(),
        )
    };

    let (kind, html) = served("/__spul/components/badge");
    assert_eq!(kind, "text/html; charset=utf-8");
    assert!(
        html.contains(
            r#"<link rel="stylesheet" href="/__spul/components/badge/web/src/style.css">"#
        ),
        "{html}"
    );
    assert!(html.contains(r#"<div id="spul-root"></div>"#), "{html}");
    assert!(
        html.contains(
            r#"<script type="module" src="/__spul/components/badge/__spul/mount.js"></script>"#
        ),
        "{html}"
    );

    let (kind, entry) = served("/__spul/components/badge/__spul/mount.js");
    assert_eq!(kind, "text/javascript; charset=utf-8");
    assert!(
        entry.contains(r#"import("/__spul/components/badge/web/test/harness.ts")"#),
        "{entry}"
    );
    assert!(
        entry.contains(r#"import("/__spul/components/badge/web/src/badge.ts")"#),
        "{entry}"
    );
    assert!(entry.contains(r#"exports["Badge"]"#), "{entry}");

    // TypeScript is served as JavaScript, its types stripped, at the path
    // its importers name.
    let (kind, badge) = served("/__spul/components/badge/web/src/badge.ts");
    assert_eq!(kind, "text/javascript; charset=utf-8");
    assert!(!badge.contains("interface"), "{badge}");
    assert!(!badge.contains(": Props"), "{badge}");
    assert!(badge.contains("export function Badge(props"), "{badge}");
    assert!(page
        .files
        .contains_key("/__spul/components/badge/web/src/vnode.ts"));
    assert!(page
        .files
        .contains_key("/__spul/components/badge/web/test/harness.ts"));
    let (kind, css) = served("/__spul/components/badge/web/src/style.css");
    assert_eq!(kind, "text/css; charset=utf-8");
    assert_eq!(css, ".badge { color: red }\n");
    assert!(!page
        .files
        .contains_key("/__spul/components/badge/web/src/other.ts"));
}

#[test]
fn a_rebuild_drops_files_the_component_no_longer_uses() {
    let t = repo();
    let r = t.path();
    let adapter = Components::new(r);
    adapter.build(&["component:badge".to_string()]).unwrap();
    write(
        r,
        "web/test/harness.ts",
        "export function mount(root: HTMLElement): void { root.textContent = \"x\"; }\n",
    );
    write(
        r,
        "web/src/badge.ts",
        "export function Badge(): string { return \"x\"; }\n",
    );
    adapter.build(&["component:badge".to_string()]).unwrap();
    let page = Page::read(&page_dir(r, "badge")).unwrap();
    assert!(!page
        .files
        .contains_key("/__spul/components/badge/web/src/vnode.ts"));
    assert!(!page_dir(r, "badge").join("web/src/vnode.ts").exists());
}

#[test]
fn a_default_export_is_mounted_when_none_is_named() {
    let t = repo();
    let r = t.path();
    write(r, "spul.toml", &TOML.replace("export = \"Badge\"\n", ""));
    Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    let entry = fs::read_to_string(page_dir(r, "badge").join("__spul/mount.js")).unwrap();
    assert!(entry.contains(r#"exports["default"]"#), "{entry}");
}

#[test]
fn an_import_the_browser_cannot_load_fails_the_build() {
    let t = repo();
    let r = t.path();
    // A package: the harness page serves only the repository's own files.
    write(
        r,
        "web/src/badge.ts",
        "import { thing } from \"some-package\";\nexport const Badge = thing;\n",
    );
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    assert_eq!(items[0].outcome, ItemOutcome::Fail);
    let why = items[0].reason.as_deref().unwrap();
    assert!(why.contains("some-package"), "{why}");

    // A specifier that only resolves the way a bundler would.
    write(
        r,
        "web/src/badge.ts",
        "import { h } from \"./vnode\";\nexport const Badge = h;\n",
    );
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    assert_eq!(items[0].outcome, ItemOutcome::Fail);
    let why = items[0].reason.as_deref().unwrap();
    assert!(why.contains("./vnode"), "{why}");
}

#[test]
fn text_that_only_looks_like_an_import_is_not_one() {
    let t = repo();
    let r = t.path();
    write(
        r,
        "web/src/badge.ts",
        "import type { VNode } from \"./vnode.ts\";\n\
         const moved = (b: Record<string, number>) => `moved from \"${b[\"from\"]}\" to \"x\"`;\n\
         // import nothing from \"some-package\"\n\
         export function Badge(): VNode {\n  return { tag: moved({ from: 1 }), text: \"\" };\n}\n",
    );
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    assert_eq!(items[0].outcome, ItemOutcome::Pass, "{:?}", items[0].reason);
}

#[test]
fn a_module_that_does_not_parse_fails_the_build_naming_it() {
    let t = repo();
    let r = t.path();
    write(r, "web/src/vnode.ts", "export const h = (;\n");
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    assert_eq!(items[0].outcome, ItemOutcome::Fail);
    let why = items[0].reason.as_deref().unwrap();
    assert!(why.contains("web/src/vnode.ts"), "{why}");
}

#[test]
fn a_css_import_fails_the_build_naming_it() {
    let t = repo();
    let r = t.path();
    write(
        r,
        "web/src/badge.ts",
        "import \"./style.css\";\nexport const Badge = 1;\n",
    );
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    assert_eq!(items[0].outcome, ItemOutcome::Fail);
    let why = items[0].reason.as_deref().unwrap();
    assert!(why.contains("./style.css"), "{why}");
}

#[test]
fn a_missing_module_is_named() {
    let t = repo();
    let r = t.path();
    write(r, "spul.toml", &TOML.replace("badge.ts", "gone.ts"));
    let e = Components::new(r).targets().unwrap_err();
    assert!(e.to_string().contains("web/src/gone.ts"), "{e}");
}

#[test]
fn a_repo_with_components_gets_the_adapter() {
    let t = repo();
    let r = t.path();
    assert!(Driver::for_repo(r).adapters().contains(&"components"));
    let report = Driver::for_repo(r)
        .build(&BuildRunParams {
            targets: Some(vec!["component:badge".into()]),
            ..BuildRunParams::default()
        })
        .unwrap();
    assert_eq!(report.items.len(), 1);
    assert_eq!(report.items[0].outcome, ItemOutcome::Pass);
}

#[test]
fn the_first_component_declared_is_seen_by_a_driver_already_there() {
    let t = repo();
    let r = t.path();
    fs::remove_file(r.join("spul.toml")).unwrap();
    // As a daemon has one: made when it starts, before anyone writes the table.
    let driver = Driver::for_repo(r);
    assert!(driver.graph().unwrap().node_of("component:badge").is_none());
    let table = format!("{TOML}\n[build.targets.\"component:badge\"]\nworld = true\n");
    write(r, "spul.toml", &table);
    assert!(driver.graph().unwrap().node_of("component:badge").is_some());
}

#[test]
fn testing_a_component_builds_its_page_and_runs_its_tests() {
    let t = repo();
    let r = t.path();
    let report = driver(r)
        .test(&spul_protocol::protocol::TestRunParams {
            selection: spul_protocol::protocol::Selection::Affected,
            filter: None,
            ..Default::default()
        })
        .unwrap();
    let mut names: Vec<(&str, ItemOutcome)> = report
        .items
        .iter()
        .map(|i| (i.name.as_str(), i.outcome))
        .collect();
    names.sort_by_key(|(name, _)| *name);
    assert_eq!(
        names,
        [
            ("component:badge::sees its node's hash", ItemOutcome::Pass),
            (
                "component:badge::sees what it is a test of",
                ItemOutcome::Pass
            ),
            ("component:badge::shows the outcome", ItemOutcome::Pass),
        ],
        "{:?}",
        report.items
    );
    assert!(page_dir(r, "badge").join("page.json").is_file());

    // Unchanged: skipped. A changed test import: run again, and fail.
    let again = driver(r)
        .test(&spul_protocol::protocol::TestRunParams {
            selection: spul_protocol::protocol::Selection::Affected,
            filter: None,
            ..Default::default()
        })
        .unwrap();
    assert!(again
        .items
        .iter()
        .all(|i| i.outcome == ItemOutcome::Skipped));
    write(r, "web/test/sides.mjs", "export const sides = 3;\n");
    let changed = driver(r)
        .test(&spul_protocol::protocol::TestRunParams {
            selection: spul_protocol::protocol::Selection::Affected,
            filter: None,
            ..Default::default()
        })
        .unwrap();
    let failed: Vec<&str> = changed
        .items
        .iter()
        .filter(|i| i.outcome == ItemOutcome::Fail)
        .map(|i| i.name.as_str())
        .collect();
    assert_eq!(failed, ["component:badge::shows the outcome"]);
}

/// Passes once as many components' tests run at the same time as `together`
/// says, and fails if they never do.
const MEETS: &str = r#"
import test from "node:test";
import { setTimeout as later } from "node:timers/promises";
import { strictEqual } from "node:assert";
import { readdirSync, rmSync, writeFileSync } from "node:fs";
const here = new URL("here/", import.meta.url);
const mine = new URL(process.env.SPUL_PACKAGE.replace(":", "-"), here);
test("meets the others", async () => {
  writeFileSync(mine, "");
  let most = 0;
  for (let i = 0; i < 400 && most < TOGETHER; i++) {
    most = Math.max(most, readdirSync(here).length);
    await later(25);
  }
  // Long enough for the others to see this one.
  await later(200);
  rmSync(mine);
  strictEqual(most, TOGETHER);
});
"#;

/// Three components whose tests see how many of them run at once.
fn meeting(together: usize) -> tempfile::TempDir {
    let t = repo();
    let toml: String = ["badge", "chip", "mark"]
        .iter()
        .map(|name| {
            TOML.replace("badge]", &format!("{name}]"))
                .replace("badge.component", &format!("{name}.component"))
        })
        .collect();
    write(t.path(), "spul.toml", &toml);
    write(t.path(), "web/test/here/.keep", "");
    fs::remove_file(t.path().join("web/test/here/.keep")).unwrap();
    for name in ["badge", "chip", "mark"] {
        let test = MEETS.replace("TOGETHER", &together.to_string());
        write(t.path(), &format!("web/test/{name}.component.mjs"), &test);
    }
    t
}

#[test]
fn the_tests_of_components_run_side_by_side() {
    for (by_default, asked, together) in [(3, None, 3), (1, None, 1), (1, Some(3), 3)] {
        let t = meeting(together);
        let components = Components::new(t.path()).with_workers(by_default);
        let driver = Driver::new(t.path()).with_adapter(components);
        let report = driver
            .test(&spul_protocol::protocol::TestRunParams {
                selection: spul_protocol::protocol::Selection::Affected,
                workers: asked.and_then(std::num::NonZeroU32::new),
                ..Default::default()
            })
            .unwrap();
        let ran: Vec<_> = report.items.iter().map(|i| (&*i.name, i.outcome)).collect();
        let passes = ["badge", "chip", "mark"].map(|name| {
            (
                format!("component:{name}::meets the others"),
                ItemOutcome::Pass,
            )
        });
        let passes: Vec<_> = passes.iter().map(|(name, o)| (&**name, *o)).collect();
        assert_eq!(ran, passes, "{asked:?} workers: {:?}", report.items);
    }
}

#[test]
fn a_page_that_does_not_build_fails_its_tests_without_running_them() {
    let t = repo();
    let r = t.path();
    write(
        r,
        "web/src/badge.ts",
        "import { thing } from \"some-package\";\nexport const Badge = thing;\n",
    );
    let items = Components::new(r)
        .test(&["component:badge".to_string()])
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].name, "component:badge");
    assert_eq!(items[0].outcome, ItemOutcome::Fail);
    assert!(items[0].reason.as_deref().unwrap().contains("some-package"));
}

#[test]
fn a_path_a_url_would_misread_is_served_percent_encoded() {
    let t = repo();
    let r = t.path();
    write(
        r,
        "web/src/badge.ts",
        "import { h } from \"./my vnode#1.ts\";\nexport const Badge = h;\n",
    );
    write(r, "web/src/my vnode#1.ts", "export const h = 1;\n");
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    assert_eq!(items[0].outcome, ItemOutcome::Pass, "{:?}", items[0].reason);
    let page = Page::read(&page_dir(r, "badge")).unwrap();
    let served = page
        .lookup("/__spul/components/badge/web/src/my%20vnode%231.ts")
        .unwrap_or_else(|| panic!("{:?}", page.files.keys()));
    assert_eq!(served.file, Path::new("web/src/my vnode#1.ts"));
}

#[cfg(unix)]
#[test]
fn a_module_linked_from_outside_the_repository_fails_the_build() {
    let t = repo();
    let r = t.path();
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "secret.ts", "export const h = 1;\n");
    make_link(
        outside.path().join("secret.ts"),
        r.join("web/src/linked.ts"),
    )
    .unwrap();
    write(
        r,
        "web/src/badge.ts",
        "import { h } from \"./linked.ts\";\nexport const Badge = h;\n",
    );
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    assert_eq!(items[0].outcome, ItemOutcome::Fail);
    let why = items[0].reason.as_deref().unwrap();
    assert!(why.contains("outside the repository"), "{why}");
}

#[test]
fn a_components_table_that_does_not_parse_is_said_not_skipped() {
    let t = repo();
    let r = t.path();
    write(
        r,
        "spul.toml",
        "[components.Bad-Name]\nmodule = \"x\"\nharness = \"y\"\n",
    );
    let driver = Driver::for_repo(r);
    assert!(driver.adapters().contains(&"components"));
    let e = driver.graph().unwrap_err();
    assert!(e.to_string().contains("Bad-Name"), "{e}");
}

#[test]
fn a_rebuild_replaces_the_page_whole() {
    let t = repo();
    let r = t.path();
    let adapter = Components::new(r);
    adapter.build(&["component:badge".to_string()]).unwrap();
    // A file only the old page had, as a request in flight would see it.
    let stale = page_dir(r, "badge").join("stale.txt");
    fs::write(&stale, "old").unwrap();
    adapter.build(&["component:badge".to_string()]).unwrap();
    assert!(!stale.exists());
    // Nothing is left beside the page from writing it.
    let siblings: Vec<_> = fs::read_dir(page_dir(r, "badge").parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(siblings, ["badge"]);
}

/// Makes the repository at `r` resolve esbuild, as one that has it as a
/// devDependency does, from Spul's own `node_modules`.
fn with_esbuild(r: &Path) {
    let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../node_modules");
    assert!(
        ours.join("esbuild").is_dir(),
        "esbuild is not installed: run npm ci at the repository root"
    );
    fs::create_dir_all(r.join("node_modules")).unwrap();
    for dir in ["esbuild", "@esbuild"] {
        make_link(
            ours.join(dir).canonicalize().unwrap(),
            r.join("node_modules").join(dir),
        )
        .unwrap();
    }
}

/// The badge as JSX, with a stylesheet it imports, a picture, and a package
/// from `node_modules`.
fn bundled_repo() -> tempfile::TempDir {
    let t = repo();
    let r = t.path();
    with_esbuild(r);
    write(
        r,
        "spul.toml",
        &TOML.replace("web/src/badge.ts", "web/src/badge.tsx"),
    );
    write(
        r,
        "tsconfig.json",
        r#"{"compilerOptions": {"jsx": "react", "jsxFactory": "jsx"}}"#,
    );
    write(
        r,
        "node_modules/shout/package.json",
        r#"{"name": "shout", "version": "1.0.0", "main": "index.js"}"#,
    );
    write(
        r,
        "node_modules/shout/index.js",
        "exports.shout = (s) => s.toUpperCase() + \"!\";\n",
    );
    write(
        r,
        "package-lock.json",
        r#"{"lockfileVersion": 3, "packages": {}}"#,
    );
    write(
        r,
        "web/src/badge.css",
        ".badge { color: green; background: url(./dot.png) }\n",
    );
    write(r, "web/src/dot.png", "not really a png");
    write(
        r,
        "web/src/badge.tsx",
        "import { shout } from \"shout\";\n\
         import \"./badge.css\";\n\
         import dot from \"./dot.png\";\n\
         const jsx = (tag: string, _props: unknown, text: string) => ({ tag, text, dot });\n\
         export function Badge(props: { outcome: string }) {\n  return <span>{shout(props.outcome)}</span>;\n}\n",
    );
    t
}

#[test]
fn with_esbuild_a_page_bundles_packages_jsx_stylesheets_and_files() {
    let t = bundled_repo();
    let r = t.path();
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    assert_eq!(items[0].outcome, ItemOutcome::Pass, "{:?}", items[0].reason);

    let dir = page_dir(r, "badge");
    let page = Page::read(&dir).unwrap();
    let served = |url: &str| {
        let file = page
            .files
            .get(url)
            .unwrap_or_else(|| panic!("{url} is not served: {:?}", page.files.keys()));
        (
            file.content_type.clone(),
            fs::read_to_string(dir.join(&file.file)).unwrap(),
        )
    };
    let bundle = "/__spul/components/badge/__spul/bundle";
    let (_, entry) = served("/__spul/components/badge/__spul/mount.js");
    assert!(
        entry.contains(&format!("import(\"{bundle}/component.js\")")),
        "{entry}"
    );
    assert!(
        entry.contains(&format!("import(\"{bundle}/harness.js\")")),
        "{entry}"
    );

    // The package and the JSX are in the component's bundle.
    let (kind, component) = served(&format!("{bundle}/component.js"));
    assert_eq!(kind, "text/javascript; charset=utf-8");
    assert!(component.contains("toUpperCase"), "{component}");
    assert!(!component.contains("<span>"), "{component}");
    // The stylesheet it imports is linked from the page, and the picture
    // it names is served at the path the bundle asks for.
    let (_, html) = served("/__spul/components/badge");
    let (kind, css) = served(&format!("{bundle}/component.css"));
    assert_eq!(kind, "text/css; charset=utf-8");
    assert!(css.contains("color: green"), "{css}");
    assert!(
        html.contains(&format!(
            r#"<link rel="stylesheet" href="{bundle}/component.css">"#
        )),
        "{html}"
    );
    let picture = page
        .files
        .iter()
        .find(|(url, _)| url.ends_with(".png"))
        .unwrap_or_else(|| panic!("no picture: {:?}", page.files.keys()));
    assert_eq!(picture.1.content_type, "image/png");
    assert!(component.contains(picture.0.as_str()), "{component}");
    assert!(css.contains(picture.0.as_str()), "{css}");
}

#[test]
fn with_esbuild_the_hash_moves_with_the_lockfile_and_tsconfig() {
    let t = bundled_repo();
    let r = t.path();
    let before = hash(r);
    write(
        r,
        "package-lock.json",
        r#"{"lockfileVersion": 3, "packages": {"x": {}}}"#,
    );
    let locked = hash(r);
    assert_ne!(before, locked);
    write(
        r,
        "tsconfig.json",
        r#"{"compilerOptions": {"jsx": "react", "jsxFactory": "h"}}"#,
    );
    assert_ne!(locked, hash(r));
}

#[test]
fn with_esbuild_a_module_that_does_not_compile_is_named_with_its_line() {
    let t = bundled_repo();
    let r = t.path();
    write(r, "web/src/badge.tsx", "export const Badge = (;\n");
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    assert_eq!(items[0].outcome, ItemOutcome::Fail);
    let why = items[0].reason.as_deref().unwrap();
    assert!(why.contains("web/src/badge.tsx:1"), "{why}");
}

#[test]
fn without_a_bundler_a_package_import_says_esbuild_would_bundle_it() {
    let t = repo();
    let r = t.path();
    write(
        r,
        "web/src/badge.ts",
        "import { thing } from \"some-package\";\nexport const Badge = thing;\n",
    );
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    let why = items[0].reason.as_deref().unwrap();
    assert!(why.contains("esbuild"), "{why}");
}

/// The page's files, read: what is served at `url`, and as what.
fn served(r: &Path, url: &str) -> (String, String) {
    let dir = page_dir(r, "badge");
    let page = Page::read(&dir).unwrap();
    let file = page
        .files
        .get(url)
        .unwrap_or_else(|| panic!("{url} is not served: {:?}", page.files.keys()));
    (
        file.content_type.clone(),
        fs::read_to_string(dir.join(&file.file)).unwrap(),
    )
}

fn built(r: &Path) -> (ItemOutcome, Option<String>) {
    let items = Components::new(r)
        .build(&["component:badge".to_string()])
        .unwrap();
    (items[0].outcome, items[0].reason.clone())
}

#[test]
fn with_esbuild_the_harness_stylesheet_comes_before_the_components() {
    let t = bundled_repo();
    let r = t.path();
    write(r, "web/test/reset.css", ".badge { color: black }\n");
    write(
        r,
        "web/test/harness.ts",
        "import \"./reset.css\";\nexport function mount(): void {}\n",
    );
    let (outcome, why) = built(r);
    assert_eq!(outcome, ItemOutcome::Pass, "{why:?}");
    let (_, html) = served(r, "/__spul/components/badge");
    let bundle = "/__spul/components/badge/__spul/bundle";
    let harness = html
        .find(&format!("{bundle}/harness.css"))
        .unwrap_or_else(|| panic!("{html}"));
    let component = html
        .find(&format!("{bundle}/component.css"))
        .unwrap_or_else(|| panic!("{html}"));
    assert!(harness < component, "{html}");
}

#[test]
fn with_esbuild_a_root_reached_through_a_symlink_serves_the_bundle() {
    let t = bundled_repo();
    let links = tempfile::tempdir().unwrap();
    let link = links.path().join("a/b/repo");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    make_link(t.path(), &link).unwrap();
    let (outcome, why) = built(&link);
    assert_eq!(outcome, ItemOutcome::Pass, "{why:?}");
    let (kind, _) = served(&link, "/__spul/components/badge/__spul/bundle/component.js");
    assert_eq!(kind, "text/javascript; charset=utf-8");
    let (_, html) = served(&link, "/__spul/components/badge");
    assert!(html.contains("__spul/bundle/component.css"), "{html}");
}

#[test]
fn with_esbuild_the_hash_moves_with_what_esbuild_reads_beyond_the_modules() {
    let t = bundled_repo();
    let r = t.path();
    write(
        r,
        "tsconfig.base.json",
        r#"{"compilerOptions": {"target": "es2022"}}"#,
    );
    write(
        r,
        "tsconfig.json",
        r#"{"extends": "./tsconfig.base.json", "compilerOptions": {"jsx": "react", "jsxFactory": "jsx"}}"#,
    );
    write(r, "package.json", r#"{"name": "app"}"#);
    write(r, "web/src/more.css", ".more { color: blue }\n");
    write(r, "web/src/face.woff2", "a font");
    write(
        r,
        "web/src/badge.css",
        "@import \"./more.css\";\n@font-face { font-family: f; src: url(\"face.woff2\") }\n.badge { color: green }\n",
    );
    let mut last = hash(r);
    for (file, text) in [
        (
            "tsconfig.base.json",
            r#"{"compilerOptions": {"target": "es2020"}}"#,
        ),
        ("package.json", r#"{"name": "app", "sideEffects": false}"#),
        ("web/src/more.css", ".more { color: red }\n"),
        ("web/src/face.woff2", "another font"),
    ] {
        write(r, file, text);
        let now = hash(r);
        assert_ne!(last, now, "{file}");
        last = now;
    }
}

#[test]
fn esbuild_above_the_repository_is_not_used() {
    let outer = tempfile::tempdir().unwrap();
    with_esbuild(outer.path());
    let inner = outer.path().join("app");
    let t = bundled_repo();
    fs::remove_dir_all(t.path().join("node_modules/esbuild")).ok();
    fs::remove_file(t.path().join("node_modules/esbuild")).ok();
    fs::remove_file(t.path().join("node_modules/@esbuild")).ok();
    copy_dir(t.path(), &inner);
    let (outcome, why) = built(&inner);
    assert_eq!(outcome, ItemOutcome::Fail);
    let why = why.unwrap();
    assert!(why.contains("without a bundler"), "{why}");
}

#[test]
fn an_esbuild_that_does_not_load_is_a_tool_error_not_the_components() {
    let t = bundled_repo();
    let r = t.path();
    let link = r.join("node_modules/esbuild");
    // On Windows a link to a directory is removed as one.
    fs::remove_file(&link)
        .or_else(|_| fs::remove_dir(&link))
        .unwrap();
    write(
        r,
        "node_modules/esbuild/package.json",
        r#"{"name": "esbuild", "version": "0.0.1", "main": "index.js"}"#,
    );
    write(
        r,
        "node_modules/esbuild/index.js",
        "throw new Error(\"broken install\");\n",
    );
    let result = Components::new(r).build(&["component:badge".to_string()]);
    match result {
        Err(e) => assert!(format!("{e:?}").contains("broken install"), "{e:?}"),
        Ok(items) => assert_ne!(items[0].outcome, ItemOutcome::Fail, "{:?}", items[0].reason),
    }
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_symlink() {
            make_link(fs::read_link(&path).unwrap(), to.join(entry.file_name())).unwrap();
        } else if kind.is_dir() {
            copy_dir(&path, &to.join(entry.file_name()));
        } else {
            fs::copy(&path, to.join(entry.file_name())).unwrap();
        }
    }
}

/// A link to a file or a directory, on any system.
fn make_link(target: impl AsRef<Path>, at: impl AsRef<Path>) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, at);
    #[cfg(windows)]
    {
        let (target, at) = (target.as_ref(), at.as_ref());
        if at.parent().unwrap().join(target).is_dir() {
            std::os::windows::fs::symlink_dir(target, at)
        } else {
            std::os::windows::fs::symlink_file(target, at)
        }
    }
}

/// The schema refuses it too, but nothing checks spul.toml against that
/// here: a wrapper no harness would use must not be dropped unseen.
#[test]
fn a_wrapper_beside_a_harness_of_the_projects_is_refused() {
    let t = repo();
    let toml = format!("{TOML}wrapper = \"web/test/providers.ts\"\n");
    write(t.path(), "spul.toml", &toml);
    let e = Components::new(t.path()).targets().unwrap_err().to_string();
    assert!(e.contains("cannot have a wrapper"), "{e}");
}

/// A repository with the product card of `framework`, from `tests/samples`, as `[components.card]` with `wrapper`.
fn card(framework: &str, module: &str, wrapper: Option<&str>) -> tempfile::TempDir {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let t = tempfile::tempdir().unwrap();
    let shop = t.path().join("shop");
    copy_dir(&here.join("tests/samples").join(framework), &shop);
    let export = module
        .ends_with(".tsx")
        .then_some("export = \"ProductCard\"\n");
    let wrapper = wrapper.map(|w| format!("wrapper = \"shop/src/test/{w}\"\n"));
    write(
        t.path(),
        "spul.toml",
        &format!(
            "[world]\nclock = {{ mode = \"real\" }}\n[components.card]\n\
             module = \"shop/src/{module}\"\nharness = \"{framework}\"\n\
             css = [\"shop/src/index.css\"]\n{}{}",
            export.unwrap_or_default(),
            wrapper.unwrap_or_default(),
        ),
    );
    write(
        t.path(),
        "shop/package.json",
        r#"{"name": "shop", "type": "module", "dependencies": {"react": "19", "react-dom": "19",
            "vue": "3", "svelte": "5"}, "devDependencies": {"vite": "8", "@vitejs/plugin-react": "6",
            "@vitejs/plugin-vue": "6", "@sveltejs/vite-plugin-svelte": "7"}}"#,
    );
    let ours = here.join("../../node_modules");
    let packages = [
        "vite",
        "react",
        "react-dom",
        "vue",
        "svelte",
        "@vitejs",
        "@sveltejs",
    ];
    fs::create_dir_all(shop.join("node_modules")).unwrap();
    for package in packages {
        let installed = ours.join(package).canonicalize();
        let installed = installed.expect("run npm ci at the repository root");
        make_link(installed, shop.join("node_modules").join(package)).unwrap();
    }
    t
}

const CARD: &str = "component:card";

fn build_card(r: &Path) -> (ItemOutcome, String) {
    let item = Components::new(r).build(&[CARD.to_string()]).unwrap();
    let why = item[0].reason.clone().unwrap_or_default();
    (item[0].outcome, why)
}

fn card_hash(r: &Path) -> String {
    let graph = driver(r).graph().unwrap();
    graph.node_of(CARD).unwrap().hash.clone()
}

#[test]
fn a_page_is_built_by_the_projects_own_vite() {
    for (framework, module, wrapper, base) in [
        ("react", "ProductCard.tsx", "Providers.tsx", "/shop"),
        ("vue", "ProductCard.vue", "plugins.ts", ""),
        ("svelte", "ProductCard.svelte", "Providers.svelte", ""),
    ] {
        let t = card(framework, module, Some(wrapper));
        let built = build_card(t.path());
        assert_eq!(built, (ItemOutcome::Pass, String::new()), "{framework}");
        let dir = page_dir(t.path(), "card");
        let page = Page::read(&dir).unwrap();
        let read = |url: &str| {
            let served = page
                .lookup(url)
                .unwrap_or_else(|| panic!("{url}: {page:?}"));
            fs::read_to_string(dir.join(&served.file)).unwrap()
        };
        // What the project keeps at its root, and the code it bundles, are
        // served under its own base.
        assert!(read(&format!("{base}/logo.svg")).contains("teal"));
        let under = format!("{base}/__spul/components/card/");
        let scripts = page.files.iter().filter(|(url, served)| {
            url.starts_with(&under) && served.content_type.starts_with("text/javascript")
        });
        let code: String = scripts.map(|(url, _)| read(url)).collect();
        assert!(code.contains("Sam's shop"), "its `define`: {framework}");
        assert!(!code.contains("process.env.NODE_ENV"), "{framework}");
        // The declared stylesheet loads with the page, before the
        // component's own.
        let html = read("/__spul/components/card");
        let link = html.split("href=\"").nth(1).unwrap();
        assert!(read(link.split('"').next().unwrap()).contains("--gone"));
    }
}

#[test]
fn with_vite_the_hash_moves_with_what_the_component_reaches() {
    let t = card("react", "ProductCard.tsx", Some("Providers.tsx"));
    let r = t.path();
    let mut last = card_hash(r);
    assert_eq!(build_card(r).0, ItemOutcome::Pass);
    assert_eq!(last, card_hash(r), "building changes nothing");
    write(r, "shop/src/Other.tsx", "export {};\n");
    assert_eq!(last, card_hash(r), "nothing imports it");
    for (file, text) in [
        ("shop/src/money.ts", "export const money = String;\n"),
        ("shop/src/ProductCard.module.css", ".price {}\n"),
        ("shop/src/test/Providers.tsx", "export default 1;\n"),
        ("shop/public/logo.svg", "<svg/>"),
        ("shop/.env.production", "VITE_API=/api\n"),
        ("shop/package-lock.json", "{}"),
        ("shop/vite.config.ts", "export default {};\n"),
    ] {
        write(r, file, text);
        let now = card_hash(r);
        assert_ne!(last, now, "{file}");
        last = now;
    }
}

#[test]
fn with_vite_what_does_not_build_is_the_projects_failure_and_named() {
    let t = card("vue", "ProductCard.vue", None);
    let r = t.path();
    write(r, "shop/src/money.ts", "export const money = (;\n");
    let (outcome, why) = build_card(r);
    assert_eq!(outcome, ItemOutcome::Fail);
    assert!(why.contains("shop/src/money.ts"), "{why}");
    write(
        r,
        "shop/src/money.ts",
        "import 'no-such-package';\nexport const money = String;\n",
    );
    let (outcome, why) = build_card(r);
    assert_eq!(outcome, ItemOutcome::Fail);
    assert!(why.contains("no-such-package"), "{why}");
    write(
        r,
        "shop/vite.config.ts",
        "throw new Error('no config today');\n",
    );
    let (outcome, why) = build_card(r);
    assert_eq!(outcome, ItemOutcome::Fail);
    assert!(why.contains("no config today"), "{why}");
}

/// A package that is a library, with a page of its own beside it.
#[test]
fn with_vite_a_librarys_own_build_does_not_get_in_the_way() {
    let t = card("react", "ProductCard.tsx", Some("Providers.tsx"));
    let r = t.path();
    let config = r.join("shop/vite.config.ts");
    let library = "build: {\n    lib: { entry: \"src/index.ts\", formats: [\"cjs\", \"iife\"], name: \"shop\" },\n    \
                   outDir: \"build\", copyPublicDir: false, cssCodeSplit: false,\n    \
                   rollupOptions: { external: [\"react\"], input: \"index.html\", output: { entryFileNames: \"shop.js\" } },\n  },\n  plugins";
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, text.replace("plugins", library)).unwrap();
    let other = r.join("shop/component.config.ts");
    fs::rename(&config, &other).unwrap();
    let toml = fs::read_to_string(r.join("spul.toml")).unwrap();
    let named = format!("{toml}config = \"shop/component.config.ts\"\n");
    write(r, "spul.toml", &named);
    assert_eq!(build_card(r), (ItemOutcome::Pass, String::new()));
    assert!(!r.join("shop/build").exists());
    let dir = page_dir(r, "card");
    let page = Page::read(&dir).unwrap();
    for served in page.files.values() {
        let text = fs::read_to_string(dir.join(&served.file)).unwrap();
        assert!(!text.contains("from\"react\"") && !text.contains("require(\"react"));
    }
}

/// The React card with this text for its configuration and packages of ours,
/// each `(name, ours)`, installed beside its own.
fn card_with(config: &str, packages: &[(&str, &str)]) -> tempfile::TempDir {
    let t = card("react", "ProductCard.tsx", None);
    write(t.path(), "shop/vite.config.ts", config);
    let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../node_modules");
    for (name, package) in packages {
        let at = t.path().join("shop/node_modules").join(name);
        if at.exists() {
            // A link to a directory is one on Windows.
            fs::remove_file(&at)
                .or_else(|_| fs::remove_dir(&at))
                .unwrap();
        }
        let installed = ours.join(package).canonicalize();
        make_link(installed.expect("run npm ci at the repository root"), at).unwrap();
    }
    t
}

const ALIAS: &str = "resolve: { alias: { \"@\": import.meta.dirname + \"/src\" } }, \
                     define: { __SHOP__: \"'Shop'\" }";

/// Vite 5 has an entry for `require` too, which cannot build.
#[test]
fn a_page_is_built_by_an_older_vite() {
    let config = format!("export default {{ esbuild: {{ jsx: \"automatic\" }}, {ALIAS} }};\n");
    let t = card_with(&config, &[("vite", "vite-5")]);
    assert_eq!(build_card(t.path()), (ItemOutcome::Pass, String::new()));
}

/// Vite compiles Less in a worker, which takes over how its node was started.
#[test]
fn a_page_can_have_styles_that_vite_compiles_in_a_worker() {
    let config = format!("export default {{ {ALIAS} }};\n");
    let t = card_with(&config, &[("less", "less")]);
    let r = t.path();
    write(
        r,
        "shop/src/look.less",
        "@gone: teal;\n.look { color: @gone }\n",
    );
    let code = fs::read_to_string(r.join("shop/src/ProductCard.tsx")).unwrap();
    write(
        r,
        "shop/src/ProductCard.tsx",
        &format!("import './look.less';\n{code}"),
    );
    assert_eq!(build_card(r), (ItemOutcome::Pass, String::new()));
}

/// The app's files are on another host in production: a page of the test's
/// has them beside it.
#[test]
fn a_page_loads_from_its_own_host() {
    let config = format!(
        "export default {{ base: \"https://cdn.shop.test/v2/\", {ALIAS},\n\
           experimental: {{ renderBuiltUrl: (file) => \"https://cdn.shop.test/\" + file }} }};\n"
    );
    let t = card_with(&config, &[]);
    let r = t.path();
    assert_eq!(build_card(r), (ItemOutcome::Pass, String::new()));
    let dir = page_dir(r, "card");
    let page = Page::read(&dir).unwrap();
    assert!(page.lookup("/v2/logo.svg").is_some(), "{page:?}");
    for served in page.files.values() {
        let text = fs::read_to_string(dir.join(&served.file)).unwrap();
        assert!(!text.contains("cdn.shop.test"), "{text}");
    }
}

/// A plugin can add an entry of its own, a service worker say.
#[test]
fn a_page_loads_its_own_entry_beside_a_plugins() {
    let config = format!(
        "const worker = {{ name: \"worker\", buildStart() {{\n\
           this.emitFile({{ type: \"chunk\", id: import.meta.dirname + \"/src/money.ts\", name: \"aaa\" }});\n\
         }} }};\nexport default {{ plugins: [worker], {ALIAS} }};\n"
    );
    let t = card_with(&config, &[]);
    let r = t.path();
    assert_eq!(build_card(r), (ItemOutcome::Pass, String::new()));
    let html = fs::read_to_string(page_dir(r, "card").join("index.html")).unwrap();
    assert!(html.contains("/page-") && !html.contains("/aaa-"), "{html}");
}

/// `@vitejs/plugin-legacy` builds all twice, for browsers without modules
/// first.
#[test]
fn a_page_loads_the_build_for_browsers_with_modules() {
    let config = format!(
        "const legacy = {{ name: \"legacy\", configResolved(config) {{\n\
           const options = config.build.rolldownOptions ?? config.build.rollupOptions;\n\
           options.output = [{{ ...options.output, format: \"cjs\", entryFileNames: \"old.js\" }}, options.output];\n\
         }} }};\nexport default {{ plugins: [legacy], {ALIAS} }};\n"
    );
    let t = card_with(&config, &[]);
    let r = t.path();
    assert_eq!(build_card(r), (ItemOutcome::Pass, String::new()));
    let html = fs::read_to_string(page_dir(r, "card").join("index.html"));
    let html = html.unwrap_or_else(|e| panic!("{e}: {:?}", page_dir(r, "card")));
    assert!(!html.contains("old.js"), "{html}");
}

#[test]
fn sveltekits_plugin_is_refused_with_what_to_do() {
    let config =
        "export default { plugins: [Promise.resolve([{ name: \"vite-plugin-sveltekit-setup\", \
                  config() { throw new Error(\"no app\"); } }])] };\n";
    let t = card_with(config, &[]);
    let (outcome, why) = build_card(t.path());
    assert_eq!(outcome, ItemOutcome::Fail);
    assert!(
        why.contains("SvelteKit") && why.contains("`config`"),
        "{why}"
    );
}

#[test]
fn a_vite_that_is_not_installed_is_a_tool_error() {
    let t = card("react", "ProductCard.tsx", None);
    fs::remove_dir_all(t.path().join("shop/node_modules")).unwrap();
    card_hash(t.path());
    let e = Components::new(t.path())
        .build(&[CARD.to_string()])
        .unwrap_err()
        .to_string();
    assert!(e.contains("installed"), "{e}");
}

/// Moves what is installed for the project in `dir` away, and returns an npm
/// that installs by putting it back, or fails where there is a `broken`.
fn uninstalled(dir: &Path) -> tempfile::TempDir {
    let bin = tempfile::tempdir().unwrap();
    fs::rename(dir.join("node_modules"), dir.join("kept")).unwrap();
    write(dir, "package-lock.json", "{}");
    write(
        bin.path(),
        "npm.mjs",
        "import { appendFileSync, existsSync, renameSync } from \"node:fs\";\n\
         import { join } from \"node:path\";\n\
         const asked = process.argv.slice(2).join(\" \");\n\
         appendFileSync(join(import.meta.dirname, \"asked\"), `${asked}\\n`);\n\
         if (existsSync(\"broken\")) throw new Error(\"no such version\");\n\
         renameSync(\"kept\", \"node_modules\");\n",
    );
    if cfg!(windows) {
        write(bin.path(), "npm.cmd", "@node \"%~dp0npm.mjs\" %*\r\n");
    } else {
        let run = "#!/bin/sh\nexec node \"$(dirname \"$0\")/npm.mjs\" \"$@\"\n";
        write(bin.path(), "npm", run);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let runs = fs::Permissions::from_mode(0o755);
            fs::set_permissions(bin.path().join("npm"), runs).unwrap();
        }
    }
    bin
}

#[test]
fn a_components_package_is_installed_before_its_page_is_built() {
    let t = card("react", "ProductCard.tsx", None);
    let bin = uninstalled(&t.path().join("shop"));
    let components = Components::new(t.path()).with_managers_in(bin.path());
    for _ in 0..2 {
        let built = components.build(&[CARD.to_string()]).unwrap();
        assert_eq!(built[0].outcome, ItemOutcome::Pass, "{built:?}");
    }
    // Once: after that, what is installed is the person's to change.
    let asked = fs::read_to_string(bin.path().join("asked")).unwrap();
    assert_eq!(asked, "ci\n");
}

#[test]
fn testing_a_component_installs_its_package_too() {
    let t = card("react", "ProductCard.tsx", None);
    let toml = fs::read_to_string(t.path().join("spul.toml")).unwrap();
    write(
        t.path(),
        "spul.toml",
        &(toml + "tests = [\"card.test.js\"]\n"),
    );
    let test = "require(\"node:test\").test(\"runs\", () => {});\n";
    write(t.path(), "card.test.js", test);
    let bin = uninstalled(&t.path().join("shop"));
    let components = Components::new(t.path()).with_managers_in(bin.path());
    let tested = components.test(&[CARD.to_string()]).unwrap();
    assert_eq!(tested[0].outcome, ItemOutcome::Pass, "{tested:?}");
}

#[test]
fn a_component_in_the_root_of_a_workspace_has_the_workspace_installed() {
    let t = card("react", "ProductCard.tsx", None);
    let shop = t.path().join("shop");
    let package = fs::read_to_string(shop.join("package.json")).unwrap();
    let workspace = package.replacen('{', r#"{"workspaces": ["ui"], "#, 1);
    write(&shop, "package.json", &workspace);
    write(&shop, "ui/package.json", r#"{"name": "ui"}"#);
    let bin = uninstalled(&shop);
    let components = Components::new(t.path()).with_managers_in(bin.path());
    let built = components.build(&[CARD.to_string()]).unwrap();
    assert_eq!(built[0].outcome, ItemOutcome::Pass, "{built:?}");
}

#[test]
fn with_esbuild_the_repositorys_packages_are_installed() {
    let t = bundled_repo();
    let r = t.path();
    let package = r#"{"name": "all", "devDependencies": {"esbuild": "*", "shout": "1"}}"#;
    write(r, "package.json", package);
    // The component is in a package of its own, which needs nothing.
    write(r, "web/package.json", r#"{"name": "web"}"#);
    write(r, "web/package-lock.json", "{}");
    let bin = uninstalled(r);
    let components = Components::new(r).with_managers_in(bin.path());
    let built = components.build(&["component:badge".to_string()]).unwrap();
    assert_eq!(built[0].outcome, ItemOutcome::Pass, "{built:?}");
}

#[test]
fn an_install_that_fails_is_a_tool_error_of_that_component_alone() {
    let t = card("react", "ProductCard.tsx", None);
    let toml = fs::read_to_string(t.path().join("spul.toml")).unwrap();
    let badge = "\n[components.badge]\nmodule = \"badge.js\"\nharness = \"mount.js\"\n";
    write(t.path(), "spul.toml", &(toml + badge));
    write(t.path(), "badge.js", "export default 1;\n");
    write(t.path(), "mount.js", "export const mount = () => {};\n");
    let bin = uninstalled(&t.path().join("shop"));
    write(t.path(), "shop/broken", "");
    let components = Components::new(t.path()).with_managers_in(bin.path());
    let both = [CARD.to_string(), "component:badge".to_string()];
    let built = components.build(&both).unwrap();
    assert_eq!(built[0].outcome, ItemOutcome::ToolError, "{built:?}");
    let why = built[0].reason.as_deref().unwrap();
    assert!(why.contains("no such version"), "{why}");
    assert_eq!(built[1].outcome, ItemOutcome::Pass, "{built:?}");
}

#[test]
fn with_esbuild_a_page_uses_spuls_harness_and_a_wrapper() {
    let t = card("react", "ProductCard.tsx", Some("Providers.tsx"));
    let r = t.path();
    with_esbuild(r);
    // esbuild takes nothing from outside the repository.
    fs::remove_dir_all(r.join("shop/node_modules")).unwrap();
    let ours = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../node_modules");
    for package in ["react", "react-dom", "scheduler"] {
        copy_dir(&ours.join(package), &r.join("node_modules").join(package));
    }
    let toml = fs::read_to_string(r.join("spul.toml")).unwrap();
    write(r, "spul.toml", &format!("{toml}bundler = \"esbuild\"\n"));
    assert_eq!(build_card(r), (ItemOutcome::Pass, String::new()));
    write(
        r,
        "spul.toml",
        &format!("{toml}bundler = \"esbuild\"\nconfig = \"shop/vite.config.ts\"\n"),
    );
    let e = Components::new(r).targets().unwrap_err().to_string();
    assert!(e.contains("esbuild reads no configuration"), "{e}");
}

/// A component that imports a package of the workspace, one of a project
/// further down, and one from the registry.
fn repo_with_packages() -> tempfile::TempDir {
    let t = bundled_repo();
    let r = t.path();
    write(
        r,
        "package.json",
        r#"{"name": "root", "private": true, "workspaces": ["packages/*"]}"#,
    );
    write(
        r,
        "packages/text/package.json",
        r#"{"name": "@acme/text", "version": "1.0.0", "main": "index.js"}"#,
    );
    write(r, "packages/text/index.js", "exports.text = (s) => s;\n");
    write(
        r,
        "design/package.json",
        r#"{"name": "@acme/design", "version": "1.0.0", "main": "index.js"}"#,
    );
    write(
        r,
        "design/package-lock.json",
        r#"{"lockfileVersion": 3, "packages": {}}"#,
    );
    write(r, "design/index.js", "exports.colour = \"green\";\n");
    write(
        r,
        "web/src/badge.tsx",
        "import { shout } from \"shout\";\n\
         import { text } from \"@acme/text\";\n\
         import { colour } from \"@acme/design\";\n\
         const jsx = (tag: string, _props: unknown, text: string) => ({ tag, text, colour });\n\
         export function Badge(props: { outcome: string }) {\n  return <span>{shout(text(props.outcome))}</span>;\n}\n",
    );
    t
}

#[test]
fn a_component_depends_on_the_repositorys_packages_it_imports() {
    let t = repo_with_packages();
    let mut deps = Components::new(t.path()).targets().unwrap()[0].deps.clone();
    deps.sort();
    assert_eq!(deps, ["npm:@acme/design", "npm:@acme/text"]);
}

#[test]
fn packages_that_cannot_be_listed_are_an_error_not_no_packages() {
    let t = repo_with_packages();
    fs::write(t.path().join("design/package.json"), [0xff, 0xfe]).unwrap();
    let error = Components::new(t.path()).targets().unwrap_err().to_string();
    assert!(error.contains("package.json"), "{error}");
}
