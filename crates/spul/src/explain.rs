//! `spul explain <code>`: what an error's code means, from `docs/errors`.
//! The pages are compiled in, so it needs no network and no checkout.

use spul_protocol::codes::ErrorCode;

use crate::BAD_REQUEST;

/// The page of `code`.
fn page(code: ErrorCode) -> &'static str {
    macro_rules! page {
        ($file:literal) => {
            include_str!(concat!("../../../docs/errors/", $file, ".md"))
        };
    }
    match code {
        ErrorCode::NoBrowser => page!("no-browser"),
        ErrorCode::NoProbe => page!("no-probe"),
        ErrorCode::NoTests => page!("no-tests"),
        ErrorCode::MissingFixture => page!("missing-fixture"),
        ErrorCode::NoDaemon => page!("no-daemon"),
        ErrorCode::NoBaseline => page!("no-baseline"),
        ErrorCode::ElementNotFound => page!("element-not-found"),
        ErrorCode::RequestNotAnswered => page!("request-not-answered"),
    }
}

/// Each code with what its page's title says it means.
fn listing() -> String {
    ErrorCode::ALL
        .into_iter()
        .map(|code| {
            let title = page(code).lines().next().unwrap_or_default();
            let meaning = title.split_once(": ").map_or(title, |(_, m)| m);
            format!("  {:<21} {meaning}\n", code.as_str())
        })
        .collect()
}

/// Prints the page of `code`, or the list of codes when it is absent.
pub fn explain(code: Option<&str>) -> u8 {
    let Some(asked) = code else {
        print!(
            "Codes that `spul explain <code>` explains:\n\n{}",
            listing()
        );
        return 0;
    };
    match ErrorCode::of(asked) {
        Some(code) => {
            print!("{}", page(code).replace("\r\n", "\n"));
            0
        }
        None => {
            eprint!(
                "spul: no error has the code {asked:?}. The codes are:\n\n{}",
                listing()
            );
            BAD_REQUEST
        }
    }
}
