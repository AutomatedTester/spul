//! Planning a slice, the environment each service gets, probe tokens, and
//! starting real processes until they are ready.

use std::collections::BTreeMap;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde_json::json;
use spul_protocol::services::ServicesConfig;
use spul_service::{
    env_name, plan, start, start_worker, DatabaseUrl, Environment, Member, ProbeLoad, TokenKey,
};

fn config(json: &str) -> ServicesConfig {
    serde_json::from_str(json).expect("a valid ServicesConfig")
}

fn checkout() -> ServicesConfig {
    config(
        r#"{
          "services": {
            "cart": { "start": ["node", "src/server.js"], "dir": "examples/checkout/cart", "runtime": "node",
                      "port": 4001, "database": "checkout", "env": { "LOG": "1" } },
            "pricing": { "start": ["python", "-m", "pricing"], "runtime": "python", "port": 4002, "ready": "/healthz" },
            "legacy-billing": { "start": ["./billing"], "runtime": "other", "port": 4003 }
          },
          "slices": { "checkout": { "services": ["pricing", "cart"] } },
          "databases": { "checkout": { "engine": "postgres", "migrations": "db" } }
        }"#,
    )
}

#[test]
fn a_slice_plans_its_services_in_order_with_their_directories() {
    let planned = plan(&checkout(), Some("checkout"), Path::new("/repo")).unwrap();
    let names: Vec<_> = planned.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["pricing", "cart"]);
    assert_eq!(planned[0].dir, PathBuf::from("/repo"));
    assert_eq!(
        planned[1].dir,
        PathBuf::from("/repo/examples/checkout/cart")
    );
    let all = plan(&checkout(), None, Path::new("/repo")).unwrap();
    assert_eq!(all.len(), 3);
}

#[test]
fn naming_what_is_not_declared_is_a_tool_error() {
    let e = plan(&checkout(), Some("nope"), Path::new("/")).unwrap_err();
    assert!(format!("{e:?}").contains("no slice called nope"), "{e:?}");
    let mut c = checkout();
    c.slices
        .as_mut()
        .unwrap()
        .get_mut("checkout")
        .unwrap()
        .services
        .push("ghost".into());
    let e = plan(&c, None, Path::new("/")).unwrap_err();
    assert!(format!("{e:?}").contains("ghost"), "{e:?}");
    let mut c = checkout();
    c.databases = None;
    let e = plan(&c, Some("checkout"), Path::new("/")).unwrap_err();
    assert!(format!("{e:?}").contains("database checkout"), "{e:?}");
}

#[test]
fn names_that_read_the_same_in_a_variable_are_a_tool_error() {
    let c = config(
        r#"{ "services": {
          "order-mail": { "start": ["a"], "runtime": "other", "port": 1 },
          "order_mail": { "start": ["b"], "runtime": "other", "port": 2 } } }"#,
    );
    let e = plan(&c, None, Path::new("/")).unwrap_err();
    assert!(
        format!("{e:?}").contains("SPUL_SERVICE_ORDER_MAIL_URL"),
        "{e:?}"
    );
    assert_eq!(env_name("order-mail"), "ORDER_MAIL");
}

#[test]
fn a_runtime_without_a_probe_cannot_ask_for_one() {
    let c = config(
        r#"{ "services": { "x": { "start": ["a"], "runtime": "other", "port": 1, "probe": true } } }"#,
    );
    assert!(plan(&c, None, Path::new("/")).is_err());
}

