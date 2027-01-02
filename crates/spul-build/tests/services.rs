//! Services, databases and slices as nodes of the build graph: what moves
//! each one's hash, and which targets that reaches.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use spul_build::{driver::Driver, graph::Graph, BuildAdapter, Target, TargetKind};
use spul_protocol::{
    protocol::RunItem,
    tool::{ToolError, ToolResult},
};

/// One suite, `npm:@shop/app`, a client library of its, and pricing's own
/// Python package, made with a runtime of some version.
struct Fake(PathBuf, &'static str);

impl BuildAdapter for Fake {
    fn name(&self) -> &str {
        "fake"
    }
    fn targets(&self) -> ToolResult<Vec<Target>> {
        let target = |id: &str, inputs: &[&str], deps: &[&str]| Target {
            id: id.into(),
            kind: TargetKind::Library,
            inputs: inputs.iter().map(|i| self.0.join(i)).collect(),
            deps: deps.iter().map(|d| d.to_string()).collect(),
            stamps: vec![format!("runtime {}", self.1)],
        };
        Ok(vec![
            target("npm:@shop/app", &["app/package.json", "app/test.ts"], &[]),
            target(
                "npm:@shop/lib",
                &[
                    "lib/package.json",
                    "lib/index.ts",
                    "lib/tapes/a.json",
                    "lib/kept/tapes/b.json",
                ],
                &["npm:@shop/deep"],
            ),
            target("npm:@shop/deep", &["deep.ts"], &["npm:@shop/lib"]),
            target("npm:@shop/other", &["lib/other.ts"], &[]),
            target(
                "py:pricing",
                &["pricing/pyproject.toml", "pricing/app.py"],
                &["py:money"],
            ),
            target("py:money", &["money.py"], &[]),
        ])
    }
    fn build(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        panic!("nothing here is built")
    }
    fn test(&self, _: &[String]) -> ToolResult<Vec<RunItem>> {
        panic!("nothing here is tested")
    }
}

const TOML: &str = r#"
[services.cart]
start = ["node", "src/server.ts"]
dir = "app/cart"
runtime = "node"
port = 4001
database = "cart"

[services.pricing]
start = ["python", "app.py"]
dir = "pricing"
runtime = "python"
port = 4002

[databases.cart]
engine = "postgres"
migrations = "app/db"
seed = "app/seed.ts#fill"

[slices.all]
services = ["cart", "pricing"]

[slices.cart]
services = ["cart"]

[world]

[[world.overrides]]
tests = "@shop/app::API: *"
slice = "all"

[[world.overrides]]
tests = "@shop/other::*"
slice = "cart"

[build.targets."npm:@shop/app"]
world = true

[build.targets."npm:@shop/other"]
world = true
"#;

fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("spul.toml", TOML),
        ("app/package.json", r#"{"name": "@shop/app"}"#),
        (
            "app/cart/src/server.ts",
            "import '../../shared.ts';\nimport '@shop/lib';\nimport '@shop/app';\n",
        ),
        ("app/cart/src/page.html", "<p>"),
        ("app/tapes/a.json", "{}"),
        ("app/cart/tapes/code.ts", ""),
        ("package-lock.json", "{}"),
        ("pricing/poetry.lock", ""),
        ("app/cart/dist/built.js", "1"),
        ("app/shared.ts", "import './deeper.ts';"),
        ("app/deeper.ts", ""),
        ("app/test.ts", ""),
        ("app/db/001.sql", "create table a ();"),
        ("app/seed.ts", "import './rows.json';"),
        ("app/rows.json", "[]"),
        ("lib/package.json", "{}"),
        ("lib/index.ts", ""),
        ("lib/tapes/a.json", "{}"),
        ("lib/kept/tapes/b.json", "{}"),
        ("deep.ts", ""),
        ("lib/other.ts", ""),
        ("pricing/pyproject.toml", ""),
        ("pricing/app.py", ""),
        ("money.py", ""),
    ] {
        write(dir.path(), path, text);
    }
    dir
}

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn graph(root: &Path) -> ToolResult<Graph> {
    Driver::new(root)
        .with_adapter(Fake(root.to_path_buf(), "1"))
        .graph()
}

