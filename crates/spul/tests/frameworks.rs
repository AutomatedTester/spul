//! `spul init` recognising web frameworks, held to what `spec/skills.md`
//! says of them ("Web frameworks").

use std::{fs, path::Path, process::Command};

use spul_protocol::validate::{errors, Schema};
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

/// The `spul.toml` that `spul init --config` writes for `files`: its text,
/// and its tables once held to the schemas.
#[track_caller]
fn configured(files: &[(&str, &str)]) -> (String, toml::Table) {
    let (_dir, root) = repo(files);
    let (code, said) = init(&root, &["--config"]);
    assert_eq!(code, 0, "{said}");
    let text = fs::read_to_string(root.join("spul.toml")).unwrap_or_else(|e| panic!("{e}: {said}"));
    let table = tables(&text);
    let (code, again) = init(&root, &["--config", "--check"]);
    assert_eq!(code, 0, "running it again changes nothing: {again}");
    (text, table)
}

#[track_caller]
fn tables(text: &str) -> toml::Table {
    let table: toml::Table = toml::from_str(text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let mut services = table.clone();
    services.retain(|key, _| ["services", "slices", "databases"].contains(&key));
    let value = serde_json::to_value(&services).unwrap();
    valid(Schema::Services, "ServicesConfig", &value, text);
    if let Some(world) = table.get("world") {
        let value = serde_json::to_value(world).unwrap();
        valid(Schema::World, "World", &value, text);
    }
    table
}

#[track_caller]
fn valid(schema: Schema, name: &str, value: &serde_json::Value, text: &str) {
    let errors = errors(schema, name, value);
    assert!(errors.is_empty(), "{errors:?}\n{text}");
}

#[track_caller]
fn same(table: &toml::Table, expected: &str) {
    let expected: toml::Table = toml::from_str(expected).unwrap();
    assert_eq!(table, &expected, "\n{table}\nis not\n{expected}");
}

const NEXT: &str = r#"{
  "name": "@acme/web",
  "scripts": {
    "start": "next start",
    "worker": "node --env-file-if-exists=.env --import tsx src/worker.ts",
    "db:migrate": "node --env-file-if-exists=.env --import tsx src/db/migrate.ts"
  },
  "dependencies": { "next": "16.5.3", "react": "19.3.1", "pg": "^8.23.1" }
}"#;

#[test]
fn a_next_app_is_a_service_with_its_worker_and_database() {
    let (text, table) = configured(&[
        ("package.json", NEXT),
        ("package-lock.json", "{}"),
        ("app/page.tsx", ""),
        ("src/db/migrate.ts", ""),
        (
            ".env.example",
            "# where mail goes\nMAIL_KEY=re_live_123\nDATABASE_URL=postgres://localhost/shop\n",
        ),
    ]);
    same(
        &table,
        r#"
        [services.web]
        start = ["node", "node_modules/next/dist/bin/next", "start"]
        runtime = "node"
        port = 4001
        database = "web"
        env = { NODE_ENV = "production" }
        workers = [["node", "--import", "tsx", "src/worker.ts"]]

        [databases.web]
        engine = "postgres"

        [databases.web.migrate]
        command = ["node", "--import", "tsx", "src/db/migrate.ts"]
        inputs = ["package-lock.json", "src/db"]

        [slices.web]
        services = ["web"]

        [world]
        slice = "web"
        "#,
    );
    assert!(text.contains("MAIL_KEY"), "{text}");
    assert!(!text.contains("re_live_123"), "never a value: {text}");
}

#[test]
fn a_next_app_that_is_exported_is_a_directory() {
    let (_, table) = configured(&[
        ("package.json", NEXT),
        (
            "next.config.ts",
            "export default {\n  output: 'export',\n};\n",
        ),
    ]);
    same(
        &table,
        r#"
        [world.fixtures.web]
        match = { url = "http://web/*" }
        response = { dir = "out" }
        "#,
    );
}

#[test]
fn next_is_started_from_where_a_workspace_installs_it() {
    let (_, table) = configured(&[
        (
            "package.json",
            r#"{ "name": "root", "workspaces": ["apps/*"] }"#,
        ),
        ("package-lock.json", "{}"),
        ("apps/web/app/page.tsx", ""),
        (
            "apps/web/package.json",
            r#"{ "name": "web", "dependencies": { "next": "16" } }"#,
        ),
    ]);
    let web = &table["services"]["web"];
    assert_eq!(web["dir"].as_str(), Some("apps/web"));
    assert_eq!(
        web["start"][1].as_str(),
        Some("../../node_modules/next/dist/bin/next"),
        "npm installs a workspace at its root"
    );
}