fn environment() -> Environment {
    let mut env = Environment {
        service_urls: [
            ("cart".to_string(), "http://127.0.0.1:9001".to_string()),
            ("pricing".to_string(), "http://127.0.0.1:9002".to_string()),
            (
                "legacy-billing".to_string(),
                "http://127.0.0.1:9003".to_string(),
            ),
        ]
        .into(),
        databases: [(
            "checkout".to_string(),
            [(
                "DATABASE_URL".to_string(),
                "postgres://127.0.0.1/checkout".to_string(),
            )]
            .into(),
        )]
        .into(),
        database_urls: [(
            "checkout".to_string(),
            DatabaseUrl::usual("postgres://ada%40home@127.0.0.1:5433/checkout".into()),
        )]
        .into(),
        outside: [
            ("HTTPS_PROXY", "http://127.0.0.1:9009"),
            ("SSL_CERT_FILE", "/tmp/certificates.pem"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
        .into(),
        probe: None,
        inherited: [
            (
                "NODE_OPTIONS".to_string(),
                "--max-old-space-size=512".to_string(),
            ),
            ("PYTHONPATH".to_string(), "/site".to_string()),
            ("RUBYLIB".to_string(), "/more".to_string()),
            ("RUBYOPT".to_string(), "-W0".to_string()),
        ]
        .into(),
    };
    env = env.with_probe(
        ProbeLoad {
            url: "ws://127.0.0.1:7777/probe".into(),
            node: PathBuf::from("/spul/probe/node/dist/probe.js"),
            python: PathBuf::from("/spul/probe/python/src"),
            ruby: PathBuf::from("/spul/probe/ruby/lib"),
        },
        TokenKey::from_bytes([7; 32]),
        "s1",
    );
    env
}

#[test]
fn a_node_service_gets_its_variables_and_the_probe_through_node_options() {
    let planned = plan(&checkout(), None, Path::new("/repo")).unwrap();
    let cart = planned.iter().find(|p| p.name == "cart").unwrap();
    let vars = environment().for_service(cart).unwrap();
    let key = TokenKey::from_bytes([7; 32]);
    let expected: BTreeMap<String, String> = [
        ("LOG", "1".to_string()),
        ("PORT", "4001".to_string()),
        ("DATABASE_URL", "postgres://127.0.0.1/checkout".to_string()),
        (
            "SPUL_SERVICE_PRICING_URL",
            "http://127.0.0.1:9002".to_string(),
        ),
        (
            "SPUL_SERVICE_LEGACY_BILLING_URL",
            "http://127.0.0.1:9003".to_string(),
        ),
        ("HTTPS_PROXY", "http://127.0.0.1:9009".to_string()),
        ("SSL_CERT_FILE", "/tmp/certificates.pem".to_string()),
        ("SPUL_PROBE_URL", "ws://127.0.0.1:7777/probe".to_string()),
        ("SPUL_PROBE_TOKEN", key.sign("s1", &Member::start("cart"))),
        ("SPUL_SERVICE", "cart".to_string()),
        (
            "NODE_OPTIONS",
            "--max-old-space-size=512 --import=file:///spul/probe/node/dist/probe.js".to_string(),
        ),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect();
    assert_eq!(vars, expected);
}

#[test]
fn a_python_service_gets_the_probe_first_on_pythonpath() {
    let planned = plan(&checkout(), None, Path::new("/repo")).unwrap();
    let pricing = planned.iter().find(|p| p.name == "pricing").unwrap();
    let vars = environment().for_service(pricing).unwrap();
    assert_eq!(
        vars["PYTHONPATH"],
        format!(
            "/spul/probe/python/src{}/site",
            if cfg!(windows) { ';' } else { ':' }
        )
    );
    assert_eq!(vars["SPUL_SERVICE"], "pricing");
    assert!(!vars.contains_key("DATABASE_URL"));
    assert!(
        !vars.contains_key("SPUL_SERVICE_PRICING_URL"),
        "no URL for itself"
    );
}

#[test]
fn a_ruby_service_gets_the_probe_first_on_rubylib_and_required_last() {
    let c = config(
        r#"{ "services": { "shop": { "start": ["bin/rails", "server"], "runtime": "ruby", "port": 4014 } } }"#,
    );
    let planned = plan(&c, None, Path::new("/repo")).unwrap();
    let mut env = environment();
    let vars = env.for_service(&planned[0]).unwrap();
    let separator = if cfg!(windows) { ';' } else { ':' };
    assert_eq!(
        vars["RUBYLIB"],
        format!("/spul/probe/ruby/lib{separator}/more")
    );
    assert_eq!(vars["RUBYOPT"], "-W0 -rspul_probe");
    assert_eq!(vars["SPUL_SERVICE"], "shop");

    // The service runs in a directory of its own.
    env.inherited.clear();
    env.probe.as_mut().unwrap().load.ruby = PathBuf::from("probe/ruby/lib");
    let vars = env.for_service(&planned[0]).unwrap();
    let here = std::env::current_dir().unwrap().join("probe/ruby/lib");
    assert_eq!(Path::new(&vars["RUBYLIB"]), here);
    assert_eq!(vars["RUBYOPT"], "-rspul_probe");
}

#[test]
fn a_service_without_a_probe_gets_no_probe_variables() {
    let planned = plan(&checkout(), None, Path::new("/repo")).unwrap();
    let legacy = planned.iter().find(|p| p.name == "legacy-billing").unwrap();
    let vars = environment().for_service(legacy).unwrap();
    for name in [
        "SPUL_PROBE_URL",
        "SPUL_PROBE_TOKEN",
        "SPUL_SERVICE",
        "NODE_OPTIONS",
        "PYTHONPATH",
        "RUBYLIB",
        "RUBYOPT",
    ] {
        assert!(!vars.contains_key(name), "{name}");
    }
    assert_eq!(vars["PORT"], "4003");
}

#[test]
fn a_worker_gets_its_services_variables_but_the_port_and_a_token_of_its_own() {
    let mut config = checkout();
    let cart = config.services.as_mut().unwrap().get_mut("cart").unwrap();
    cart.workers = Some(vec![vec!["node".into(), "src/worker.js".into()]; 2]);
    let planned = plan(&config, None, Path::new("/repo")).unwrap();
    let cart = planned.iter().find(|p| p.name == "cart").unwrap();
    let environment = environment();
    let key = TokenKey::from_bytes([7; 32]);
    let mut tokens = vec![key.sign("s1", &Member::start("cart"))];
    for worker in 0..2 {
        let mut expected = environment.for_service(cart).unwrap();
        expected.remove("PORT");
        let token = key.sign("s1", &Member::worker("cart", worker));
        expected.insert("SPUL_PROBE_TOKEN".into(), token.clone());
        assert_eq!(environment.for_worker(cart, worker).unwrap(), expected);
        assert!(!tokens.contains(&token));
        tokens.push(token);
    }
}

/// The checkout with this variable in the cart's `env`.
fn cart_with(var: &str, value: &str) -> ServicesConfig {
    let mut config = checkout();
    let cart = config.services.as_mut().unwrap().get_mut("cart").unwrap();
    let env = cart.env.get_or_insert_with(BTreeMap::new);
    env.insert(var.into(), value.into());
    config
}

#[test]
fn an_app_has_its_own_names_for_where_its_database_and_services_are() {
    let given = |value: &str| {
        let config = cart_with("OWN", value);
        let planned = plan(&config, Some("checkout"), Path::new("/repo")).unwrap();
        let cart = planned.iter().find(|p| p.name == "cart").unwrap();
        let vars = environment().for_service(cart).unwrap();
        assert!(vars.contains_key("DATABASE_URL"));
        vars["OWN"].clone()
    };
    for (value, want) in [
        ("${services.pricing.url}/v1", "http://127.0.0.1:9002/v1"),
        (
            "${services.pricing.host}:${services.pricing.port}",
            "127.0.0.1:9002",
        ),
        (
            "jdbc:${databases.checkout.host}:${databases.checkout.port}/${databases.checkout.name}",
            "jdbc:127.0.0.1:5433/checkout",
        ),
        ("${databases.checkout.user}", "ada@home"),
        (
            "${databases.checkout.url}",
            "postgres://ada%40home@127.0.0.1:5433/checkout",
        ),
        ("${HOME} ${services} $${x}", "${HOME} ${services} $${x}"),
        (
            "http://localhost:${port}/${portal}?${port}",
            "http://localhost:4001/${portal}?4001",
        ),
    ] {
        assert_eq!(given(value), want);
    }
}

#[test]
fn the_parts_of_a_database_s_url_are_there_in_whatever_form_it_gives_it() {
    let config = cart_with(
        "OWN",
        "${databases.checkout.host} ${databases.checkout.url}",
    );
    let planned = plan(&config, None, Path::new("/repo")).unwrap();
    let cart = planned.iter().find(|p| p.name == "cart").unwrap();
    let mut environment = environment();
    let form = "jdbc:mysql://127.0.0.1:3307/checkout?user=spul";
    let url = DatabaseUrl {
        given: form.into(),
        usual: "mysql://spul@127.0.0.1:3307/checkout".into(),
    };
    environment.database_urls.insert("checkout".into(), url);
    let vars = environment.for_service(cart).unwrap();
    assert_eq!(vars["OWN"], format!("127.0.0.1 {form}"));
}

#[test]
fn a_reference_to_what_is_not_there_is_a_tool_error() {
    let refused = |value: &str| {
        let config = cart_with("OWN", value);
        plan(&config, None, Path::new("/repo"))
            .unwrap_err()
            .to_string()
    };
    for (value, why) in [
        ("${services.prices.url}", "no service called prices"),
        ("${services.cart.url}", "itself"),
        ("${services.pricing.name}", "url, host or port"),
        ("${databases.orders.url}", "does not name"),
        (
            "${databases.checkout.hots}",
            "url, host, port, user, password or name",
        ),
        (
            "${databases.checkout}",
            "url, host, port, user, password or name",
        ),
        ("${databases.checkout.url", "no closing }"),
    ] {
        let said = refused(value);
        assert!(said.contains("cart") && said.contains("OWN"), "{said}");
        assert!(said.contains(why), "{value}: {said}");
    }
    let config = cart_with("OWN", "${databases.checkout.password}");
    let planned = plan(&config, None, Path::new("/repo")).unwrap();
    let cart = planned.iter().find(|p| p.name == "cart").unwrap();
    let said = environment().for_service(cart).unwrap_err().to_string();
    assert!(said.contains("has no password"), "{said}");
}

#[test]
fn a_migrate_command_has_a_reference_to_its_own_database_only() {
    let with = |value: &str| {
        let env = json!({ "JDBC_URL": value });
        let migrate = json!({"command": ["m"], "inputs": ["db"], "env": env});
        let config = json!({
            "services": {"shop": {"start": ["s"], "runtime": "other", "port": 1}},
            "databases": {
                "shop": {"engine": "postgres", "migrate": migrate},
                "other": {"engine": "postgres", "migrations": "db"},
            },
        });
        let config = serde_json::from_value(config).unwrap();
        plan(&config, None, Path::new("/")).map_err(|e| e.to_string())
    };
    assert!(with("jdbc:${databases.shop.host}").is_ok());
    for value in ["${databases.other.host}", "${services.shop.url}"] {
        let said = with(value).unwrap_err();
        assert!(said.contains("only to itself"), "{said}");
    }
}

#[test]
fn a_worker_without_a_command_is_a_tool_error() {
    let c = config(
        r#"{ "services": { "x": { "start": ["a"], "runtime": "other", "port": 1, "workers": [["b"], []] } } }"#,
    );
    let e = plan(&c, None, Path::new("/")).unwrap_err().to_string();
    assert!(e.contains("worker 2 of service x"), "{e}");
}

/// A service whose one worker runs `script`.
fn python_worker(script: &str) -> (tempfile::TempDir, spul_service::Planned) {
    // Only its worker is started, so nothing listens on the port.
    let (dir, mut planned) = python_service(1, None, SERVER);
    std::fs::write(dir.path().join("worker.py"), script).unwrap();
    planned.service.workers = Some(vec![vec!["python3".into(), "worker.py".into()]]);
    (dir, planned)
}

#[tokio::test]
async fn a_worker_runs_in_its_services_directory_until_it_is_stopped() {
    let script = "import os, time\nprint(os.environ['GREETING'], os.environ.get('PORT'), \
                  flush=True)\ntime.sleep(60)\n";
    let (_dir, planned) = python_worker(script);
    let vars = Environment::default().for_worker(&planned, 0).unwrap();
    let mut worker = start_worker(&planned, 0, &vars).unwrap();
    assert_eq!(worker.member, Member::worker("svc", 0));
    let said = async {
        while worker.output().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), said)
        .await
        .unwrap();
    assert!(worker.exited().is_none());
    assert_eq!(worker.stop_and_output().await, ["hi None"]);
}

#[tokio::test]
async fn a_worker_that_exited_says_what_it_wrote() {
    let (_dir, planned) = python_worker("raise SystemExit('no queue')\n");
    let vars = Environment::default().for_worker(&planned, 0).unwrap();
    let mut worker = start_worker(&planned, 0, &vars).unwrap();
    let why = async {
        loop {
            match worker.why_exited("before it was ready").await {
                Some(why) => break why.to_string(),
                None => tokio::time::sleep(Duration::from_millis(10)).await,
            }
        }
    };
    let why = tokio::time::timeout(Duration::from_secs(20), why)
        .await
        .unwrap();
    assert!(why.contains("worker 1 of service svc exited"), "{why}");
    assert!(why.contains("no queue"), "{why}");
}

#[tokio::test]
async fn a_worker_whose_program_is_not_there_is_a_tool_error() {
    let (_dir, mut planned) = python_worker("");
    planned.service.workers = Some(vec![vec!["./no-such-worker".into()]]);
    let e = start_worker(&planned, 0, &BTreeMap::new()).unwrap_err();
    let e = e.to_string();
    assert!(e.contains("cannot start worker 1 of service svc"), "{e}");
}

#[test]
fn a_service_gets_the_url_of_each_database_beside_its_own() {
    let planned = plan(&checkout(), None, Path::new("/repo")).unwrap();
    let cart = planned.iter().find(|p| p.name == "cart").unwrap();
    let mut env = environment();
    let urls = env.databases.get_mut("checkout").unwrap();
    urls.insert("QUEUE_URL".into(), "postgres://127.0.0.1/queue".into());
    let vars = env.for_service(cart).unwrap();
    assert_eq!(vars["QUEUE_URL"], "postgres://127.0.0.1/queue");
    assert_eq!(vars["DATABASE_URL"], "postgres://127.0.0.1/checkout");
}

#[test]
fn a_database_table_that_contradicts_itself_or_another_is_a_tool_error() {
    let migrate = r#""migrate": { "command": ["m"], "inputs": ["db"], "env": { "STAGE": "x" } }"#;
    for (databases, wanted) in [
        (
            r#""a": { "engine": "postgres" }"#.into(),
            "needs migrations or migrate",
        ),
        (
            format!(r#""a": {{ "engine": "postgres", "migrations": "db", {migrate} }}"#),
            "not both",
        ),
        (
            r#""a": { "engine": "postgres", "migrations": "db", "also": { "PORT": "b" } }"#.into(),
            "PORT",
        ),
        (
            format!(r#""a": {{ "engine": "postgres", {migrate}, "also": {{ "STAGE": "b" }} }}"#),
            "STAGE",
        ),
        (
            r#""a": { "engine": "postgres", "migrations": "db", "also": { "LOG": "b" } }"#.into(),
            "service x",
        ),
        (
            r#""a": { "engine": "postgres", "migrations": "db", "also": { "B": "b" } },
               "a_b": { "engine": "postgres", "migrations": "db" }"#
                .into(),
            "a_b",
        ),
        (migrate_env("DATABASE_URL"), "DATABASE_URL"),
        (migrate_env("SPUL_SERVICE"), "SPUL_SERVICE"),
    ] {
        let c = config(&format!(
            r#"{{ "services": {{ "x": {{ "start": ["a"], "runtime": "other", "port": 1,
                 "database": "a", "env": {{ "LOG": "1" }} }} }}, "databases": {{ {databases} }} }}"#
        ));
        let e = plan(&c, None, Path::new("/")).unwrap_err().to_string();
        assert!(e.contains(wanted), "{wanted}: {e}");
    }
}

