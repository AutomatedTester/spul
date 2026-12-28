//! Harness pages of components in an Angular workspace, built by the
//! workspace's own Angular build (`spec/components.md`).

use std::fs;
use std::path::Path;

use spul_build::components::{page_dir, Components, Page};
use spul_build::driver::Driver;
use spul_build::BuildAdapter;
use spul_protocol::protocol::ItemOutcome;

const CARD: &str = "component:card";

const TOML: &str = r#"
[components.card]
module = "shop/src/app/product-card.ts"
export = "ProductCard"
harness = "angular"
wrapper = "shop/src/testing/app.config.ts"
"#;

const PACKAGES: &[&str] = &[
    "@angular/build",
    "@angular/common",
    "@angular/compiler",
    "@angular/compiler-cli",
    "@angular/core",
    "@angular/platform-browser",
    "rxjs",
    "tslib",
    "typescript",
];

fn write(root: &Path, p: &str, c: &str) {
    let p = root.join(p);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, c).unwrap();
}

/// A repository with the sample's workspace in `shop`.
fn shop() -> tempfile::TempDir {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let sample = here.join("tests/samples/angular");
    let t = tempfile::tempdir().unwrap();
    let shop = t.path().join("shop");
    copy_dir(&sample, &shop);
    write(t.path(), "spul.toml", TOML);
    for package in PACKAGES {
        let installed = sample.join("node_modules").join(package).canonicalize();
        let at = shop.join("node_modules").join(package);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        link(
            &installed.expect("run npm ci --prefix crates/spul-build/tests/samples/angular"),
            &at,
        );
    }
    t
}

/// Copies what is in `from`, but for the packages installed there.
fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap();
        if name == "node_modules" || name == ".angular" {
            continue;
        }
        if path.is_dir() {
            copy_dir(&path, &to.join(name));
        } else {
            fs::copy(&path, to.join(name)).unwrap();
        }
    }
}

fn link(target: &Path, at: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, at).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(target, at).unwrap();
}

fn build(r: &Path) -> (ItemOutcome, String) {
    let item = Components::new(r).build(&[CARD.to_string()]).unwrap();
    let why = item[0].reason.clone().unwrap_or_default();
    (item[0].outcome, why)
}

fn hash(r: &Path) -> String {
    let driver = Driver::new(r).with_adapter(Components::new(r));
    let graph = driver.graph().unwrap();
    graph.node_of(CARD).unwrap().hash.clone()
}

/// Changes `from` in the file `p` to `to`.
fn edit(r: &Path, p: &str, from: &str, to: &str) {
    let text = fs::read_to_string(r.join(p)).unwrap();
    assert!(text.contains(from), "{p} has no {from}");
    write(r, p, &text.replace(from, to));
}