#[test]
fn a_nuxt_app_is_the_server_it_builds() {
    let (_, table) = configured(&[
        (
            "package.json",
            r#"{ "scripts": { "db:migrate": "drizzle-kit migrate" },
                 "dependencies": { "nuxt": "^4.7.1", "vue": "^3.5", "pg": "^8" },
                 "devDependencies": { "drizzle-kit": "^0.31.11", "vite": "^8" } }"#,
        ),
        ("pnpm-lock.yaml", ""),
        ("nuxt.config.ts", ""),
        (
            "drizzle.config.ts",
            "export default defineConfig({\n  out: './server/migrations',\n})\n",
        ),
        ("server/migrations/0000_first.sql", ""),
    ]);
    same(
        &table,
        r#"
        [services.shop]
        start = ["node", ".output/server/index.mjs"]
        runtime = "node"
        port = 4001
        database = "shop"
        env = { NODE_ENV = "production" }

        [databases.shop]
        engine = "postgres"

        [databases.shop.migrate]
        command = ["node", "node_modules/drizzle-kit/bin.cjs", "migrate"]
        inputs = ["drizzle.config.ts", "pnpm-lock.yaml", "server/migrations"]

        [slices.shop]
        services = ["shop"]

        [world]
        slice = "shop"
        "#,
    );
}

const REACT: &[(&str, &str)] = &[
    (
        "web/package.json",
        r#"{ "name": "web", "dependencies": { "react": "19" }, "devDependencies": { "vite": "^8" } }"#,
    ),
    ("web/index.html", "<div id=root></div>"),
    (
        "web/vite.config.ts",
        "// proxy: { '/old': 1 }\nexport default defineConfig({\n  server: { proxy: { '/api': api, '/files/': { target: 'http://x', } } },\n})\n",
    ),
];

#[test]
fn a_single_page_app_is_served_beside_its_back_end() {
    let files = [
        REACT,
        &[
            ("api/pyproject.toml", "[project]\nname = \"api\"\ndependencies = [\"fastapi[standard]>=0.1\", \"psycopg[binary]\", \"alembic\", \"procrastinate\"]\n"),
            ("api/uv.lock", ""),
            ("api/alembic.ini", "[alembic]\nscript_location = %(here)s/migrations\n"),
            ("api/migrations/env.py", ""),
            ("api/app/main.py", "app = FastAPI()"),
        ],
    ]
    .concat();
    let (text, table) = configured(&files);
    assert!(text.contains("procrastinate jobs"), "{text}");
    same(
        &table,
        r#"
        [services.api]
        start = [".venv/bin/python", "-m", "fastapi", "run"]
        dir = "api"
        runtime = "python"
        port = 4001
        database = "api"

        [databases.api]
        engine = "postgres"

        [databases.api.migrate]
        command = [".venv/bin/python", "-m", "alembic", "upgrade", "heads"]
        dir = "api"
        inputs = ["api/alembic.ini", "api/migrations", "api/uv.lock"]

        [slices.api]
        services = ["api"]

        [world]
        slice = "api"

        [world.fixtures.web]
        match = { url = "http://api/*" }
        response = { dir = "web/dist", fallback = "index.html", except = ["/api/*", "/files/*"] }
        "#,
    );
}

#[test]
fn a_single_page_app_alone_says_that_its_back_end_is_missing() {
    let (text, table) = configured(REACT);
    same(
        &table,
        r#"
        [world.fixtures.web]
        match = { url = "http://web/*" }
        response = { dir = "web/dist", fallback = "index.html", except = ["/api/*", "/files/*"] }
        "#,
    );
    assert!(
        text.contains("# It sends /api and /files to a back end"),
        "{text}"
    );
}

#[test]
fn an_angular_app_is_the_browser_directory_of_its_build() {
    let (_, table) = configured(&[
        (
            "package.json",
            r#"{ "name": "x", "dependencies": { "@angular/core": "^22" } }"#,
        ),
        (
            "angular.json",
            r#"{ "projects": {
                 "ui": { "projectType": "library", "root": "projects/ui" },
                 "store": { "projectType": "application", "root": "", "architect": {
                   "build": { "builder": "@angular/build:application", "options": {} },
                   "serve": { "options": { "proxyConfig": "proxy.conf.json" } } } } } }"#,
        ),
        (
            "proxy.conf.json",
            r#"{ "/api": { "target": "http://localhost:3000" } }"#,
        ),
    ]);
    same(
        &table,
        r#"
        [world.fixtures.store]
        match = { url = "http://store/*" }
        response = { dir = "dist/store/browser", fallback = "index.html", except = ["/api/*"] }
        "#,
    );
}