#[test]
fn two_places_that_set_one_variable_are_a_tool_error_that_names_both() {
    let postgres = |more: &str| format!(r#"{{ "engine": "postgres", {more} }}"#);
    let files = postgres(r#""migrations": "db""#);
    let redis = |more: &str| format!(r#"{{ "engine": "redis" {more} }}"#);
    let named = |var: &str| redis(&format!(r#", "variable": "{var}""#));
    let command = r#""migrate": { "command": ["m"], "inputs": ["db"], "env": { "STAGE": "x" } }"#;
    for (a, b, wanted) in [
        (redis(""), redis(""), vec!["REDIS_URL", "a", "b"]),
        (files.clone(), files.clone(), vec!["DATABASE_URL", "a", "b"]),
        (named("QUEUE_URL"), named("QUEUE_URL"), vec!["QUEUE_URL"]),
        (
            postgres(r#""migrations": "db", "also": { "CACHE_URL": "cache" }"#),
            named("CACHE_URL"),
            vec!["CACHE_URL", "a", "b"],
        ),
        (redis(""), named("LOG"), vec!["LOG", "service x", "env"]),
        (
            postgres(&format!(r#"{command}, "variable": "STAGE""#)),
            redis(""),
            vec!["STAGE", "database a", "migrate"],
        ),
        (
            postgres(r#""variable": "SHOP_URL", "migrations": "db", "also": { "SHOP_URL": "b" }"#),
            redis(""),
            vec!["SHOP_URL", "database a", "its URL and also"],
        ),
    ] {
        let c = config(&format!(
            r#"{{ "services": {{ "x": {{ "start": ["a"], "runtime": "other", "port": 1,
                 "database": ["a", "b"], "env": {{ "LOG": "1" }} }} }},
                 "databases": {{ "a": {a}, "b": {b} }} }}"#
        ));
        let e = plan(&c, None, Path::new("/")).unwrap_err().to_string();
        assert!(
            wanted.iter().all(|word| e.contains(word)),
            "{wanted:?}: {e}"
        );
        assert!(e.contains("variable"), "{e}");
    }
    // Each in a variable of its own, and one that the service sets for itself.
    for (databases, own) in [
        (r#"["a", "b", "c"]"#, "LOG"),
        (r#""a""#, "REDIS_URL"),
        (r#""b""#, "CACHE_URL"),
    ] {
        let c = config(&format!(
            r#"{{ "services": {{ "x": {{ "start": ["a"], "runtime": "other", "port": 1,
                 "database": {databases}, "env": {{ "{own}": "1" }} }} }},
                 "databases": {{ "a": {files}, "b": {}, "c": {} }} }}"#,
            redis(""),
            named("CACHE_URL")
        ));
        plan(&c, None, Path::new("/")).unwrap();
    }
}

