//! What each run's test last looked for and did not find, for the report of
//! its failure: the test's own runner hands on only the error's words.

use std::{collections::VecDeque, sync::Mutex};

use spul_daemon::promote::spoken;
use spul_protocol::protocol::{
    AssertResult, Candidate, Error, ErrorKind, ItemDetails, Locator, Outcome, Suggestion,
};

/// How many runs are remembered. One test run asks for its own as it ends.
const MOST: usize = 10_000;

/// A locator that did not find one element.
#[derive(Debug, Clone, PartialEq)]
struct Miss {
    /// What the error said.
    said: String,
    looked_for: Locator,
    matched: u64,
    candidates: Vec<Candidate>,
}

/// The last miss of each run.
#[derive(Debug, Default)]
pub(crate) struct Misses(Mutex<VecDeque<(String, Miss)>>);

impl Misses {
    /// Notes that a call of `run` failed, if for an element it did not find.
    /// `looked_for` are the locators the call had.
    pub(crate) fn error(&self, run: &str, looked_for: &[&Locator], error: &Error) {
        let matched = match error.data.kind {
            ErrorKind::NotFound => 0,
            ErrorKind::Ambiguous => error.data.candidates.len(),
            _ => return,
        };
        self.note(
            run,
            looked_for,
            &error.message,
            matched,
            &error.data.candidates,
        );
    }

    /// The same of a check that failed.
    pub(crate) fn check(&self, run: &str, looked_for: &[&Locator], result: &AssertResult) {
        let candidates = result.candidates.as_deref().unwrap_or_default();
        // A page can have nothing that is close.
        let missed = !candidates.is_empty() || result.detail.starts_with("nothing matches ");
        if result.outcome == Outcome::Fail && missed {
            self.note(run, looked_for, &result.detail, 0, candidates);
        }
    }

    fn note(
        &self,
        run: &str,
        looked_for: &[&Locator],
        said: &str,
        matched: usize,
        candidates: &[Candidate],
    ) {
        // The words name the one that missed, as a drag has two.
        let named = |l: &&&Locator| serde_json::to_string(l).is_ok_and(|json| said.contains(&json));
        let Some(looked_for) = looked_for.iter().find(named) else {
            return;
        };
        let miss = Miss {
            said: one_line(said),
            looked_for: (*looked_for).clone(),
            matched: matched as u64,
            candidates: candidates.to_vec(),
        };
        let mut all = self.0.lock().expect("misses lock");
        all.retain(|(of, _)| of != run);
        if all.len() >= MOST {
            all.pop_front();
        }
        all.push_back((run.to_owned(), miss));
    }

    /// Adds the miss of `run` to what is known of its test, when `reason`,
    /// why the test failed, is that miss: a test can look for something,
    /// carry on without it, and fail of something else.
    pub(crate) fn tell(&self, run: &str, reason: &str, details: &mut ItemDetails) {
        let miss = {
            let all = self.0.lock().expect("misses lock");
            let of_run = all.iter().find(|(of, _)| of == run);
            of_run.map(|(_, miss)| miss.clone())
        };
        let Some(miss) = miss.filter(|m| one_line(reason).contains(&m.said)) else {
            return;
        };
        let suggestions = miss.candidates.into_iter().map(|c| Suggestion {
            code: spoken(&c.locator),
            locator: c.locator,
        });
        details.looked_for = Some(miss.looked_for);
        details.matched = Some(miss.matched);
        details.candidates = Some(suggestions.collect()).filter(|c: &Vec<_>| !c.is_empty());
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn button(name: &str) -> Locator {
        Locator {
            role: Some("button".into()),
            name: Some(name.into()),
            ..Locator::default()
        }
    }

    fn missing(name: &str, near: &str) -> Error {
        let json = serde_json::to_string(&button(name)).unwrap();
        Error::new(ErrorKind::NotFound, format!("nothing matches {json}")).with_candidates(vec![
            Candidate {
                node: "n1".into(),
                locator: button(near),
            },
        ])
    }

    fn told(misses: &Misses, run: &str, reason: &str) -> ItemDetails {
        let mut details = ItemDetails::default();
        misses.tell(run, reason, &mut details);
        details
    }

    #[test]
    fn a_failure_has_what_its_run_looked_for_and_what_is_closest() {
        let misses = Misses::default();
        let error = missing("Pays", "Pay");
        misses.error("r1", &[&button("Cart"), &button("Pays")], &error);
        let details = told(&misses, "r1", &format!("SpulError: {}", error.message));
        assert_eq!(details.looked_for, Some(button("Pays")));
        assert_eq!(details.matched, Some(0));
        let candidates = details.candidates.unwrap();
        assert_eq!(candidates[0].locator, button("Pay"));
        assert_eq!(candidates[0].code.as_deref(), Some(r#"button("Pay")"#));
    }

    #[test]
    fn another_failure_or_run_has_none_of_it() {
        let misses = Misses::default();
        let error = missing("Pays", "Pay");
        misses.error("r1", &[&button("Pays")], &error);
        let none = ItemDetails::default();
        assert_eq!(told(&misses, "r1", "expected 1, got 2"), none);
        assert_eq!(told(&misses, "r2", &error.message), none);
        // Only the last one of a run.
        misses.error("r1", &[&button("Buys")], &missing("Buys", "Buy"));
        assert_eq!(told(&misses, "r1", &error.message), none);
    }

    #[test]
    fn a_failed_check_and_an_ambiguous_locator_count_too() {
        let misses = Misses::default();
        let json = serde_json::to_string(&button("Pays")).unwrap();
        let candidates = missing("Pays", "Pay").data.candidates;
        let result = AssertResult {
            outcome: Outcome::Fail,
            detail: format!("nothing matches {json}"),
            events: None,
            error_code: None,
            candidates: Some(candidates.clone()),
        };
        misses.check("r1", &[&button("Pays")], &result);
        assert_eq!(told(&misses, "r1", &result.detail).matched, Some(0));
        let two = Error::new(ErrorKind::Ambiguous, format!("{json} matches 2 nodes"))
            .with_candidates([candidates.clone(), candidates].concat());
        misses.error("r1", &[&button("Pays")], &two);
        assert_eq!(told(&misses, "r1", &two.message).matched, Some(2));
    }
}
