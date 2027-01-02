//! Turns on the ports that services have of their own (`spec/services.md`,
//! "The port a service listens on"): one session at a time runs a service
//! whose table has a port, and the others wait for theirs.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use spul_protocol::tool::{ToolError, ToolResult};
use tokio::{
    sync::OwnedMutexGuard,
    time::{timeout_at, Instant},
};

use crate::plan::Planned;

/// How long one session can have a port that another waits for. One that has
/// it longer was left behind, as by a test that crashed. However long the line
/// is, each that moves on starts this again.
const LONGEST: Duration = Duration::from_secs(240);

/// Who has each port, and who waits for it. Clones share it.
#[derive(Debug, Clone, Default)]
pub struct Turns(Arc<Mutex<BTreeMap<u16, Port>>>);

#[derive(Debug, Default)]
struct Port {
    turn: Arc<tokio::sync::Mutex<()>>,
    /// The tests of the session that has it, then of those that wait.
    tests: Vec<Option<String>>,
    /// Since when the one that has it does.
    since: Option<Instant>,
}

/// A port that is a session's until this is dropped.
#[derive(Debug)]
pub struct Turn {
    // First, so that the next one has it once this one is off the list.
    _place: Place,
    _port: OwnedMutexGuard<()>,
}

/// A session's place on the list of a port.
#[derive(Debug)]
struct Place {
    turns: Turns,
    port: u16,
    test: Option<String>,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut ports = self.turns.lock();
        if let Some(port) = ports.get_mut(&self.port) {
            if let Some(at) = port.tests.iter().position(|test| *test == self.test) {
                port.tests.remove(at);
            }
        }
    }
}

fn refused(number: u16, service: &str, why: &str) -> ToolError {
    ToolError::Internal(format!(
        "service {service} listens on port {number} alone, {why}, or take the port out of \
         [services.{service}] if the app can listen on the one that PORT names: each session \
         then has its own"
    ))
}

impl Turns {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<u16, Port>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Waits until no other session runs a service on a port that one of
    /// `planned` has of its own. `test` is the session's. Another session of
    /// the same one would wait for itself, which is a tool error.
    pub async fn take(&self, planned: &[Planned], test: Option<&str>) -> ToolResult<Vec<Turn>> {
        let own = planned.iter();
        let own = own.filter_map(|p| Some((p.service.port?, p.name.as_str())));
        // In order of their ports, so that no two sessions each wait for what
        // the other has.
        let own: BTreeMap<u16, &str> = own.collect();
        let mut taken = Vec::new();
        if let Some(test) = test {
            self.must_not_wait_while_holding(&own, test)?;
        }
        for (port, service) in own {
            taken.push(self.take_one(port, service, test, LONGEST).await?);
        }
        Ok(taken)
    }

    /// Refuses a second session of `test` that would wait for a port while
    /// the first has another: the one it waits for can be waiting for that.
    fn must_not_wait_while_holding(&self, own: &BTreeMap<u16, &str>, test: &str) -> ToolResult<()> {
        let ports = self.lock();
        let is_its = |port: &Port| port.tests.iter().flatten().any(|t| t == test);
        let Some(has) = ports.iter().find(|(_, port)| is_its(port)).map(|(n, _)| *n) else {
            return Ok(());
        };
        let busy = |number: &u16| ports.get(number).is_some_and(|p| !p.tests.is_empty());
        // One of its own says so more plainly where it is taken.
        let others = |number: &u16| ports.get(number).is_some_and(|p| !is_its(p));
        match own.iter().find(|(n, _)| busy(n) && others(n)) {
            None => Ok(()),
            Some((number, service)) => Err(refused(
                *number,
                service,
                &format!(
                    "which the session of another test has, and this test has port {has}: both \
                     could wait for each other, so end its first session first"
                ),
            )),
        }
    }