fn migrate_env(name: &str) -> String {
    format!(
        r#""a": {{ "engine": "postgres", "migrate": {{ "command": ["m"], "inputs": ["db"], "env": {{ "{name}": "x" }} }} }}"#
    )
}

#[test]
fn a_node_probe_is_loaded_by_its_url_whatever_its_path_holds() {
    let planned = plan(&checkout(), None, Path::new("/repo")).unwrap();
    let cart = planned.iter().find(|p| p.name == "cart").unwrap();
    let mut env = environment();
    env.inherited.clear();
    if let Some(probes) = env.probe.as_mut() {
        // Node.js would end a plain path at the `#`.
        probes.load.node = PathBuf::from("/my spul/c#/100%/probe.js");
    }
    assert_eq!(
        env.for_service(cart).unwrap()["NODE_OPTIONS"],
        "--import=file:///my%20spul/c%23/100%25/probe.js"
    );
}

/// What a probe is for here: to say that it was loaded.
#[tokio::test]
async fn node_loads_the_probe_from_any_directory() {
    let dir = tempfile::tempdir().unwrap();
    let odd = dir.path().join("c# 100%");
    std::fs::create_dir(&odd).unwrap();
    std::fs::write(odd.join("probe.mjs"), "console.log('probe loaded');").unwrap();
    std::fs::write(dir.path().join("app.js"), "process.exit(3);").unwrap();
    let c = config(&format!(
        r#"{{ "services": {{ "svc": {{ "start": ["node", "app.js"], "runtime": "node", "port": {} }} }} }}"#,
        free_port()
    ));
    let planned = plan(&c, None, dir.path()).unwrap().remove(0);
    let mut env = environment();
    env.inherited.clear();
    if let Some(probes) = env.probe.as_mut() {
        probes.load.node = odd.join("probe.mjs");
    }
    let vars = env.for_service(&planned).unwrap();
    let e = start(&planned, &vars, Duration::from_secs(20))
        .await
        .unwrap_err()
        .to_string();
    assert!(e.contains("exited") && e.contains("probe loaded"), "{e}");
}