#[test]
fn a_page_is_built_by_the_projects_own_angular_build() {
    let t = shop();
    let r = t.path();
    // Another host's fonts, and an app that is not at the root of its own.
    edit(r, "shop/src/index.html", "href=\"/\"", "href=\"/shop/\"");
    write(
        r,
        "shop/src/app/product-card.css",
        ".price { color: var(--gone); background: url(./dot.png) }\n",
    );
    write(r, "shop/src/app/dot.png", "not really a png");
    write(r, "shop/src/extra.css", ".extra { color: red }\n");
    write(
        r,
        "spul.toml",
        &format!("{TOML}css = [\"shop/src/extra.css\"]\n"),
    );
    assert_eq!(build(r), (ItemOutcome::Pass, String::new()));
    let dir = page_dir(r, "card");
    let page = Page::read(&dir).unwrap();
    let read = |url: &str| {
        let served = page
            .lookup(url)
            .unwrap_or_else(|| panic!("{url}: {page:?}"));
        fs::read_to_string(dir.join(&served.file)).unwrap()
    };
    // What the project keeps at the root of its app is there, and nowhere
    // else.
    assert!(read("/shop/logo.svg").contains("teal"));
    let own = "/__spul/components/card";
    assert!(page.lookup(&format!("{own}/logo.svg")).is_none());
    let html = read(own);
    assert!(html.contains("<base href=\"/shop/\">"), "{html}");
    assert!(html.contains("<div id=\"spul-root\"></div>"), "{html}");
    // Every file the page names is served, from under its own path.
    let named: Vec<_> = html
        .split('"')
        .filter(|s| s.ends_with(".js") || s.ends_with(".css"))
        .collect();
    assert!(named.len() >= 2, "{html}");
    let all: String = named
        .iter()
        .inspect(|url| assert!(url.starts_with(own), "{url}"))
        .map(|url| read(url))
        .collect();
    assert!(all.contains("--gone"), "the project's own stylesheet");
    assert!(all.contains(".extra"), "the declared one");
    let under = format!("{own}/");
    let scripts = page.files.iter().filter(|(url, served)| {
        url.starts_with(&under) && served.content_type.starts_with("text/javascript")
    });
    let code: String = scripts.map(|(url, _)| read(url)).collect();
    // As `ng build` builds it: with the production configuration's file.
    assert!(code.contains("Sam's shop"));
    assert!(!code.contains("The development shop"));
    // The picture its styles name is at the path they name it by.
    let picture = page.files.keys().find(|url| url.ends_with(".png"));
    let picture = picture.unwrap_or_else(|| panic!("no picture: {page:?}"));
    assert!(picture.starts_with(&under) && code.contains(&**picture));
    // The app's own output is left as it was.
    assert!(!r.join("shop/dist").exists());
}

#[test]
fn the_hash_moves_with_what_the_component_reaches() {
    let t = shop();
    let r = t.path();
    let mut last = hash(r);
    assert_eq!(build(r).0, ItemOutcome::Pass);
    assert_eq!(last, hash(r), "building changes nothing");
    write(r, "shop/src/app/other.ts", "export {};\n");
    assert_eq!(last, hash(r), "nothing imports it");
    edit(
        r,
        "shop/src/app/product-card.ts",
        "./product-card.html",
        "card.html",
    );
    last = hash(r);
    for (file, text) in [
        ("shop/src/app/card.html", "<p>{{ price() }}</p>"),
        ("shop/src/app/product-card.css", ".price {}\n"),
        ("shop/src/app/money.ts", "export const money = String;\n"),
        ("shop/src/environment.production.ts", "export {};\n"),
        ("shop/src/testing/app.config.ts", "export default 1;\n"),
        ("shop/src/styles.css", "body {}\n"),
        ("shop/src/index.html", "<base href=\"/\">"),
        ("shop/public/logo.svg", "<svg/>"),
        ("shop/package-lock.json", "{ }"),
        ("shop/tsconfig.app.json", "{}"),
    ] {
        write(r, file, text);
        let now = hash(r);
        assert_ne!(last, now, "{file}");
        last = now;
    }
    edit(
        r,
        "shop/angular.json",
        "\"prefix\": \"app\"",
        "\"prefix\": \"x\"",
    );
    assert_ne!(last, hash(r));
}

#[test]
fn what_does_not_compile_is_the_projects_failure_and_named() {
    let t = shop();
    let r = t.path();
    // Only what the page reaches has to compile.
    write(r, "shop/src/app/other.ts", "const n: number = 'one';\n");
    assert_eq!(build(r), (ItemOutcome::Pass, String::new()));
    edit(r, "shop/src/app/product-card.html", "price()", "cost()");
    let (outcome, why) = build(r);
    assert_eq!(outcome, ItemOutcome::Fail);
    assert!(
        why.starts_with("shop/src/app/product-card.html:3: "),
        "{why}"
    );
    assert!(why.contains("cost"), "{why}");
    write(r, "shop/src/styles.css", "@import './gone.css';\n");
    edit(r, "shop/src/app/product-card.html", "cost()", "price()");
    let (outcome, why) = build(r);
    assert_eq!(outcome, ItemOutcome::Fail);
    assert!(why.contains("gone.css"), "{why}");
}

