//! Actions, settling and assertions: the part of the daemon a test talks to.
//!
//! [`Actor::perform`] runs the input pipeline from the architecture doc:
//! resolve the locator, check the node is actionable, scroll it into view
//! and look again, pick a point a hit-test says reaches it, move there,
//! press only if the tree version is unchanged, settle on the probe's idle
//! signal, and reply with the tree diff. Nothing in it sleeps or retries on
//! a timer: the only wait is [`settle`], which ends on the probe's signal or
//! fails at a ceiling naming what was still pending.
//!
//! [`Actor::assert_state`] reads the settled tree once. [`assert_history`]
//! asks the timeline.
//!
//! The node vocabulary this crate reads (agreed with `spul-semantic`): a node
//! is not visible if its states include `hidden` or its box has no area, and
//! not enabled if they include `disabled`. Tapping and choosing need the
//! `press` action, typing needs `type`. The root node's bounds are the
//! viewport.

mod address;
mod app;
mod assert;
mod choices;
mod clock;
mod diff;
mod drag;
mod filling;
mod follow;
mod keys;
mod pipeline;
#[cfg_attr(target_os = "macos", path = "select_all_macos.rs")]
mod select_all;
mod settle;
mod tick;
mod upload;
mod view;

#[cfg(test)]
mod fake;

use std::{path::Path, time::Duration};

use spul_protocol::{
    protocol::{
        ActPerformParams, ActPerformResult, AssertResult, AssertStateParams, Error, Locator, Node,
    },
    tool::ToolResult,
};
use spul_semantic::{Resolution, TreeSource};
use spul_timeline::TimelineWriter;

pub use address::assert_url;
pub use app::{App, Input};
pub use assert::assert_history;
pub use choices::closest;
pub use clock::{record_escapes, wall_ms, Beside, NewDocuments, Soon, VirtualClock};
pub use diff::diff;
pub use follow::follow;
pub use settle::{settle, settle_recording, SettleFrom, Settled};

/// What every call in this crate returns: a value, or an actionable protocol
/// error (not found, ambiguous, not actionable, not idle, or a tool error).
pub type ActResult<T> = Result<T, Error>;

/// Resolves a locator against a tree. The daemon passes
/// [`spul_semantic::resolve`]; tests pass a fake.
pub type Resolver = fn(&Node, &Locator) -> ToolResult<Resolution>;

/// Limits on how long and how often the pipeline tries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActConfig {
    /// How long the app may stay busy after an input before the action
    /// fails with `not_idle`.
    pub idle_ceiling: Duration,
    /// How many times the pipeline aims again when the tree changes between
    /// aiming and pressing, or after scrolling the target into view.
    pub max_attempts: u32,
}

impl Default for ActConfig {
    fn default() -> Self {
        ActConfig {
            idle_ceiling: Duration::from_secs(10),
            max_attempts: 5,
        }
    }
}

/// Performs intents against one app, recording everything it does.
pub struct Actor<'a> {
    pub app: &'a dyn App,
    pub tree: &'a dyn TreeSource,
    pub timeline: &'a dyn TimelineWriter,
    pub resolve: Resolver,
    pub config: ActConfig,
    /// The virtual clock, whose soon timers each wait runs; `None` when
    /// time is real.
    pub soon: Option<&'a Soon<'a>>,
    /// What runs beside the app, such as the services behind it. What an
    /// action sets going there before it is recorded ends first too; after
    /// the action, the caller waits for it.
    pub beside: Option<&'a dyn Beside>,
    /// The root of the repository, which the files to upload are in.
    pub repository: Option<&'a Path>,
}

impl<'a> Actor<'a> {
    /// An actor using `spul-semantic`'s locator resolution and the default
    /// limits.
    pub fn new(
        app: &'a dyn App,
        tree: &'a dyn TreeSource,
        timeline: &'a dyn TimelineWriter,
    ) -> Self {
        Actor {
            app,
            tree,
            timeline,
            resolve: spul_semantic::resolve,
            config: ActConfig::default(),
            soon: None,
            beside: None,
            repository: None,
        }
    }

    /// The same actor on a virtual clock.
    pub fn on_clock(self, soon: Option<&'a Soon<'a>>) -> Self {
        Actor { soon, ..self }
    }

    /// The same actor, with `beside` running beside its app.
    pub fn with(self, beside: Option<&'a dyn Beside>) -> Self {
        Actor { beside, ..self }
    }

    /// Goes where the app has gone, and settles there.
    async fn follow(&self, cause: Option<&str>) -> ActResult<bool> {
        let ceiling = self.config.idle_ceiling;
        follow(self.app, self.timeline, self.soon, ceiling, cause).await
    }
    /// The same actor, uploading files from this repository.
    pub fn in_repository(self, root: &'a Path) -> Self {
        Actor {
            repository: Some(root),
            ..self
        }
    }

    /// Settles after `inputs` marks, which `cause` led to.
    pub(crate) async fn settle(&self, inputs: usize, cause: Option<&str>) -> ActResult<Settled> {
        let from = SettleFrom::Input { inputs };
        let ceiling = self.config.idle_ceiling;
        match self.soon {
            Some(soon) => {
                let settled = soon.settle(self.app, self.timeline, from, ceiling, cause);
                settled.await
            }
            None => settle_recording(self.app, from, ceiling, self.timeline).await,
        }
    }

    /// Runs the full input pipeline for one intent and replies with what
    /// changed in the tree.
    pub async fn perform(&self, params: &ActPerformParams) -> ActResult<ActPerformResult> {
        pipeline::perform(self, params).await
    }

    /// Reads the settled tree once and checks it. No retry.
    pub async fn assert_state(&self, params: &AssertStateParams) -> ActResult<AssertResult> {
        assert::assert_state(self, params).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spul_protocol::protocol::{ErrorKind, Intent};

    #[tokio::test]
    async fn the_unwired_stubs_surface_as_tool_errors_not_verdicts() {
        let actor = Actor::new(
            &spul_browser::Unimplemented,
            &spul_semantic::Unimplemented,
            &spul_timeline::Unimplemented,
        );
        let params = ActPerformParams {
            session: "s1".into(),
            intent: Intent::Tap,
            locator: Some(Locator {
                role: Some("button".into()),
                ..Locator::default()
            }),
            ..ActPerformParams::default()
        };
        let err = actor.perform(&params).await.unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotImplemented);
    }
}