#[test]
fn a_token_admits_only_its_session_and_service() {
    let key = TokenKey::from_bytes([1; 32]);
    let token = key.sign("s1", &Member::start("cart"));
    assert_eq!(token.len(), 64);
    assert!(key.verify(&token, "s1", &Member::start("cart")));
    assert!(!key.verify(&token, "s2", &Member::start("cart")));
    assert!(!key.verify(&token, "s1", &Member::start("pricing")));
    assert!(!TokenKey::from_bytes([2; 32]).verify(&token, "s1", &Member::start("cart")));
    assert!(!key.verify("", "s1", &Member::start("cart")));
    assert_ne!(
        TokenKey::generate().sign("s1", &Member::start("cart")),
        TokenKey::generate().sign("s1", &Member::start("cart"))
    );
}

#[test]
fn a_token_keeps_the_session_and_service_apart() {
    let key = TokenKey::from_bytes([0; 32]);
    assert_eq!(
        key.sign("s1", &Member::start("cart")),
        key.sign("s1", &Member::start("cart"))
    );
    assert_ne!(
        key.sign("s1", &Member::start("cart")),
        key.sign("s1\ncart", &Member::start(""))
    );
}

/// A port nothing listens on, from below the range the system hands out,
/// so that no connection takes it before the service does. Nor does another
/// test, each of which may be a process of its own: this one holds the port
/// 20,000 above it for as long as it runs.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    static HELD: Mutex<Vec<TcpListener>> = Mutex::new(Vec::new());
    let base = (std::process::id() % 500) as u16 * 20;
    loop {
        let port = 10_000 + (base + NEXT.fetch_add(1, Ordering::Relaxed)) % 10_000;
        let Ok(held) = TcpListener::bind(("127.0.0.1", port + 20_000)) else {
            continue;
        };
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            HELD.lock().unwrap().push(held);
            return port;
        }
    }
}