/// A library in the workspace, which has a package and no app of its own.
#[test]
fn a_librarys_component_is_built_by_its_workspace() {
    let t = shop();
    let r = t.path();
    edit(
        r,
        "shop/angular.json",
        "\"projects\": {",
        r#""projects": {
            "ui": {
              "projectType": "library",
              "root": "projects/ui",
              "sourceRoot": "projects/ui/src",
              "architect": {
                "build": {
                  "builder": "@angular/build:ng-packagr",
                  "configurations": {
                    "production": { "tsConfig": "projects/ui/tsconfig.lib.json" }
                  },
                  "defaultConfiguration": "production"
                }
              }
            },"#,
    );
    let ui = "shop/projects/ui";
    write(r, &format!("{ui}/package.json"), r#"{"name": "ui"}"#);
    write(
        r,
        &format!("{ui}/tsconfig.lib.json"),
        r#"{"extends": "../../tsconfig.json", "compilerOptions": {"declaration": true, "types": []},
            "angularCompilerOptions": {"compilationMode": "partial"}, "include": ["src/**/*.ts"]}"#,
    );
    write(
        r,
        &format!("{ui}/src/badge.ts"),
        "import { Component } from '@angular/core';\n\
         @Component({ selector: 'ui-badge', template: 'New today' })\nexport class Badge {}\n",
    );
    write(
        r,
        "spul.toml",
        "[components.card]\nmodule = \"shop/projects/ui/src/badge.ts\"\n\
         export = \"Badge\"\nharness = \"angular\"\n",
    );
    assert_eq!(build(r), (ItemOutcome::Pass, String::new()));
    hash(r);
}

#[test]
fn what_spul_cannot_build_is_a_tool_error() {
    let t = shop();
    let r = t.path();
    let error = || {
        let built = Components::new(r).build(&[CARD.to_string()]);
        built.unwrap_err().to_string()
    };
    edit(
        r,
        "shop/angular.json",
        "@angular/build:application",
        "@angular-devkit/build-angular:browser",
    );
    let e = error();
    assert!(e.contains("build-angular:browser"), "{e}");
    // Without a lockfile, Spul can't install what is missing either.
    fs::remove_file(r.join("shop/package-lock.json")).unwrap();
    fs::remove_dir_all(r.join("shop/node_modules")).unwrap();
    hash(r);
    let e = error();
    assert!(e.contains("installed"), "{e}");
    fs::remove_file(r.join("shop/angular.json")).unwrap();
    let e = error();
    assert!(e.contains("no angular.json"), "{e}");
}

