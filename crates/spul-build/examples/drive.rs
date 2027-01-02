//! Runs the build driver on a repo without the CLI.
//!
//! ```sh
//! cargo run -p spul-build --example drive -- graph|build|test [--all]|ci|watch [ROOT]
//! ```

use std::process::ExitCode;
use std::time::Duration;

use spul_build::driver::{Driver, Report, Watcher};
use spul_protocol::protocol::{BuildRunParams, Outcome, Selection, TestRunParams};

fn print(r: &Report) {
    for i in &r.items {
        match &i.reason {
            Some(why) => println!("{:?} {} ({why})", i.outcome, i.name),
            None => println!("{:?} {}", i.outcome, i.name),
        }
    }
    println!("{:?}: {} items", r.outcome, r.items.len());
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let positional: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let command = positional.first().map_or("test", |s| s.as_str());
    let root = positional.get(1).map_or(".", |s| s.as_str());
    let driver = Driver::for_repo(std::fs::canonicalize(root).expect("root exists"));

    let report = match command {
        "graph" => driver.graph().map(|g| {
            for n in g.nodes() {
                println!("{} {} <- {:?}", n.hash, n.id, n.deps);
            }
            None
        }),
        "build" => driver.build(&BuildRunParams::default()).map(Some),
        "test" => driver
            .test(&TestRunParams {
                selection: if flag("--all") {
                    Selection::All
                } else {
                    Selection::Affected
                },
                filter: None,
                ..Default::default()
            })
            .map(Some),
        "ci" => driver.ci().map(Some),
        "watch" => {
            Watcher::new(&driver).run(Duration::from_millis(500), |step| {
                match step {
                    Ok(s) => {
                        println!("changed: {:?}", s.changed);
                        print(&s.test);
                    }
                    Err(e) => eprintln!("tool error: {e}"),
                }
                true
            });
            Ok(None)
        }
        other => {
            eprintln!("unknown command {other}");
            return ExitCode::from(2);
        }
    };
    match report {
        Ok(Some(r)) => {
            print(&r);
            match r.outcome {
                Outcome::Pass => ExitCode::SUCCESS,
                Outcome::Fail => ExitCode::from(1),
                Outcome::ToolError => ExitCode::from(3),
            }
        }
        Ok(None) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tool error: {e}");
            ExitCode::from(3)
        }
    }
}
