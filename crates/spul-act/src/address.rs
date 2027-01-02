//! Checks the page's address.

use spul_protocol::protocol::{
    AssertResult, AssertStateParams, Error, ErrorKind, Outcome, StateExpectation,
};

use crate::ActResult;

/// Checks the address `found` against the one that `params` asks for. In
/// that, `*` matches any run of characters, and one that starts with `/` is
/// compared with what comes after the origin.
pub fn assert_url(found: &str, params: &AssertStateParams) -> ActResult<AssertResult> {
    let alone = StateExpectation {
        url: params.expect.url.clone(),
        ..StateExpectation::default()
    };
    let Some(want) = params.expect.url.as_deref().filter(|url| !url.is_empty()) else {
        return Err(invalid("a check of the page's address needs a url"));
    };
    if params.locator.is_some() || params.expect != alone {
        return Err(invalid(
            "url is of the page, so it goes with no locator and no check of an element",
        ));
    }
    let compared = match want.starts_with('/') {
        true => after_origin(found),
        false => found,
    };
    let (outcome, detail) = match spul_world::glob::matches(want, compared) {
        true => (Outcome::Pass, format!("the page is at {found}")),
        false => (
            Outcome::Fail,
            format!("expected the page at {want}, but it is at {found}"),
        ),
    };
    Ok(AssertResult {
        outcome,
        detail,
        events: None,
        error_code: None,
        candidates: None,
    })
}

fn invalid(why: &str) -> Error {
    Error::new(ErrorKind::InvalidParams, why)
}

/// The path, query and fragment. An address with no origin, such as
/// `about:blank`, has none.
fn after_origin(url: &str) -> &str {
    let Some((_, rest)) = url.split_once("://") else {
        return "";
    };
    rest.find('/').map_or("", |at| &rest[at..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(found: &str, want: &str) -> bool {
        let params = AssertStateParams {
            session: "s".into(),
            locator: None,
            expect: StateExpectation {
                url: Some(want.into()),
                ..StateExpectation::default()
            },
        };
        assert_url(found, &params).unwrap().outcome == Outcome::Pass
    }

    #[test]
    fn a_path_is_compared_with_what_comes_after_the_origin() {
        let url = "https://shop.test:8443/a?next=https://b.test/c#d";
        for want in [
            "/a?next=https://b.test/c#d",
            "/a?*",
            "/*#d",
            "/*",
            "https://shop.test*",
        ] {
            assert!(at(url, want), "{want}");
        }
        for want in ["/a", "/c#d", "//shop.test*", "shop.test/a*", "/A*"] {
            assert!(!at(url, want), "{want}");
        }
    }

    #[test]
    fn a_page_with_no_origin_has_no_path() {
        assert!(at("about:blank", "about:blank"));
        assert!(!at("about:blank", "/*"));
        assert!(!at("data:text/html,a/b", "/b"));
    }
}