#[test]
fn a_django_project_is_served_and_migrated_as_its_manage_py_says() {
    let (text, table) = configured(&[
        ("pyproject.toml", "[project]\nname = \"shop\"\ndependencies = [\"Django>=6.1\", \"psycopg[binary]>=3\", \"django-tasks-db\", \"gunicorn>=27 ; sys_platform != 'win32'\"]\n"),
        ("uv.lock", ""),
        ("manage.py", "os.environ.setdefault(\"DJANGO_SETTINGS_MODULE\", \"config.settings\")\n"),
        ("config/settings.py", ""),
        ("config/wsgi.py", ""),
        ("orders/migrations/0001_initial.py", ""),
        ("catalogue/migrations/0001_initial.py", ""),
    ]);
    same(
        &table,
        r#"
        [services.shop]
        start = [".venv/bin/python", "-m", "gunicorn", "config.wsgi"]
        runtime = "python"
        port = 4001
        database = "shop"
        workers = [[".venv/bin/python", "manage.py", "db_worker"]]

        [databases.shop]
        engine = "postgres"

        [databases.shop.migrate]
        command = [".venv/bin/python", "manage.py", "migrate"]
        inputs = ["catalogue/migrations", "config/settings.py", "orders/migrations", "uv.lock"]

        [slices.shop]
        services = ["shop"]

        [world]
        slice = "shop"
        "#,
    );
    assert!(text.contains("ALLOWED_HOSTS"), "{text}");
}

#[test]
fn a_rails_app_has_its_other_databases_and_its_jobs() {
    let (text, table) = configured(&[
        ("Gemfile", "source \"https://rubygems.org\"\ngem \"rails\", \"~> 8.1\"\ngem \"pg\", \"~> 1.1\"\n"),
        ("Gemfile.lock", ""),
        ("bin/rails", ""),
        ("bin/jobs", ""),
        ("config/routes.rb", "get \"up\" => \"rails/health#show\", as: :rails_health_check\n"),
        ("config/database.yml", "default: &default\n  adapter: postgresql\n\nproduction:\n  primary: &primary_production\n    <<: *default\n  cache:\n    <<: *primary_production\n  queue:\n    <<: *primary_production\n"),
        ("config/environments/production.rb", "  # config.assume_ssl = true\n  config.force_ssl = true\n"),
        ("db/schema.rb", ""),
    ]);
    same(
        &table,
        r#"
        [services.shop]
        start = ["ruby", "bin/rails", "server"]
        runtime = "ruby"
        port = 4001
        ready = "/up"
        database = "shop"
        env = { RAILS_ENV = "production", SECRET_KEY_BASE_DUMMY = "1", SOLID_QUEUE_SUPERVISOR_MODE = "async" }
        workers = [["ruby", "bin/jobs"]]

        [databases.shop]
        engine = "postgres"
        also = { CACHE_DATABASE_URL = "cache", QUEUE_DATABASE_URL = "queue" }

        [databases.shop.migrate]
        command = ["ruby", "bin/rails", "db:prepare"]
        env = { RAILS_ENV = "production", SECRET_KEY_BASE_DUMMY = "1" }
        inputs = ["Gemfile.lock", "config", "db"]

        [slices.shop]
        services = ["shop"]

        [world]
        slice = "shop"
        "#,
    );
    assert!(text.contains("force_ssl"), "{text}");
}

/// The note for an app whose driver is one for MySQL and MariaDB both.
const WHICH: &str = "For MariaDB, write engine = \"mariadb\"";

#[test]
fn a_rails_app_on_mysql_gets_a_url_that_names_its_adapter() {
    for (gem, url) in [
        ("mysql2", "mysql2://{user}@{host}:{port}/{database}"),
        ("trilogy", "trilogy://{user}@{host}:{port}/{database}"),
    ] {
        let gems = format!("gem \"rails\", \"~> 8.1\"\ngem \"{gem}\"\n");
        let (text, table) = configured(&[
            ("Gemfile", &gems),
            ("bin/rails", ""),
            (
                "config/database.yml",
                "production:\n  primary:\n    <<: *default\n  queue:\n    <<: *default\n",
            ),
            ("db/schema.rb", ""),
        ]);
        let mut databases = table.clone();
        databases.retain(|name, _| name == "databases");
        same(
            &databases,
            &format!(
                r#"
                [databases.shop]
                engine = "mysql"
                url = "{url}"
                also = {{ QUEUE_DATABASE_URL = "queue" }}

                [databases.shop.migrate]
                command = ["ruby", "bin/rails", "db:prepare"]
                env = {{ RAILS_ENV = "production", SECRET_KEY_BASE_DUMMY = "1" }}
                inputs = ["config", "db"]
                "#
            ),
        );
        assert!(text.contains(WHICH), "{text}");
    }
}

