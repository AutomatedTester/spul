//! `spul gaps`: what a change leaves untested, for people to read.

use std::io::Write;

use spul_protocol::protocol::{
    ErrorKind, GapFinding, GapList, GraphGapsParams, GraphGapsResult, Method,
};

use serde_json::Value;

use crate::client::{command_line, quote, Client, Failure};

/// How an app is to read where its services are, so that it can be changed.
const GUIDE: &str = "https://github.com/spul-dev/spul/blob/trunk/docs/adopting.md#service-addresses-come-from-the-environment";

/// Prints the lists that need no tests run and then, with `unverified`, the
/// one that does, on the same base. That one runs broken code, so it is
/// never looked for unasked.
pub async fn gaps(
    client: &mut Client,
    params: GraphGapsParams,
    unverified: bool,
    daemon: Option<&str>,
) -> Result<u8, Failure> {
    let first = [GapList::Run, GapList::Unexercised, GapList::Blocked];
    let result = ask(client, &params, &first).await?;
    print!("{}", report(&result, &names(&first), daemon));
    if !unverified {
        println!(
            "\nunverified: not looked for; --unverified breaks changed code in a copy and runs \
             its tests to find out"
        );
        return Ok(0);
    }
    // The rest can take minutes: show what is known first.
    let _ = std::io::stdout().flush();
    let from = match daemon {
        Some(_) => "the environment the daemon was started with, not this command's",
        None => "this command's environment",
    };
    eprintln!(
        "\nspul: breaking changed code to see which tests notice. They run with {from}, and reach \
         the services it names. To use others: {GUIDE}"
    );
    let params = GraphGapsParams {
        base: Some(result.base),
        ..params
    };
    let last = [GapList::Unverified];
    match ask(client, &params, &last).await {
        Ok(result) => print!("{}", lists(&result, &names(&last), daemon)),
        Err(Failure::Rpc(e)) if e.data.kind == ErrorKind::NotImplemented => {
            println!("\nunverified: not worked out");
        }
        Err(e) => return Err(e),
    }
    // Gaps are a report, not a verdict: finding some is no failure.
    Ok(0)
}

async fn ask(
    client: &mut Client,
    params: &GraphGapsParams,
    lists: &[GapList],
) -> Result<GraphGapsResult, Failure> {
    let params = GraphGapsParams {
        lists: Some(lists.to_vec()),
        ..params.clone()
    };
    let params = serde_json::to_value(&params).expect("params always serialize");
    let value = client.call(Method::GraphGaps, params).await?;
    serde_json::from_value(value)
        .map_err(|e| Failure::Transport(format!("daemon sent unreadable gaps: {e}")))
}

fn names(lists: &[GapList]) -> Value {
    serde_json::to_value(lists).expect("list names always serialize")
}

/// Each list with its findings, and under each the commands that act on it,
/// on `daemon` if the gaps came from one that outlives this command.
/// `asked` is the `lists` param: null, or the names of the lists asked for.
pub fn report(result: &GraphGapsResult, asked: &Value, daemon: Option<&str>) -> String {
    let base = result.base.get(..12).unwrap_or(&result.base);
    format!("changes since {base}\n{}", lists(result, asked, daemon))
}

fn lists(result: &GraphGapsResult, asked: &Value, daemon: Option<&str>) -> String {
    let on = daemon.map_or(String::new(), |url| format!(" --daemon {}", quote(url)));
    // The daemon empties the lists after the one it cuts.
    let cut = !result.handles.is_empty();
    let mut text = String::new();
    let lists: [(&str, &str, &Option<Vec<GapFinding>>); 4] = [
        ("run", "tests the change reaches", &result.run),
        (
            "unexercised",
            "new elements no test acts on",
            &result.unexercised,
        ),
        (
            "unverified",
            "changed code no test would notice breaking",
            &result.unverified,
        ),
        (
            "blocked",
            "tests an earlier failure kept from running",
            &result.blocked,
        ),
    ];
    for (name, about, found) in lists {
        if asked
            .as_array()
            .is_some_and(|a| a.iter().all(|l| l != name))
        {
            continue;
        }
        let Some(found) = found else {
            text += &format!("\n{name}: not worked out\n");
            continue;
        };
        if found.is_empty() {
            let none = if cut {
                "none shown, as the reply was cut"
            } else {
                "none"
            };
            text += &format!("\n{name}: {none}\n");
            continue;
        }
        text += &format!("\n{name}: {about}\n");
        for finding in found {
            text += &format!("  {}\n", finding.line);
            for next in &finding.next {
                let command = command_line(next.method, next.params.as_ref());
                text += &format!("    {command}{on}");
                if let Some(why) = &next.why {
                    text += &format!("  # {why}");
                }
                text.push('\n');
            }
        }
    }
    if cut {
        text += "\nThe reply was cut to fit. For all of it, ask again with a larger --max-bytes.\n";
    }
    text
}