/// The nodes of the three tables, and those of the targets that use them,
/// whose hashes the edit of `path` moves.
fn moved(path: &str, text: &str) -> Vec<String> {
    let dir = repo();
    let hashes = |g: Graph| -> BTreeMap<String, String> {
        g.nodes().map(|n| (n.id.clone(), n.hash.clone())).collect()
    };
    let before = hashes(graph(dir.path()).unwrap());
    write(dir.path(), path, text);
    let after = hashes(graph(dir.path()).unwrap());
    let ours = [
        "service:",
        "slice:",
        "database:",
        "npm:@shop/app",
        "npm:@shop/other",
    ];
    after
        .into_iter()
        .filter(|(id, hash)| before.get(id) != Some(hash))
        .map(|(id, _)| id)
        .filter(|id| ours.iter().any(|o| id.starts_with(o)))
        .collect()
}

const ALL_OF_CART: [&str; 5] = [
    "npm:@shop/app",
    "npm:@shop/other",
    "service:cart",
    "slice:all",
    "slice:cart",
];

#[test]
fn a_change_to_a_service_reaches_the_tests_that_run_it() {
    for path in [
        "app/cart/src/server.ts",
        "app/cart/src/page.html",
        // What it imports from elsewhere in the repository.
        "app/shared.ts",
        "app/deeper.ts",
        "lib/index.ts",
        "deep.ts",
        "package-lock.json",
        // A directory of its own that only sounds like a tape's.
        "app/cart/tapes/code.ts",
    ] {
        assert_eq!(moved(path, "// changed"), ALL_OF_CART, "{path}");
    }
    // What a tool writes there, and the tapes of a package it imports, are
    // no code of its own.
    for path in [
        "app/cart/dist/built.js",
        "app/cart/node_modules/pg/index.js",
        "app/cart/.cache/x",
        "app/cart/next-env.d.ts",
        "app/cart/src/tsconfig.tsbuildinfo",
        "lib/tapes/a.json",
        "pricing/pricing.egg-info/PKG-INFO",
        "pricing/build/lib/app.py",
        "pricing/env/pyvenv.cfg",
    ] {
        assert_eq!(moved(path, "// changed"), [""; 0], "{path}");
    }
    // Nor is the rest of the package it is part of.
    assert_eq!(moved("app/test.ts", "// changed"), ["npm:@shop/app"]);
}

#[test]
fn a_service_that_is_a_package_depends_on_what_that_package_needs() {
    for path in ["pricing/app.py", "money.py", "pricing/poetry.lock"] {
        assert_eq!(
            moved(path, "# changed"),
            ["npm:@shop/app", "service:pricing", "slice:all"],
            "{path}"
        );
    }
}

/// The hashes of the slices, with `toml` for `spul.toml` and `edits` made.
fn slices(toml: &str, runtime: &'static str, edits: &[(&str, &str)]) -> Vec<String> {
    let dir = repo();
    write(dir.path(), "spul.toml", toml);
    for (path, text) in edits {
        write(dir.path(), path, text);
    }
    let driver = Driver::new(dir.path()).with_adapter(Fake(dir.path().to_path_buf(), runtime));
    let code = |slice| driver.slice_code(slice).unwrap();
    vec![code("all"), code("cart")]
}

#[test]
fn a_slice_s_hash_is_the_same_on_every_machine() {
    assert_eq!(slices(TOML, "1", &[]), slices(TOML, "2", &[]));
}