const SERVER: &str = r#"
import http.server, os, sys
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        self.send_response(200 if self.path == "/healthz" else 404)
        self.end_headers()
print("starting", os.environ.get("GREETING"), flush=True)
http.server.HTTPServer(("127.0.0.1", int(os.environ["PORT"])), H).serve_forever()
"#;

fn python_service(
    port: u16,
    ready: Option<&str>,
    script: &str,
) -> (tempfile::TempDir, spul_service::Planned) {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("server.py"), script).unwrap();
    let ready = ready
        .map(|r| format!(r#", "ready": "{r}""#))
        .unwrap_or_default();
    let c = config(&format!(
        r#"{{ "services": {{ "svc": {{ "start": ["python3", "server.py"], "runtime": "other", "port": {port}{ready},
             "env": {{ "GREETING": "hi" }} }} }} }}"#
    ));
    let planned = plan(&c, None, dir.path()).unwrap().remove(0);
    (dir, planned)
}

#[tokio::test]
async fn a_service_is_ready_when_its_ready_path_answers_2xx() {
    let port = free_port();
    let (_dir, planned) = python_service(port, Some("/healthz"), SERVER);
    let vars = Environment::default().for_service(&planned).unwrap();
    let running = start(&planned, &vars, Duration::from_secs(20))
        .await
        .unwrap();
    assert!(running.pid().is_some());
    assert_eq!(running.stop_and_output().await, ["starting hi"]);
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", port)).is_err(),
        "stopped"
    );
}

#[tokio::test]
async fn without_a_ready_path_a_service_is_ready_when_its_port_accepts() {
    let port = free_port();
    let (_dir, planned) = python_service(port, None, SERVER);
    let vars = Environment::default().for_service(&planned).unwrap();
    let running = start(&planned, &vars, Duration::from_secs(20))
        .await
        .unwrap();
    running.stop().await.unwrap();
}

#[tokio::test]
async fn a_service_that_exits_before_it_is_ready_is_a_tool_error_with_its_output() {
    let (_dir, planned) = python_service(
        free_port(),
        None,
        "import sys\nprint('no database', file=sys.stderr)\nsys.exit(3)\n",
    );
    let vars = Environment::default().for_service(&planned).unwrap();
    let e = start(&planned, &vars, Duration::from_secs(20))
        .await
        .unwrap_err();
    let text = format!("{e:?}");
    assert!(
        text.contains("exited") && text.contains("no database"),
        "{text}"
    );
}

#[tokio::test]
async fn a_service_not_ready_in_time_is_stopped_and_a_tool_error() {
    let port = free_port();
    let (_dir, planned) = python_service(port, Some("/missing"), SERVER);
    let vars = Environment::default().for_service(&planned).unwrap();
    let e = start(&planned, &vars, Duration::from_millis(1500))
        .await
        .unwrap_err();
    assert!(format!("{e:?}").contains("not ready"), "{e:?}");
}

#[tokio::test]
async fn a_program_that_cannot_start_is_a_tool_error() {
    let c = config(
        r#"{ "services": { "x": { "start": ["/no/such/program"], "runtime": "other", "port": 1 } } }"#,
    );
    let planned = plan(&c, None, Path::new("/")).unwrap().remove(0);
    let e = start(&planned, &BTreeMap::new(), Duration::from_secs(1))
        .await
        .unwrap_err();
    assert!(format!("{e:?}").contains("cannot start service x"), "{e:?}");
}

#[tokio::test]
async fn a_service_starts_with_the_python_of_its_own_environment() {
    let port = free_port();
    let (dir, mut planned) = python_service(port, Some("/healthz"), SERVER);
    let made = std::process::Command::new("python3")
        .args(["-m", "venv", "--without-pip", ".venv"])
        .current_dir(dir.path())
        .status()
        .unwrap();
    assert!(made.success());
    // As a spul.toml has it on every system. On Windows the environment
    // holds `Scripts/python.exe` instead.
    planned.service.start[0] = ".venv/bin/python".into();
    let vars = Environment::default().for_service(&planned).unwrap();
    let running = start(&planned, &vars, Duration::from_secs(20))
        .await
        .unwrap();
    running.stop().await.unwrap();
}