/// The hash follows what no import names, which Angular finds for itself.
#[test]
fn the_hash_moves_with_what_angular_finds_for_itself() {
    let t = shop();
    let r = t.path();
    // An app in the workspace's `projects`, with a library as it is built.
    edit(
        r,
        "shop/angular.json",
        "\"root\": \"\"",
        "\"root\": \"apps/shop\"",
    );
    fs::create_dir_all(r.join("shop/apps")).unwrap();
    fs::rename(r.join("shop/src"), r.join("shop/apps/src")).unwrap();
    fs::create_dir_all(r.join("shop/apps/shop")).unwrap();
    fs::rename(r.join("shop/apps/src"), r.join("shop/apps/shop/src")).unwrap();
    edit(r, "shop/angular.json", "\"src", "\"apps/shop/src");
    write(
        r,
        "spul.toml",
        &TOML.replace("shop/src", "shop/apps/shop/src"),
    );
    edit(
        r,
        "shop/tsconfig.json",
        "./src/app/*\"]",
        "./apps/shop/src/app/*\"], \"ui\": [\"./dist/ui\"]",
    );
    write(r, "shop/dist/ui/package.json", r#"{"module": "ui.mjs"}"#);
    write(r, "shop/config/base.json", "{}");
    edit(
        r,
        "shop/tsconfig.app.json",
        "./tsconfig.json",
        "./config/base.json",
    );
    let card = "shop/apps/shop/src/app/product-card.ts";
    edit(
        r,
        card,
        "import { money }",
        "import \"ui\";\nimport { money }",
    );
    edit(
        r,
        card,
        "styleUrl: \"./product-card.css\"",
        "styles: `@use \"../look/mixins\" as m;`",
    );
    write(r, "shop/apps/shop/src/look/_mixins.scss", "");
    let mut last = hash(r);
    write(r, "shop/apps/shop/src/app/price.ts", "export {};\n");
    assert_eq!(last, hash(r), "nothing imports it");
    for (file, text) in [
        ("shop/dist/ui/ui.mjs", "export const a = 1;\n"),
        ("shop/config/base.json", "{ }"),
        ("shop/apps/shop/src/look/_mixins.scss", "$a: 1;\n"),
        ("shop/apps/shop/src/typings.d.ts", "declare const A: 1;\n"),
        ("shop/apps/shop/.postcssrc.json", "{}"),
        ("shop/apps/shop/.browserslistrc", "last 1 Chrome version\n"),
    ] {
        write(r, file, text);
        let now = hash(r);
        assert_ne!(last, now, "{file}");
        last = now;
    }
    // A module declares the component, and what its template uses.
    edit(
        r,
        card,
        "@Component({",
        "@Component({\n  standalone: false,",
    );
    last = hash(r);
    write(r, "shop/apps/shop/src/app/price.ts", "export { };\n");
    assert_ne!(last, hash(r));
}

#[test]
fn a_component_of_a_module_is_built_with_what_the_module_gives_it() {
    let t = shop();
    let r = t.path();
    edit(
        r,
        "shop/src/app/product-card.ts",
        "@Component({",
        "@Component({\n  standalone: false,",
    );
    edit(
        r,
        "shop/src/app/product-card.html",
        "{{ price() }}",
        "<app-price />",
    );
    write(
        r,
        "shop/src/app/shop.module.ts",
        "import { Component, NgModule } from '@angular/core';\n\
         import { ProductCard } from './product-card';\n\
         @Component({ selector: 'app-price', template: 'Ask us' })\nexport class Price {}\n\
         @NgModule({ declarations: [ProductCard], imports: [Price] })\nexport class ShopModule {}\n",
    );
    assert_eq!(build(r), (ItemOutcome::Pass, String::new()));
}

/// Options that would leave the page without something, or put it where the
/// app does not look.
#[test]
fn a_page_has_what_its_app_loads_for_itself() {
    let t = shop();
    let r = t.path();
    edit(r, "shop/src/index.html", "href=\"/\"", "href=\"./\"");
    write(r, "shop/src/dark.css", "body { color: white }\n");
    edit(
        r,
        "shop/angular.json",
        "\"styles\": [",
        "\"externalDependencies\": [\"rxjs\"],\n\
         \"styles\": [{ \"input\": \"src/dark.css\", \"bundleName\": \"dark\", \"inject\": false }, ",
    );
    // Another app at the same root, with sources of its own.
    edit(
        r,
        "shop/angular.json",
        "\"projects\": {",
        r#""projects": { "admin": { "projectType": "application", "root": "", "sourceRoot": "admin",
             "architect": { "build": { "builder": "@angular/build:application" } } },"#,
    );
    assert_eq!(build(r), (ItemOutcome::Pass, String::new()));
    let dir = page_dir(r, "card");
    let page = Page::read(&dir).unwrap();
    assert!(page.lookup("/dark.css").is_some(), "{page:?}");
    assert!(page.lookup("/logo.svg").is_some(), "{page:?}");
    for served in page.files.values() {
        let text = fs::read(dir.join(&served.file)).unwrap();
        let text = String::from_utf8_lossy(&text);
        assert!(!text.contains("from\"rxjs\"") && !text.contains("<base href=\"./\">"));
    }
    assert!(fs::read_dir(r.join("shop/node_modules/.spul"))
        .unwrap()
        .next()
        .is_none());
}