#[test]
fn a_tapes_directory_is_where_the_world_or_an_override_puts_it() {
    let tape = [("lib/kept/tapes/b.json", "[]")];
    assert_ne!(slices(TOML, "1", &[]), slices(TOML, "1", &tape));
    let world = "[world]\ntapes = { dir = \"./kept/tapes\" }\n";
    let world = TOML.replace("[world]\n", world);
    assert_eq!(slices(&world, "1", &[]), slices(&world, "1", &tape));
    let one = "slice = \"all\"\ntapes = { dir = \"kept/tapes\" }";
    let one = TOML.replace("slice = \"all\"", one);
    assert_eq!(slices(&one, "1", &[]), slices(&one, "1", &tape));
}

#[test]
fn a_service_in_part_of_a_python_project_depends_on_what_the_project_needs() {
    let toml = TOML.replace("dir = \"pricing\"", "dir = \"pricing/src\"");
    let app = ("pricing/src/app.py", "");
    let before = slices(&toml, "1", &[app]);
    let after = slices(&toml, "1", &[app, ("money.py", "# changed")]);
    assert_ne!(before[0], after[0]);
}

#[test]
fn a_service_without_a_directory_is_the_repository_s_code() {
    let toml = TOML.replace("dir = \"pricing\"\n", "");
    let before = slices(&toml, "1", &[]);
    // Neither what is built in its packages, nor where a service listens.
    let elsewhere = toml.replace("port = 4002", "port = 5002");
    for path in [
        "app/dist/x.js",
        "app/node_modules/pg/index.js",
        "app/tapes/a.json",
    ] {
        assert_eq!(slices(&elsewhere, "1", &[(path, "1")]), before, "{path}");
    }
    assert_ne!(slices(&toml, "1", &[("new.py", "")]), before);
}

#[test]
fn a_service_run_from_what_its_package_builds_is_that_package_s_code() {
    let toml = TOML.replace("dir = \"app/cart\"", "dir = \"app/dist/server\"");
    // It need not be built yet.
    let before = slices(&toml, "1", &[]);
    let built = [("app/dist/server/main.js", "1")];
    assert_eq!(slices(&toml, "1", &built), before);
    assert_ne!(slices(&toml, "1", &[("app/test.ts", "1")]), before);
}

#[test]
fn a_target_that_builds_a_fixture_stays_a_node_of_its_own() {
    let dir = repo();
    let page = "[world]\n[world.fixtures.page]\nmatch = { url = \"http://app/\" }\n\
                response = { file = \"app/dist/index.html\" }\n";
    write(dir.path(), "spul.toml", &TOML.replace("[world]\n", page));
    let graph = graph(dir.path()).unwrap();
    assert!(graph.node("npm:@shop/app").is_some());
    assert!(graph.node("world:fixture:page").is_some());
}

#[test]
fn a_migration_and_what_seeds_a_database_reach_the_services_on_it() {
    let mut all = ALL_OF_CART.to_vec();
    all.insert(0, "database:cart");
    for path in ["app/db/002.sql", "app/db/001.sql", "app/rows.json"] {
        assert_eq!(moved(path, "// changed"), all, "{path}");
    }
}

#[test]
fn the_hash_of_migrations_alone_is_what_tapes_were_recorded_from() {
    let dir = repo();
    let graph = graph(dir.path()).unwrap();
    let hash = &graph.node_of("database:cart").unwrap().hash;
    assert_eq!(
        hash,
        "sha256:a67b92eeaa0df94c98cbce7a98578e9f55ebd18bc15551e7a1cf748bbee0561d"
    );
}