/// As npm's commands are on Windows: scripts, which are started by their
/// whole name only.
#[cfg(windows)]
#[tokio::test]
async fn a_service_starts_with_a_script_in_its_directory_or_on_its_path() {
    let dir = tempfile::tempdir().unwrap();
    let script = "@echo started by the script\r\n@exit 3\r\n";
    std::fs::write(dir.path().join("billing.cmd"), script).unwrap();
    for program in ["./billing", "billing"] {
        let c = config(&format!(
            r#"{{ "services": {{ "svc": {{ "start": ["{program}"], "runtime": "other", "port": {} }} }} }}"#,
            free_port()
        ));
        let planned = plan(&c, None, dir.path()).unwrap().remove(0);
        let mut vars = Environment::default().for_service(&planned).unwrap();
        if program == "billing" {
            vars.insert("PATH".into(), dir.path().to_string_lossy().into_owned());
        }
        let e = start(&planned, &vars, Duration::from_secs(20))
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("started by the script"), "{program}: {e}");
    }
}

#[test]
fn env_cannot_set_what_spul_sets() {
    // What the schema refuses, for a table that was never checked by it.
    let schema: serde_json::Value =
        serde_json::from_str(include_str!("../../../spec/services.schema.json")).unwrap();
    let names = &schema["$defs"]["EnvName"];
    let names = names["not"]["anyOf"][0]["enum"].as_array().unwrap();
    let names = names.iter().map(|n| n.as_str().unwrap());
    for name in names.chain(["SPUL_PROBE_TOKEN"]) {
        let c = config(&format!(
            r#"{{ "services": {{ "x": {{ "start": ["a"], "runtime": "other", "port": 1, "env": {{ "{name}": "v" }} }} }} }}"#
        ));
        let e = plan(&c, None, Path::new("/")).unwrap_err();
        assert!(format!("{e:?}").contains(name), "{name}: {e:?}");
    }
}

#[test]
fn a_name_must_be_one_a_variable_can_carry() {
    for name in ["Cart", "spul", "browser", "9lives"] {
        let c = config(&format!(
            r#"{{ "services": {{ "{name}": {{ "start": ["a"], "runtime": "other", "port": 1 }} }} }}"#
        ));
        assert!(plan(&c, None, Path::new("/")).is_err(), "{name}");
    }
    let c = config(
        r#"{ "services": { "x": { "start": ["a"], "runtime": "other", "port": 1, "ready": "/a b\r\n" } } }"#,
    );
    assert!(
        plan(&c, None, Path::new("/")).is_err(),
        "a ready path is one path"
    );
}

#[test]
fn a_database_without_a_url_is_a_tool_error() {
    let planned = plan(&checkout(), None, Path::new("/repo")).unwrap();
    let cart = planned.iter().find(|p| p.name == "cart").unwrap();
    let mut env = environment();
    env.databases.clear();
    let e = env.for_service(cart).unwrap_err();
    assert!(format!("{e:?}").contains("checkout"), "{e:?}");
}

#[tokio::test]
async fn a_port_already_taken_is_a_tool_error() {
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let (_dir, planned) = python_service(port, None, SERVER);
    let vars = Environment::default().for_service(&planned).unwrap();
    let e = start(&planned, &vars, Duration::from_secs(5))
        .await
        .unwrap_err();
    assert!(format!("{e:?}").contains("already"), "{e:?}");
}

/// The server, on `port` whatever it is told, as an app is that has its port
/// in its code.
fn deaf(port: u16) -> String {
    let server = SERVER.replace("int(os.environ[\"PORT\"])", &port.to_string());
    let says = "print('Local: \\x1b[36mhttp://localhost:\\x1b[1m{}\\x1b[22m/')";
    server.replacen(
        "print(",
        &format!("{}\nprint(", says.replace("{}", &port.to_string())),
        1,
    )
}

#[tokio::test]
async fn a_service_on_another_port_than_it_was_told_is_a_tool_error_that_names_both() {
    let (told, own) = (free_port(), free_port());
    let (_dir, mut planned) = python_service(told, None, &deaf(own));
    let vars = Environment::default().for_service(&planned).unwrap();
    let limit = Duration::from_secs(12);
    let began = std::time::Instant::now();
    let declared = start(&planned, &vars, limit).await.unwrap_err();
    let declared = declared.to_string();
    let why = format!("listens on port {own}, and its table has port = {told}");
    assert!(declared.contains(&why), "{declared}");

    // Long before it gives up on one that says nothing.
    assert!(began.elapsed() < limit, "{:?}", began.elapsed());

    // As one that Spul gave its port.
    planned.service.port = None;
    let given = start(&planned, &vars, limit).await.unwrap_err().to_string();
    let why = format!("listens on port {own}, not on {told}, which Spul gave it as PORT");
    assert!(given.contains(&why), "{given}");
    assert!(given.contains(&format!("port = {own}")), "{given}");

    // Another session of the same app has the port already.
    let _taken = TcpListener::bind(("127.0.0.1", own)).unwrap();
    let taken = start(&planned, &vars, limit).await.unwrap_err().to_string();
    assert!(taken.contains("exited"), "{taken}");
    assert!(taken.contains(&format!("port = {own}")), "{taken}");
}

