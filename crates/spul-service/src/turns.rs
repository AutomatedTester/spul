//! Turns on the ports that services have of their own (`spec/services.md`,
//! "The port a service listens on"): one session at a time runs a service
//! whose table has a port, and the others wait for theirs.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use spul_protocol::tool::{ToolError, ToolResult};
use tokio::{sync::OwnedMutexGuard, time::timeout};

use crate::plan::Planned;

/// How long a session waits for a port. Its turn comes as soon as those before
/// it end, so one that takes this long was left behind, as by a test that
/// crashed. Before the five minutes after which Node.js gives up on an answer.
const LONGEST: Duration = Duration::from_secs(240);

/// Who has each port, and who waits for it. Clones share it.
#[derive(Debug, Clone, Default)]
pub struct Turns(Arc<Mutex<BTreeMap<u16, Port>>>);

#[derive(Debug, Default)]
struct Port {
    turn: Arc<tokio::sync::Mutex<()>>,
    /// The tests of the session that has it, then of those that wait.
    tests: Vec<Option<String>>,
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
        for (port, service) in own {
            taken.push(self.take_one(port, service, test, LONGEST).await?);
        }
        Ok(taken)
    }

    async fn take_one(
        &self,
        number: u16,
        service: &str,
        test: Option<&str>,
        longest: Duration,
    ) -> ToolResult<Turn> {
        let test = test.map(str::to_owned);
        let refused = |why: String| {
            ToolError::Internal(format!(
                "service {service} listens on port {number} alone, {why}, or take the port out \
                 of [services.{service}] if the app can listen on the one that PORT names: each \
                 session then has its own"
            ))
        };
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
        match timeout(longest, turn.lock_owned()).await {
            Ok(port) => Ok(Turn {
                _place: place,
                _port: port,
            }),
            Err(_) => {
                let holder = self
                    .lock()
                    .get(&number)
                    .and_then(|p| p.tests.first().cloned());
                let whose = match holder.flatten() {
                    Some(test) => format!("the session of {test}"),
                    None => "another session".into(),
                };
                let after = longest.as_secs();
                Err(refused(format!(
                    "which {whose} still has after {after} s: end that one"
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