/// The hash of a service depends on the variables that carry its databases,
/// and a Redis database, which starts empty, on nothing, as a MongoDB one does
/// that no command fills.
#[test]
fn the_variable_of_a_database_reaches_the_services_on_it() {
    let hashes = |more: &str, databases: &str| {
        let dir = repo();
        let toml = TOML
            .replace(
                "migrations = \"app/db\"",
                &format!("migrations = \"app/db\"{more}"),
            )
            .replace("database = \"cart\"", databases);
        write(
            dir.path(),
            "spul.toml",
            &format!("{toml}\n[databases.jobs]\nengine = \"redis\"\n[databases.orders]\nengine = \"mongodb\"\n[databases.notes]\nengine = \"sqlite\"\n"),
        );
        let graph = graph(dir.path()).unwrap();
        ["database:cart", "database:jobs", "service:cart"]
            .map(|id| graph.node_of(id).unwrap().hash.clone())
    };
    let one = "database = \"cart\"";
    let before = hashes("", one);
    let renamed = hashes("\nvariable = \"SHOP_URL\"", one);
    assert_eq!(before[..2], renamed[..2]);
    assert_ne!(before[2], renamed[2]);
    let queued = hashes("", "database = [\"cart\", \"jobs\"]");
    assert_eq!(before[..2], queued[..2]);
    assert_ne!(before[2], queued[2]);
}

/// The databases beside one reach the service, whether or not it is built.
#[test]
fn a_database_beside_an_unbuilt_one_reaches_the_service() {
    let hash = |more: &str| {
        let dir = repo();
        let toml = TOML
            .replace("database = \"cart\"", "database = \"notes\"")
            .replace(
                "[slices.all]",
                &format!("[databases.notes]\nengine = \"sqlite\"\n{more}\n[slices.all]"),
            );
        write(dir.path(), "spul.toml", &toml);
        let graph = graph(dir.path()).unwrap();
        graph.node_of("database:notes").unwrap().hash.clone()
    };
    let alone = hash("");
    let queued = hash("also = { QUEUE_URL = \"queue\" }");
    assert_ne!(alone, queued);
    assert_ne!(queued, hash("also = { JOBS_URL = \"queue\" }"));
}

/// So does the form of its URL, which the service and the command read.
#[test]
fn the_form_of_a_databases_url_reaches_what_reads_it() {
    let hashes = |more: &str| {
        let dir = repo();
        let built = "migrate = { command = [\"bin/migrate\"], inputs = [\"app/db\"] }";
        let toml = TOML.replace("migrations = \"app/db\"", &format!("{built}{more}"));
        write(dir.path(), "spul.toml", &toml);
        let graph = graph(dir.path()).unwrap();
        ["database:cart", "service:cart"].map(|id| graph.node_of(id).unwrap().hash.clone())
    };
    let (before, after) = (hashes(""), hashes("\nurl = \"file:{path}\""));
    assert_ne!(before[0], after[0]);
    assert_ne!(before[1], after[1]);
}

#[test]
fn the_variable_of_a_database_reaches_the_command_that_builds_it() {
    let built = "migrate = { command = [\"bin/migrate\"], inputs = [\"app/db\"] }";
    let hash = |more: &str| {
        let dir = repo();
        let toml = TOML.replace("migrations = \"app/db\"", &format!("{built}{more}"));
        write(dir.path(), "spul.toml", &toml);
        let graph = graph(dir.path()).unwrap();
        graph.node_of("database:cart").unwrap().hash.clone()
    };
    assert_eq!(hash(""), hash(""));
    assert_ne!(hash(""), hash("\nvariable = \"SHOP_URL\""));
}

/// Both read the form of a MySQL database's URL, and files do not.
#[test]
fn the_form_of_a_url_reaches_the_services_and_the_command_that_read_it() {
    let hashes = |built: &str, url: &str| {
        let dir = repo();
        let toml = TOML
            .replace("engine = \"postgres\"", "engine = \"mysql\"")
            .replace("migrations = \"app/db\"", &format!("{built}{url}"));
        assert!(toml.contains("mysql"), "{toml}");
        write(dir.path(), "spul.toml", &toml);
        let graph = graph(dir.path()).unwrap();
        ["database:cart", "service:cart"].map(|id| graph.node_of(id).unwrap().hash.clone())
    };
    let url = "\nurl = \"mysql+pymysql://{host}:{port}/{database}\"";
    let files = "migrations = \"app/db\"";
    let (before, after) = (hashes(files, ""), hashes(files, url));
    assert_eq!(before[0], after[0]);
    assert_ne!(before[1], after[1]);
    let command = "migrate = { command = [\"bin/migrate\"], inputs = [\"app/db\"] }";
    let (before, after) = (hashes(command, ""), hashes(command, url));
    assert_ne!(before[0], after[0]);
    assert_ne!(before[1], after[1]);
}