#[tokio::test]
async fn a_port_of_something_else_that_a_slow_service_names_is_not_its_own() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let other = other.local_addr().unwrap().port();
    let queue = format!("redis://127.0.0.1:{other}/0");
    let says =
        format!("import time\nprint('queue at {queue}', flush=True)\ntime.sleep(4)\n{SERVER}");
    let (_dir, planned) = python_service(free_port(), None, &says);
    let mut vars = Environment::default().for_service(&planned).unwrap();
    vars.insert("QUEUE".into(), queue);
    let running = start(&planned, &vars, Duration::from_secs(12))
        .await
        .unwrap();
    running.stop().await.unwrap();
}

#[tokio::test]
async fn output_that_is_not_utf8_is_kept_and_the_service_keeps_writing() {
    let port = free_port();
    let script = format!(
        "import sys\nsys.stdout.buffer.write(b'bad \\xff byte\\n')\nsys.stdout.flush()\nprint('after', flush=True)\n{SERVER}"
    );
    let (_dir, planned) = python_service(port, Some("/healthz"), &script);
    let vars = Environment::default().for_service(&planned).unwrap();
    let running = start(&planned, &vars, Duration::from_secs(20))
        .await
        .unwrap();
    let out = running.stop_and_output().await;
    assert!(out.iter().any(|l| l == "after"), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("bad ")), "{out:?}");
}

#[tokio::test]
async fn spul_s_own_variables_do_not_reach_a_service() {
    let port = free_port();
    let script = format!("import os\nprint('db', os.environ.get('DATABASE_URL'), os.environ.get('SPUL_LEAK'), os.environ.get('OTEL_SDK_DISABLED'), flush=True)\n{SERVER}");
    let (_dir, planned) = python_service(port, Some("/healthz"), &script);
    let vars = Environment::default().for_service(&planned).unwrap();
    std::env::set_var("SPUL_LEAK", "yes");
    std::env::set_var("DATABASE_URL", "postgres://elsewhere");
    std::env::set_var("OTEL_SDK_DISABLED", "true");
    let running = start(&planned, &vars, Duration::from_secs(20))
        .await
        .unwrap();
    let out = running.stop_and_output().await;
    assert!(out.iter().any(|l| l == "db None None None"), "{out:?}");
}

#[tokio::test]
async fn stopping_a_service_stops_the_processes_it_started() {
    let port = free_port();
    // A wrapper, as npm start is: the server is its child.
    let wrapper = "import subprocess, sys\nsubprocess.call([sys.executable, 'child.py'])\n";
    let (dir, planned) = python_service(port, None, wrapper);
    std::fs::write(dir.path().join("child.py"), SERVER).unwrap();
    let vars = Environment::default().for_service(&planned).unwrap();
    let running = start(&planned, &vars, Duration::from_secs(20))
        .await
        .unwrap();
    running.stop().await.unwrap();
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", port)).is_err(),
        "the server stopped too"
    );
}

#[tokio::test]
async fn a_service_that_exits_while_it_runs_says_how() {
    let port = free_port();
    // It exits when it is asked for a page, so it is ready before that.
    let server = "import http.server, os\n\
        class Exits(http.server.BaseHTTPRequestHandler):\n    \
            def do_GET(self):\n        \
                os._exit(3)\n\
        http.server.HTTPServer(('127.0.0.1', int(os.environ['PORT'])), Exits).serve_forever()\n";
    let (_dir, planned) = python_service(port, None, server);
    let vars = Environment::default().for_service(&planned).unwrap();
    let mut running = start(&planned, &vars, Duration::from_secs(20))
        .await
        .unwrap();
    let mut asks = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    std::io::Write::write_all(&mut asks, b"GET / HTTP/1.0\r\n\r\n").unwrap();
    let exited = async {
        loop {
            match running.exited() {
                Some(status) => break status,
                None => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        }
    };
    let status = tokio::time::timeout(Duration::from_secs(20), exited).await;
    assert_eq!(status.unwrap().code(), Some(3));
    running.stop().await.unwrap();
}

#[tokio::test]
async fn a_poll_until_ready_carries_the_trace_that_marks_what_it_causes() {
    // Said before it answers: it may be stopped as soon as it has.
    let server = SERVER.replace(
        "        self.end_headers()",
        "        print(self.headers[\"traceparent\"], flush=True)\n        self.end_headers()",
    );
    let (_dir, planned) = python_service(free_port(), Some("/healthz"), &server);
    let vars = Environment::default().for_service(&planned).unwrap();
    let running = start(&planned, &vars, Duration::from_secs(20))
        .await
        .unwrap();
    let output = running.stop_and_output().await;
    let trace: Vec<&str> = output[1].split('-').collect();
    assert_eq!(trace[1], spul_service::run::READY_TRACE_ID, "{output:?}");
    assert_eq!((trace.len(), trace[1].len(), trace[2].len()), (4, 32, 16));
}

#[test]
fn a_redis_database_may_have_the_name_of_one_beside_another() {
    let c = config(
        r#"{ "services": { "x": { "start": ["a"], "runtime": "other", "port": 1,
             "database": ["shop", "shop_cache"] } },
             "databases": { "shop_cache": { "engine": "redis" },
                 "shop": { "engine": "postgres", "migrations": "db",
                           "also": { "CACHE_URL": "cache" } } } }"#,
    );
    plan(&c, None, Path::new("/")).unwrap();
}