#[test]
fn a_django_project_on_mysql_gets_a_database() {
    for driver in ["mysqlclient", "PyMySQL"] {
        let project =
            format!("[project]\nname = \"shop\"\ndependencies = [\"django\", \"{driver}\"]\n");
        says(
            &[
                ("pyproject.toml", &project),
                (
                    "manage.py",
                    "os.environ.setdefault(\"DJANGO_SETTINGS_MODULE\", \"config.settings\")\n",
                ),
                ("config/settings.py", ""),
            ],
            &[
                WHICH,
                "engine = \"mysql\"\n\n[databases.shop.migrate]",
                "\"manage.py\", \"migrate\"",
            ],
            &["url = ", "Postgres"],
        );
    }
}

#[test]
fn a_fastapi_app_on_mysql_gets_a_url_that_names_its_driver() {
    for (drivers, url) in [
        ("\"mysqlclient\"", ""),
        (
            "\"pymysql\"",
            "url = \"mysql+pymysql://{user}@{host}:{port}/{database}\"\n",
        ),
        // aiomysql brings PyMySQL, which a project may also list.
        (
            "\"aiomysql\", \"pymysql\"",
            "url = \"mysql+aiomysql://{user}@{host}:{port}/{database}\"\n",
        ),
    ] {
        let project = format!(
            "[project]\nname = \"api\"\ndependencies = [\"fastapi[standard]\", \"alembic\", {drivers}]\n"
        );
        let engine = format!("engine = \"mysql\"\n{url}\n[databases.api.migrate]");
        says(
            &[
                ("pyproject.toml", &project),
                ("main.py", ""),
                ("alembic.ini", "script_location = migrations\n"),
                ("migrations/env.py", ""),
            ],
            &[WHICH, &engine],
            &[],
        );
    }
}