#[test]
fn a_command_and_its_inputs_are_what_a_database_is_built_from() {
    let built = "migrate = { command = [\"bin/migrate\"], inputs = [\"app/db\", \"deep.ts\"] }";
    let toml = TOML.replace("migrations = \"app/db\"", built);
    let nodes = |change: &dyn Fn(&Path)| {
        let dir = repo();
        write(dir.path(), "spul.toml", &toml);
        change(dir.path());
        let graph = graph(dir.path()).unwrap();
        graph.node_of("database:cart").unwrap().hash.clone()
    };
    let before = nodes(&|_| {});
    assert_eq!(before, nodes(&|dir| write(dir, "app/test.ts", "changed")));
    assert_eq!(
        before,
        nodes(&|dir| write(dir, "app/db/__pycache__/m.pyc", "x"))
    );
    let edits: [(&str, String); 5] = [
        ("app/db/001.sql", "changed".into()),
        ("app/db/deep/2.rb", "new".into()),
        ("deep.ts", "changed".into()),
        ("spul.toml", toml.replace("bin/migrate", "bin/other")),
        (
            "spul.toml",
            toml.replace("inputs =", "env = { A = \"1\" }, inputs ="),
        ),
    ];
    for (path, text) in &edits {
        assert_ne!(before, nodes(&|dir| write(dir, path, text)), "{path}");
    }
    let also = toml.replace(
        built,
        &format!("{built}\nalso = {{ CACHE_URL = \"cache\" }}"),
    );
    assert_ne!(before, nodes(&|dir| write(dir, "spul.toml", &also)));

    let dir = repo();
    write(dir.path(), "spul.toml", &toml.replace("deep.ts", "gone.ts"));
    let error = graph(dir.path()).unwrap_err().to_string();
    assert!(error.contains("gone.ts"), "{error}");
}

#[test]
fn how_a_service_starts_is_part_of_it_and_where_it_listens_is_not() {
    let toml = |from: &str, to: &str| moved("spul.toml", &TOML.replace(from, to));
    let pricing = ["npm:@shop/app", "service:pricing", "slice:all"];
    let env = "port = 4002\nenv = { VAT = \"25\" }";
    assert_eq!(toml("port = 4002", env), pricing);
    assert_eq!(toml("port = 4002", "port = 5002\nready = \"/up\""), [""; 0]);
}

#[test]
fn a_tape_s_slice_is_one_its_tests_depend_on() {
    let dir = repo();
    let toml = TOML.replacen("slice = \"all\"", "tapes = { slice = \"all\" }", 1);
    write(dir.path(), "spul.toml", &toml);
    let graph = graph(dir.path()).unwrap();
    let app = graph.node_of("npm:@shop/app").unwrap();
    let slice = graph.node_of("slice:all").unwrap();
    assert!(app.deps.contains(&slice.id), "{:?}", app.deps);
}

