//! A service that listens on another port than it was told to, by what its
//! output says: most web servers write where they are.

use std::{collections::BTreeMap, time::Duration};

use tokio::time::Instant;

use crate::{plan::Planned, run::accepts};

/// What a server writes before its port.
const BEFORE: [&str; 6] = [
    "localhost:",
    "127.0.0.1:",
    "0.0.0.0:",
    "[::]:",
    "[::1]:",
    "port ",
];

/// What an app that finds its port taken writes, by Node.js, by Python and
/// Ruby on each system, and by others.
const TAKEN: [&str; 4] = [
    "eaddrinuse",
    "address already in use",
    "only one usage of each socket address",
    "address in use",
];

/// Looks for the port a service is on, if not where it is waited for.
pub(crate) struct WrongPort<'a> {
    planned: &'a Planned,
    /// The port it was told.
    told: u16,
    /// What it was given: a port in there is that of something else.
    vars: &'a BTreeMap<String, String>,
    /// How long one it names can be open before the one it was told. Another
    /// server that it starts first, such as one for its assets, is not it.
    patience: Duration,
    found: Option<(u16, Instant)>,
}

impl<'a> WrongPort<'a> {
    pub(crate) fn of(
        planned: &'a Planned,
        told: u16,
        vars: &'a BTreeMap<String, String>,
        patience: Duration,
    ) -> Self {
        WrongPort {
            planned,
            told,
            vars,
            patience,
            found: None,
        }
    }

    /// The ports that `output` names and that could be the service's.
    fn named(&self, output: &[String]) -> Vec<u16> {
        self.named_in(output, |_| true)
    }

    /// The same, of the lines that `serves` is for.
    fn named_in(&self, output: &[String], serves: impl Fn(&str) -> bool) -> Vec<u16> {
        let mut named = Vec::new();
        for line in output {
            let line = plain(line).to_lowercase();
            if !serves(&line) {
                continue;
            }
            for before in BEFORE {
                for (at, _) in line.match_indices(before) {
                    let rest = &line[at + before.len()..];
                    let end = rest.find(|c: char| !c.is_ascii_digit());
                    let Ok(port) = rest[..end.unwrap_or(rest.len())].parse() else {
                        continue;
                    };
                    let given = || {
                        let port = format!(":{port}");
                        self.vars.values().any(|value| value.contains(&port))
                    };
                    if port != self.told && !named.contains(&port) && !given() {
                        named.push(port);
                    }
                }
            }
        }
        named
    }

    /// That it is on another port, once it has been for a while. Not while
    /// something answers where it was told to: that is the app, still getting
    /// ready, and the other is a second server of its.
    pub(crate) async fn look(&mut self, output: &[String]) -> Option<String> {
        if accepts(self.told).await.is_some() {
            self.found = None;
            return None;
        }
        if let Some((port, since)) = self.found {
            let long = since.elapsed() >= self.patience;
            return long.then(|| self.says(&format!("listens on port {port}"), port));
        }
        // A database that it says it uses is not where it serves.
        let serves = |line: &str| line.contains("http") || line.contains("listen");
        for port in self.named_in(output, serves) {
            if accepts(port).await.is_some() {
                self.found = Some((port, Instant::now()));
                break;
            }
        }
        None
    }

    /// The same once there is no more time, of any port that it names.
    pub(crate) async fn at_last(&self, output: &[String]) -> Option<String> {
        if accepts(self.told).await.is_some() {
            return None;
        }
        for port in self.named(output) {
            if accepts(port).await.is_some() {
                return Some(self.says(&format!("names port {port}, which is open"), port));
            }
        }
        None
    }

    /// The same of one that exited as that other port was taken.
    pub(crate) fn taken(&self, output: &[String]) -> Option<String> {
        let says = |line: &String| {
            let line = line.to_lowercase();
            TAKEN.iter().any(|taken| line.contains(taken))
        };
        if !output.iter().any(says) {
            return None;
        }
        let named = self.named(output);
        let in_error = |line: &&String| says(line);
        let lines: Vec<String> = output.iter().filter(in_error).cloned().collect();
        // The one it was told: another process took it in between.
        let told = format!(":{}", self.told);
        let is_told = |line: &String| {
            line.match_indices(&told).any(|(at, _)| {
                let after = line[at + told.len()..].chars().next();
                !after.is_some_and(|c| c.is_ascii_digit())
            })
        };
        if lines.iter().any(is_told) {
            return None;
        }
        let mut port = self.named(&lines).first().or(named.first()).copied();
        if port.is_none() {
            // As Node.js writes it: `address already in use :::3000`.
            let last = lines
                .iter()
                .filter_map(|line| line.trim().rsplit(':').next());
            port = last
                .filter_map(|port| port.parse().ok())
                .find(|p| *p != self.told);
        }
        let port = port?;
        Some(self.says(&format!("found port {port} taken"), port))
    }

    fn says(&self, what: &str, port: u16) -> String {
        let (name, told) = (&self.planned.name, self.told);
        if self.planned.service.port.is_some() {
            return format!(
                "{what}, and its table has port = {told}: write the one it listens on in \
                 [services.{name}]"
            );
        }
        format!(
            "{what}, not on {told}, which Spul gave it as PORT: have the app take its port from \
             PORT, give it ${{port}} in its start or env, or write port = {port} in \
             [services.{name}] and have its tests take turns"
        )
    }
}

/// `line` without the colours that a terminal shows.
fn plain(line: &str) -> String {
    let mut plain = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            plain.push(c);
            continue;
        }
        // ESC [ ... and a letter that ends it.
        if chars.next() == Some('[') {
            let _ = chars.by_ref().find(|c| ('@'..='~').contains(c));
        }
    }
    plain
}