    async fn take_one(
        &self,
        number: u16,
        service: &str,
        test: Option<&str>,
        longest: Duration,
    ) -> ToolResult<Turn> {
        let test = test.map(str::to_owned);
        let refused = |why: String| refused(number, service, &why);
        let (turn, place) = {
            let mut ports = self.lock();
            let port = ports.entry(number).or_default();
            if port.tests.contains(&test) {
                let whose = match &test {
                    Some(_) => "the same test",
                    None => "no test",
                };
                return Err(refused(format!(
                    "which another session of {whose} has: end that one first"
                )));
            }
            port.tests.push(test.clone());
            let turns = self.clone();
            let port_of = Place {
                turns,
                port: number,
                test,
            };
            (port.turn.clone(), port_of)
        };
        let mut turn = std::pin::pin!(turn.lock_owned());
        let asked = Instant::now();
        loop {
            // Between two that have it, nobody does for a moment.
            let since = self.lock().get(&number).and_then(|p| p.since);
            let until = since.map_or(asked, |since| since.max(asked)) + longest;
            if let Ok(port) = timeout_at(until, turn.as_mut()).await {
                if let Some(port) = self.lock().get_mut(&number) {
                    port.since = Some(Instant::now());
                }
                return Ok(Turn {
                    _place: place,
                    _port: port,
                });
            }
            let holder = {
                let ports = self.lock();
                let port = ports.get(&number);
                if port.and_then(|p| p.since) != since {
                    continue;
                }
                port.and_then(|p| p.tests.first().cloned())
            };
            let whose = match holder.flatten() {
                Some(test) => format!("the session of {test}"),
                None => "another session".into(),
            };
            let after = longest.as_secs();
            return Err(refused(format!(
                "which {whose} still has after {after} s: end that one"
            )));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each of four has the port for most of the limit, which the last then
    /// waits for three times.
    #[tokio::test(start_paused = true)]
    async fn a_line_that_moves_is_not_given_up_on() {
        let turns = Turns::default();
        let limit = Duration::from_secs(10);
        let all = ["one", "two", "three", "four"].map(|test| {
            let turns = turns.clone();
            tokio::spawn(async move {
                let turn = turns.take_one(4001, "shop", Some(test), limit).await?;
                tokio::time::sleep(limit * 9 / 10).await;
                drop(turn);
                ToolResult::Ok(())
            })
        });
        for one in all {
            one.await.unwrap().unwrap();
        }
    }

    #[tokio::test]
    async fn a_test_that_has_a_port_does_not_wait_for_another() {
        let turns = Turns::default();
        let asked = |port, service: &'static str| BTreeMap::from([(port, service)]);
        let one = turns.take_one(4001, "shop", Some("one"), LONGEST).await;
        turns
            .must_not_wait_while_holding(&asked(4002, "pay"), "one")
            .unwrap();
        let two = turns.take_one(4002, "pay", Some("two"), LONGEST).await;
        for (test, asks, has) in [("one", (4002, "pay"), 4001), ("two", (4001, "shop"), 4002)] {
            let refused = turns.must_not_wait_while_holding(&asked(asks.0, asks.1), test);
            let why = refused.unwrap_err().to_string();
            assert!(why.contains(&format!("this test has port {has}")), "{why}");
        }
        turns
            .must_not_wait_while_holding(&asked(4001, "shop"), "three")
            .unwrap();
        drop((one, two));
    }

    #[tokio::test]
    async fn a_port_goes_from_one_to_the_next_and_not_to_one_that_gave_up() {
        let turns = Turns::default();
        let soon = Duration::from_millis(50);
        let take = |test: &'static str, longest| {
            let turns = turns.clone();
            async move { turns.take_one(4001, "shop", Some(test), longest).await }
        };
        let first = take("one", soon).await.unwrap();
        let late = take("two", soon).await.unwrap_err().to_string();
        assert!(late.contains("the session of one still has"), "{late}");
        assert!(late.contains("[services.shop]"), "{late}");
        // It is off the list, so it can ask again.
        let second = tokio::spawn(take("two", LONGEST));
        tokio::task::yield_now().await;
        let same = take("two", soon).await.unwrap_err().to_string();
        assert!(same.contains("another session of the same test"), "{same}");
        drop(first);
        drop(second.await.unwrap().unwrap());
        assert!(turns.lock()[&4001].tests.is_empty());
        take("one", soon).await.unwrap();
    }
}