#[test]
fn a_table_that_names_what_is_not_there_is_refused() {
    for (from, to, wanted) in [
        (
            "database = \"cart\"",
            "database = \"card\"",
            "database card",
        ),
        (
            "[\"cart\", \"pricing\"]",
            "[\"cart\", \"prices\"]",
            "service prices",
        ),
        ("slice = \"all\"", "slice = \"most\"", "slice most"),
        (
            "slice = \"all\"",
            "tapes = { slice = \"most\" }",
            "slice most",
        ),
        ("dir = \"pricing\"", "dir = \"prices\"", "prices"),
        (
            "dir = \"pricing\"",
            "dir = \"../pricing\"",
            "outside the repository",
        ),
        (
            "migrations = \"app/db\"",
            "migrations = \"app/sql\"",
            "app/sql",
        ),
        ("app/seed.ts#fill", "app/seeds.ts", "app/seeds.ts"),
    ] {
        let dir = repo();
        write(dir.path(), "spul.toml", &TOML.replacen(from, to, 1));
        let error = graph(dir.path()).unwrap_err();
        assert!(
            matches!(&error, ToolError::Internal(m) if m.contains(wanted)),
            "{error}"
        );
    }
}

#[test]
fn a_slice_s_code_is_named_by_its_node() {
    let dir = repo();
    let driver = Driver::new(dir.path()).with_adapter(Fake(dir.path().to_path_buf(), "1"));
    let graph = driver.graph().unwrap();
    let node = graph.node("slice:cart").unwrap();
    assert_eq!(driver.slice_code("cart").unwrap(), node.hash);
    let error = driver.slice_code("card").unwrap_err();
    assert!(matches!(&error, ToolError::Internal(m) if m.contains("slice card")));
}

#[test]
fn the_tapes_of_a_repository_without_packages_are_not_a_services_code() {
    let t = tempfile::tempdir().unwrap();
    let r = t.path();
    let write = |path: &str, text: &str| {
        let path = r.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "spul.toml",
        "[services.shop]\nstart = [\"./shop\"]\nruntime = \"other\"\nport = 4001\n\
         [slices.all]\nservices = [\"shop\"]\n",
    );
    write("shop", "code");
    let code = || Driver::for_repo(r).slice_code("all").unwrap();
    let before = code();
    write("tapes/component-badge--shows-it.json", "{}");
    write("tapes/snapshot-signed-in.json", "{}");
    assert_eq!(code(), before);
    // A directory of that name can hold code there.
    write("tapes/reader.go", "package tapes");
    assert_ne!(code(), before);
}

#[test]
fn a_snapshot_of_a_slice_is_another_once_its_services_or_its_check_change() {
    use spul_protocol::{protocol::SessionClient, world::World};
    let toml = TOML.replace(
        "[world]\n",
        "[world.snapshots.in]\nsetup = \"snap/in.ts\"\ncheck = \"snap/check.ts\"\n\n[world]\n",
    );
    let id = |slice: Option<&str>, client, edit: Option<(&str, &str)>| {
        let dir = repo();
        write(dir.path(), "spul.toml", &toml);
        write(dir.path(), "snap/in.ts", "export default 1;\n");
        write(dir.path(), "snap/check.ts", "export default 1;\n");
        if let Some((path, text)) = edit {
            write(dir.path(), path, text);
        }
        let driver = Driver::new(dir.path()).with_adapter(Fake(dir.path().to_path_buf(), "1"));
        let key = driver.snapshot_key("in", &World::default(), slice, client);
        key.unwrap().id()
    };
    let (browser, none) = (SessionClient::Browser, SessionClient::None);
    let all = id(Some("all"), browser, None);
    assert_eq!(all, id(Some("all"), browser, None));
    let pricing = Some(("pricing/app.py", "# changed"));
    let others = [
        id(Some("all"), none, None),
        id(Some("cart"), browser, None),
        id(None, browser, None),
        id(Some("all"), browser, pricing),
        id(Some("all"), browser, Some(("snap/in.ts", "// changed"))),
        id(Some("all"), browser, Some(("snap/check.ts", "// changed"))),
    ];
    for (i, other) in others.iter().enumerate() {
        assert_ne!(all, *other, "{i}");
    }
    // What does not run in the session is no part of it.
    let cart = id(Some("cart"), browser, None);
    assert_eq!(cart, id(Some("cart"), browser, pricing));
    assert_eq!(id(None, browser, None), id(None, browser, pricing));
}