#[test]
fn a_node_app_on_mysql_or_mariadb_gets_a_database() {
    let app = |needs: &str| {
        format!(
            r#"{{ "name": "api", "scripts": {{ "start": "node server.js", "migrate": "node migrate.js" }}, "dependencies": {{ "express": "5", {needs} }} }}"#
        )
    };
    says(
        &[
            ("package.json", &app(r#""mysql2": "3""#)),
            ("migrate.js", ""),
        ],
        &[WHICH, "engine = \"mysql\"\n\n[databases.api.migrate]"],
        &[],
    );
    // MariaDB's own driver.
    says(
        &[
            ("package.json", &app(r#""mariadb": "3""#)),
            ("migrate.js", ""),
        ],
        &["engine = \"mariadb\"\nurl = \"mariadb://{user}@{host}:{port}/{database}\"\n\n[databases.api.migrate]"],
        &[WHICH],
    );
    // Prisma says which in its schema, whatever driver it is given.
    says(
        &[
            (
                "package.json",
                &app(r#""@prisma/client": "7", "@prisma/adapter-mariadb": "7""#),
            ),
            ("migrate.js", ""),
            (
                "prisma/schema.prisma",
                "datasource db {\n  provider = \"mysql\"\n}\n",
            ),
        ],
        &[WHICH, "engine = \"mysql\""],
        &[],
    );
    // Nothing says what makes its tables.
    says(
        &[(
            "package.json",
            r#"{ "name": "api", "scripts": { "start": "node server.js" }, "dependencies": { "express": "5", "mysql2": "3" } }"#,
        )],
        &["It uses MySQL or MariaDB, and nothing found says how its tables are made"],
        &["\nengine = "],
    );
}

#[test]
fn what_an_orm_is_set_to_goes_before_the_drivers_there_are() {
    let package = r#"{ "name": "api", "scripts": { "start": "node server.js" }, "dependencies": { "express": "5", "pg": "8", "mysql2": "3", "@prisma/client": "7" }, "devDependencies": { "prisma": "7" } }"#;
    says(
        &[
            ("package.json", package),
            (
                "prisma/schema.prisma",
                "datasource db {\n  provider = \"mysql\"\n}\n",
            ),
            ("prisma/migrations/1/migration.sql", ""),
        ],
        &["engine = \"mysql\""],
        &["postgres"],
    );
    says(
        &[
            (
                "package.json",
                r#"{ "name": "api", "scripts": { "start": "node server.js" }, "dependencies": { "express": "5", "pg": "8", "mysql2": "3", "drizzle-orm": "1" }, "devDependencies": { "drizzle-kit": "1" } }"#,
            ),
            (
                "drizzle.config.ts",
                "export default defineConfig({ dialect: \"mysql\", out: \"./drizzle\" });\n",
            ),
            ("drizzle/0000.sql", ""),
        ],
        &["engine = \"mysql\""],
        &["postgres"],
    );
    // One note says that the database is to be declared, and not two.
    says(
        &[(
            "package.json",
            r#"{ "name": "api", "scripts": { "start": "node server.js" }, "dependencies": { "express": "5", "mariadb": "3", "@prisma/client": "7" } }"#,
        )],
        &["It uses MariaDB"],
        &["It uses Prisma"],
    );
}

#[test]
fn a_rails_app_with_two_drivers_has_the_adapter_it_is_set_to() {
    let gems = "gem \"rails\"\ngem \"mysql2\"\ngem \"trilogy\"\ngroup :development do\n  gem \"pg\"\nend\n";
    for (settings, has) in [
        (
            "default: &default\n  adapter: trilogy\n\nproduction:\n  primary:\n    <<: *default\n",
            "url = \"trilogy://",
        ),
        (
            "development:\n  adapter: postgresql\n\nproduction:\n  adapter: mysql2 # as it is hosted\n",
            "url = \"mysql2://",
        ),
        (
            "production:\n  url: <%= ENV[\"DATABASE_URL\"] %>\n",
            "engine = \"postgres\"",
        ),
    ] {
        says(
            &[
                ("Gemfile", gems),
                ("bin/rails", ""),
                ("config/database.yml", settings),
            ],
            &[has],
            &[],
        );
    }
}

#[test]
fn a_nest_app_and_an_express_app_start_as_their_scripts_do() {
    let (_, table) = configured(&[
        (
            "a/package.json",
            r#"{ "name": "orders", "scripts": { "start:prod": "node dist/main" }, "dependencies": { "@nestjs/core": "11" } }"#,
        ),
        (
            "b/package.json",
            r#"{ "name": "mail", "scripts": { "start": "node src/server.js" }, "dependencies": { "express": "5" } }"#,
        ),
    ]);
    same(
        &table,
        r#"
        [services.orders]
        start = ["node", "dist/main"]
        dir = "a"
        runtime = "node"
        port = 4001
        env = { NODE_ENV = "production" }

        [services.mail]
        start = ["node", "src/server.js"]
        dir = "b"
        runtime = "node"
        port = 4002
        env = { NODE_ENV = "production" }

        [slices.app]
        services = ["orders", "mail"]

        [world]
        slice = "app"
        "#,
    );
}

#[test]
fn an_app_that_nothing_says_how_to_start_is_only_named() {
    let (_dir, root) = repo(&[
        (
            "api/pyproject.toml",
            "[project]\nname = \"api\"\ndependencies = [\"flask\"]\n",
        ),
        (
            "jobs/package.json",
            r#"{ "scripts": { "start": "npm run build && node ." }, "dependencies": { "express": "5" } }"#,
        ),
    ]);
    let (code, said) = init(&root, &["--config"]);
    assert_eq!(code, 0, "{said}");
    assert!(
        said.contains("found Flask in api, but Spul cannot tell"),
        "{said}"
    );
    assert!(
        said.contains("found Express in jobs, but Spul cannot tell"),
        "{said}"
    );
    assert!(!root.join("spul.toml").exists());
}

#[test]
fn without_config_the_tables_for_a_file_that_is_there_are_only_printed() {
    let own = "# ours\n";
    let (_dir, root) = repo(&[
        ("package.json", NEXT),
        ("app/page.tsx", ""),
        ("spul.toml", own),
    ]);
    let spul_toml = || fs::read_to_string(root.join("spul.toml")).unwrap();
    let (code, said) = init(&root, &[]);
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("found Next.js"), "{said}");
    assert!(said.contains("[services.web]"), "{said}");
    assert!(said.contains("spul init --config"), "{said}");
    assert_eq!(spul_toml(), own);
    let (code, said) = init(&root, &["--check"]);
    assert_eq!(code, 0, "not a change: {said}");
    let (code, said) = init(&root, &["--check", "--config"]);
    assert_eq!(code, 1, "{said}");
    assert!(said.contains("would change spul.toml"), "{said}");
    assert_eq!(spul_toml(), own);
}

#[test]
fn what_spul_toml_holds_stays_and_names_an_app() {
    let mut files = REACT.to_vec();
    let old = "# ours\r\n[world]\r\nseed = 7\r\n\r\n[services.web]\r\nstart = [\"node\", \"x.js\"]\r\ndir = \"./old\"\r\nruntime = \"node\"\r\nport = 4001";
    files.push(("spul.toml", old));
    files.push(("old/app/page.tsx", ""));
    files.push((
        "old/package.json",
        r#"{ "name": "old", "dependencies": { "next": "15" } }"#,
    ));
    files.push(("new/app/page.tsx", ""));
    files.push((
        "new/package.json",
        r#"{ "name": "new", "dependencies": { "next": "16" } }"#,
    ));
    let (_dir, root) = repo(&files);
    let (code, said) = init(&root, &["--config"]);
    assert_eq!(code, 0, "{said}");
    assert!(!said.contains("in old"), "{said}");
    let text = fs::read_to_string(root.join("spul.toml")).unwrap();
    assert!(text.starts_with(old), "{text}");
    assert!(
        !text.replace("\r\n", "").contains('\n'),
        "its line ends: {text:?}"
    );
    let table = tables(&text);
    assert_eq!(table["world"]["seed"].as_integer(), Some(7));
    assert_eq!(table["services"]["new"]["port"].as_integer(), Some(4002));
    assert_eq!(table["slices"]["new"]["services"][0].as_str(), Some("new"));
    assert!(table["world"]["fixtures"].get("web-2").is_some());
}

#[test]
fn a_file_the_tables_do_not_fit_in_is_an_error() {
    for old in ["world = { seed = 7 }\n", "not toml"] {
        let mut files = REACT.to_vec();
        files.push(("spul.toml", old));
        let (_dir, root) = repo(&files);
        let (code, said) = init(&root, &["--config"]);
        assert_eq!(code, 2, "{said}");
        assert!(said.contains("spul.toml"), "{said}");
        assert_eq!(fs::read_to_string(root.join("spul.toml")).unwrap(), old);
        assert!(!root.join("AGENTS.md").exists(), "nothing is written");
        let (code, said) = init(&root, &[]);
        assert_eq!(code, 0, "not asked to change it: {said}");
        let read = old != "not toml";
        assert_eq!(said.contains("did not look for web apps"), !read, "{said}");
    }
}

/// Each app as it is laid out, and what its tables say.
#[track_caller]
fn says(files: &[(&str, &str)], has: &[&str], has_not: &[&str]) {
    let (text, _) = configured(files);
    for part in has {
        assert!(text.contains(part), "{part} is not in\n{text}");
    }
    for part in has_not {
        assert!(!text.contains(part), "{part} is in\n{text}");
    }
}

/// A Vite app at the root with this configuration.
fn vite(config: &str) -> [(&str, &str); 3] {
    [
        (
            "package.json",
            r#"{ "name": "web", "dependencies": { "vue": "3" }, "devDependencies": { "vite": "8" } }"#,
        ),
        ("index.html", ""),
        ("vite.config.js", config),
    ]
}

#[test]
fn a_vite_configuration_is_read_at_its_top_alone() {
    let plugins = "plugins: [vue(), pwa({ base: '/sw/' })]";
    let config = format!("export default defineConfig({{\n  /*\n  base: '/old/',\n  */\n  {plugins},\n  base: '/app',\n  build: {{ outDir: 'public/build' }},\n}})");
    says(
        &vite(&config),
        &[
            "base = \"/app/\"",
            "dir = \"public/build\"",
            "open http://web/app/",
        ],
        &["/old/", "/sw/"],
    );
    let config =
        format!("export default defineConfig(({{ mode }}) => {{\n  return {{ {plugins} }}\n}})");
    says(&vite(&config), &["dir = \"dist\""], &["/sw/"]);
}

#[test]
fn what_a_vite_configuration_works_out_is_a_comment() {
    says(
        &vite("export default { build: { outDir: resolve(__dirname, 'x') }, server: { port: 1, proxy } }"),
        &["# Its configuration works out outDir", "by a setting Spul cannot read"],
        &["except ="],
    );
    says(
        &vite("export default { server: { proxy: { '/api': { target, rewrite: (p) => p.slice(4) } } } }"),
        &["changes the paths it sends", "except = [\"/api/*\"]"],
        &[],
    );
}

#[test]
fn a_fixture_in_the_apps_directory_names_it() {
    let mut files = vite("export default { build: { outDir: resolve('x') } }").to_vec();
    let own =
        "[world.fixtures.mine]\nmatch = { url = \"http://x/*\" }\nresponse = { dir = \"other\" }\n";
    files.push(("spul.toml", own));
    let (text, _) = configured(&files);
    assert_eq!(text, own);
    // One that serves an app further down is that app's.
    let below = own.replace("other", "apps/b/dist");
    files.pop();
    files.push(("spul.toml", &below));
    files.push(("apps/b/package.json", "{}"));
    let (text, _) = configured(&files);
    assert!(text.contains("[world.fixtures.web]"), "{text}");
}

#[test]
fn two_sites_never_share_an_address() {
    let api = (
        "api/package.json",
        r#"{ "name": "web", "scripts": { "start": "NODE_ENV=production node server.js" }, "dependencies": { "express": "5" } }"#,
    );
    let page = r#"{ "dependencies": { "react": "19" }, "devDependencies": { "vite": "8" } }"#;
    let proxy = "export default { server: { proxy: { '/api': 'http://x' } } }";
    let files = [
        api,
        ("web/package.json", page),
        ("web/index.html", ""),
        ("web/vite.config.ts", proxy),
        ("admin/package.json", page),
        ("admin/index.html", ""),
        ("admin/vite.config.ts", proxy),
    ];
    says(
        &files,
        &["http://admin/*", "http://web-2/*", "[services.web]"],
        &["url = \"http://web/*\""],
    );
}

#[test]
fn a_next_app_starts_as_it_says_or_as_its_build_does() {
    let next = |start: &str| {
        format!(
            r#"{{ "name": "web", "scripts": {{ "start": "{start}" }}, "dependencies": {{ "next": "16" }} }}"#
        )
    };
    says(
        &[
            ("package.json", &next("node server.js")),
            ("app/page.tsx", ""),
        ],
        &["start = [\"node\", \"server.js\"]"],
        &[],
    );
    says(
        &[
            ("package.json", &next("tsx server.ts")),
            ("app/page.tsx", ""),
        ],
        &["# Its start script does something else"],
        &[],
    );
    says(
        &[
            ("pnpm-lock.yaml", ""),
            ("apps/web/package.json", &next("next start")),
            ("apps/web/next.config.mjs", "/** @type {import('next').NextConfig} */\nconst nextConfig = { output: \"standalone\", basePath: '/docs' };\n"),
        ],
        &[".next/standalone/apps/web/server.js", "Tests open http://web/docs."],
        &[],
    );
}

#[test]
fn what_a_build_reads_is_named_too() {
    let mut files = vite("").to_vec();
    files.push((".env.example", "VITE_API_URL=http://localhost:8000\n"));
    says(
        &files,
        &["asks for VITE_API_URL", "spul build"],
        &["localhost:8000"],
    );
}

#[test]
fn migrations_are_inputs_wherever_they_are() {
    let python = "[project]\nname = \"api\"\ndependencies = [\"fastapi[standard]\", \"asyncpg\", \"alembic\"]\n";
    let ini = "[alembic]\nscript_location = app/alembic\n";
    let mut files = vec![
        ("pyproject.toml", python),
        ("alembic.ini", ini),
        ("app/main.py", ""),
    ];
    says(&files, &["said to be in app/alembic"], &[]);
    files.push(("app/alembic/env.py", ""));
    says(
        &files,
        &["inputs = [\"alembic.ini\", \"app/alembic\", \"pyproject.toml\"]"],
        &[],
    );

    says(
        &[
            (
                "package.json",
                r#"{ "name": "api", "scripts": { "start": "node .", "migrate": "node scripts/migrate.js" }, "dependencies": { "express": "5", "pg": "8" } }"#,
            ),
            ("scripts/migrate.js", ""),
            ("db/migrations/1.sql", ""),
        ],
        &[
            "inputs = [\"db/migrations\", \"scripts\"]",
            "must name every file",
        ],
        &[],
    );
}

#[test]
fn an_orm_with_nothing_to_migrate_is_a_comment() {
    let app = |more: &str| {
        format!(
            r#"{{ "name": "a", "scripts": {{ "start": "node ." }}, "dependencies": {{ "express": "5", {more} }} }}"#
        )
    };
    says(
        &[
            ("package.json", &app(r#""pg": "8", "drizzle-kit": "1""#)),
            ("drizzle.config.ts", "export default { out: './drizzle' }"),
        ],
        &["nothing found says how its tables are made"],
        &["[databases."],
    );
    let prisma = app(r#""@prisma/client": "7", "prisma": "7""#);
    says(
        &[("package.json", &prisma)],
        &["whose schema is not in its directory"],
        &["[databases."],
    );
    says(
        &[
            ("package.json", &prisma),
            (
                "prisma/schema/base.prisma",
                "datasource db {\n  provider = \"postgresql\"\n}\n",
            ),
            ("prisma/migrations/1/migration.sql", ""),
        ],
        &["\"migrate\", \"deploy\"", "inputs = [\"prisma\"]"],
        &[],
    );
}

#[test]
fn every_angular_application_is_found() {
    let workspace = r#"{ "projects": {
        "shop": { "projectType": "application", "architect": {
          "build": { "builder": "@angular-devkit/build-angular:browser", "options": { "outputPath": "dist/shop" } },
          "serve": { "configurations": { "development": { "proxyConfig": "proxy.json" } } } } },
        "admin": { "projectType": "application", "architect": { "build": { "builder": "@angular/build:application" } } } } }"#;
    says(
        &[
            (
                "package.json",
                r#"{ "dependencies": { "@angular/core": "22" } }"#,
            ),
            ("angular.json", workspace),
            (
                "proxy.json",
                r#"[{ "context": ["/api", "/auth"], "target": "http://localhost:3000" }]"#,
            ),
        ],
        &[
            "dir = \"dist/shop\"",
            "dir = \"dist/admin/browser\"",
            "except = [\"/api/*\", \"/auth/*\"]",
        ],
        &[],
    );
}

#[test]
fn rails_has_no_databases_that_its_settings_only_look_like() {
    for (production, also) in [
        ("  <<: *default\n  variables:\n    statement_timeout: 5000\n", ""),
        (
            "  primary:\n    <<: *default\n  primary_replica:\n    <<: *default\n    replica: true\n  cable:\n    <<: *default\n",
            "also = { CABLE_DATABASE_URL = \"cable\" }",
        ),
    ] {
        let yml = format!("production:\n{production}");
        let (text, _) = configured(&[
            ("Gemfile", "gem \"rails\"\ngem \"pg\"\n"),
            ("bin/rails", ""),
            ("config/database.yml", &yml),
        ]);
        assert!(text.contains(also), "{text}");
        assert_eq!(text.contains("also ="), !also.is_empty(), "{text}");
    }
}

#[test]
fn django_and_fastapi_are_found_in_their_other_layouts() {
    let django = "[project]\nname = \"shop\"\ndependencies = [\"django\", \"gunicorn\"]\n";
    let manage = "os.environ.setdefault('DJANGO_SETTINGS_MODULE', 'shop.settings')\n";
    says(
        &[("pyproject.toml", django), ("src/manage.py", manage)],
        &["\"gunicorn\", \"--chdir\", \"src\", \"shop.wsgi\""],
        &[],
    );
    says(
        &[
            (
                "pyproject.toml",
                "[project]\nname = \"api\"\ndependencies = [\"fastapi[standard]\"]\n",
            ),
            ("src/main.py", ""),
        ],
        &["\"fastapi\", \"run\", \"src/main.py\""],
        &[],
    );
    for files in [
        [("requirements.txt", "Django==6.1\n"), ("manage.py", manage)],
        [
            (
                "pyproject.toml",
                "[tool.poetry]\nname = \"x\"\n[tool.poetry.dependencies]\ndjango = \"^6\"\n",
            ),
            ("manage.py", manage),
        ],
    ] {
        let (_dir, root) = repo(&files);
        let (code, said) = init(&root, &["--config"]);
        assert_eq!(code, 0, "{said}");
        assert!(
            said.contains("found Django in the root, but Spul builds Python from"),
            "{said}"
        );
        assert!(!root.join("spul.toml").exists());
    }
}

#[test]
fn a_nuxt_site_that_is_generated_is_a_directory() {
    says(
        &[
            (
                "package.json",
                r#"{ "name": "docs", "scripts": { "build": "nuxt generate" }, "dependencies": { "nuxt": "4" } }"#,
            ),
            ("nuxt.config.ts", ""),
        ],
        &["dir = \".output/public\", fallback = \"200.html\""],
        &["[services"],
    );
}

#[test]
fn a_slice_that_every_test_runs_is_not_replaced() {
    let old = "[world]\nslice = \"all\"\n[slices.all]\nservices = [\"x\"]\n";
    let files = [
        ("package.json", NEXT),
        ("app/page.tsx", ""),
        ("spul.toml", old),
    ];
    says(
        &files,
        &["runs the slice \"all\"", "add web to it"],
        &["[slices.web]"],
    );
}

#[test]
fn a_first_world_says_that_it_holds_requests() {
    let mut files = vite("").to_vec();
    says(&files, &["A test reaches only what is named here"], &[]);
    files.push(("spul.toml", "[world]\nseed = 1\n"));
    says(&files, &[], &["A test reaches only what is named here"]);
}

/// Such as the directory of a database that runs in a container.
#[cfg(unix)]
#[test]
fn a_directory_that_cannot_be_read_holds_no_app() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, root) = repo(&[
        ("package.json", NEXT),
        ("app/page.tsx", ""),
        ("pgdata/x", ""),
    ]);
    let closed = |mode| fs::set_permissions(root.join("pgdata"), fs::Permissions::from_mode(mode));
    closed(0o000).unwrap();
    let (code, said) = init(&root, &[]);
    closed(0o755).unwrap();
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("found Next.js"), "{said}");
}

#[test]
fn libraries_tests_and_what_is_installed_are_no_apps() {
    let (_dir, root) = repo(&[
        (
            "ui/package.json",
            r#"{ "name": "ui", "peerDependencies": { "react": "19" }, "devDependencies": { "vite": "8", "react": "19", "next": "16" } }"#,
        ),
        ("parts/package.json", NEXT),
        (
            "module/package.json",
            r#"{ "devDependencies": { "nuxt": "4" } }"#,
        ),
        (
            "lib/package.json",
            r#"{ "devDependencies": { "vite": "8", "react": "19" } }"#,
        ),
        ("lib/index.html", ""),
        (
            "lib/vite.config.ts",
            "export default { build: { lib: { entry: 'a.ts' } } }",
        ),
        ("node_modules/x/package.json", NEXT),
        ("tests/samples/x/package.json", NEXT),
        (
            "plugin/pyproject.toml",
            "[project]\nname = \"plugin\"\ndependencies = [\"django\"]\n",
        ),
        ("engine/Gemfile", "gem \"rails\"\n"),
    ]);
    let (code, said) = init(&root, &[]);
    assert_eq!(code, 0, "{said}");
    assert!(!said.contains("found"), "{said}");
}
