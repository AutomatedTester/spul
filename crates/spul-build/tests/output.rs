//! What a JavaScript package's own tools write is no part of its hash, and
//! is known to be its build's.

use std::fs;
use std::path::Path;

use spul_build::driver::Driver;
use spul_protocol::protocol::{BuildRunParams, ItemOutcome};
use tempfile::TempDir;

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A repository that is one package, `app`.
fn repo(files: &[(&str, &str)]) -> TempDir {
    let t = tempfile::tempdir().unwrap();
    write(t.path(), "package.json", r#"{"name":"app"}"#);
    for (path, text) in files {
        write(t.path(), path, text);
    }
    t
}

fn hash(root: &Path, id: &str) -> String {
    let graph = Driver::for_repo(root).graph().unwrap();
    graph.node_of(id).unwrap().hash.clone()
}

/// Whether writing `path` changes the hash of `app`.
fn counts(root: &Path, path: &str) -> bool {
    let before = hash(root, "npm:app");
    write(root, path, "written");
    hash(root, "npm:app") != before
}

#[test]
fn what_a_framework_writes_does_not_count() {
    let t = repo(&[]);
    for path in [
        ".next/server/app/page.js",
        ".next/package.json",
        ".nuxt/tsconfig.app.json",
        ".output/server/index.mjs",
        ".angular/cache/x",
        ".svelte-kit/generated/root.js",
        "dist/app/browser/main.js",
        "coverage/index.html",
        "tsconfig.tsbuildinfo",
        "next-env.d.ts",
    ] {
        assert!(!counts(t.path(), path), "{path}");
    }
    // Directories only some projects have their output in.
    for path in [
        "build/webpack.js",
        "out/x.js",
        ".env.local",
        "src/dist/x.ts",
    ] {
        assert!(counts(t.path(), path), "{path}");
    }
}

#[test]
fn directories_git_ignores_do_not_count_but_files_do() {
    let t = repo(&[
        (
            ".gitignore",
            "# built\n/build\nout/\r\n/src/generated/\nstorage/*\n.env*\n*.log\nreports\nlogs\n!logs\nnode_modules\n",
        ),
        ("e2e/node_modules/.package-lock.json", "{}"),
    ]);
    for path in [
        "build/index.js",
        "out/index.html",
        "packages/x/out/index.html",
        "src/generated/prisma/client.ts",
        "storage/photo.png",
        "e2e/reports/1.xml",
    ] {
        assert!(!counts(t.path(), path), "{path}");
    }
    for path in [
        "src/build/plan.ts",
        ".env.local",
        "npm.log",
        "logs/x",
        "e2e/node_modules/.package-lock.json",
    ] {
        assert!(counts(t.path(), path), "{path}");
    }
}

#[test]
fn what_git_keeps_of_a_directory_it_ignores_counts() {
    let t = repo(&[(
        ".gitignore",
        "build/*\n!build/icons\n!build/plan.md\n**/generated/\n/gen/**\n!/gen/kept/\nout\n!src/out\n!/coverage\n",
    )]);
    for path in [
        "build/index.js",
        "build/server/x.js",
        "src/generated/x.ts",
        "gen/x.ts",
        "gen/deep/x.ts",
        "out/x.js",
        "e2e/out/x.js",
    ] {
        assert!(!counts(t.path(), path), "{path}");
    }
    for path in [
        "build/icons/a.svg",
        "build/plan.md",
        "src/build/x.ts",
        "gen/kept/x.ts",
        "src/out/x.ts",
        "src/gen/x.ts",
    ] {
        assert!(counts(t.path(), path), "{path}");
    }
}

#[test]
fn a_gitignore_above_a_project_counts_for_it() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    write(r, ".gitignore", "/web/public/build\nstatic/js/\ntmp\n");
    write(r, "web/package.json", r#"{"name":"app"}"#);
    write(r, "web/yarn.lock", "");
    assert!(!counts(r, "web/public/build/x.js"));
    assert!(!counts(r, "web/tmp/x.js"));
    assert!(counts(r, "web/static/js/x.js"));
    write(r, "web/.gitignore", "!tmp\n");
    assert!(counts(r, "web/tmp/y.js"));
}

const BUILD: &str = "import { mkdirSync, writeFileSync } from 'node:fs';\n\
    for (const d of ['.next/server', '.next/cache']) {\n\
    mkdirSync(d, { recursive: true });\nwriteFileSync(`${d}/x`, '');\n}\n";

#[test]
fn a_framework_s_build_runs_again_only_when_its_result_is_gone() {
    let t = repo(&[("build.js", BUILD)]);
    let r = t.path();
    write(
        r,
        "package.json",
        r#"{"name":"app","type":"module","scripts":{"build":"node build.js"}}"#,
    );
    let build = || {
        let params = BuildRunParams {
            targets: None,
            filter: None,
            max_bytes: None,
        };
        let mut report = Driver::for_repo(r).build(&params).unwrap();
        report.items.remove(0).outcome
    };
    assert_eq!(build(), ItemOutcome::Pass);
    assert_eq!(build(), ItemOutcome::Skipped);
    // As `next start` and `next dev` do.
    write(r, ".next/cache/images/1", "");
    write(r, ".next/dev/server/x", "");
    assert_eq!(build(), ItemOutcome::Skipped);
    fs::remove_dir_all(r.join(".next/server")).unwrap();
    assert_eq!(build(), ItemOutcome::Pass);
}

#[test]
fn a_file_served_from_what_a_build_writes_is_that_build() {
    // The package at the root too, and before it has been built.
    let t = repo(&[
        ("examples/shop/package.json", r#"{"name":"shop"}"#),
        ("examples/shop/package-lock.json", "{}"),
        ("examples/shop/.gitignore", "/build\n"),
        ("examples/shop/about.html", ""),
        ("examples/one/package.json", r#"{"name":"twin"}"#),
        ("examples/one/package-lock.json", "{}"),
        ("examples/two/package.json", r#"{"name":"twin"}"#),
        ("examples/two/package-lock.json", "{}"),
        ("examples/two/build/icons/a.svg", ""),
        ("examples/two/.gitignore", "build/*\n!build/icons\n"),
        // Next.js writes one there.
        (".next/package.json", r#"{"type":"commonjs"}"#),
    ]);
    let r = t.path();
    for (file, id) in [
        ("dist/app/browser/index.html", Some("npm:app")),
        (".output/public/index.html", Some("npm:app")),
        ("examples/shop/build/client/index.html", Some("npm:shop")),
        ("examples/shop/about.html", None),
        (".next/server/app/index.html", Some("npm:app")),
        (
            "examples/two/build/index.html",
            Some("npm:twin@examples/two"),
        ),
        ("examples/two/build/icons/a.svg", None),
    ] {
        let fixture = format!(
            "[world.fixtures.page]\nmatch = {{ url = \"http://shop.test/\" }}\n\
             response = {{ file = {file:?} }}\n"
        );
        write(r, "spul.toml", &fixture);
        let graph = Driver::for_repo(r).graph().unwrap();
        let deps = &graph.node_of("world:fixture:page").unwrap().deps;
        assert_eq!(deps.first().map(String::as_str), id, "{file}");
    }
}
