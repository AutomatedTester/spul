//! Going where the app goes: into the tab it opened, and back from one that
//! closed.

use std::time::Duration;

use serde_json::json;
use spul_protocol::{protocol::ProbeCommand, timeline::Stream, tool::ToolError};
use spul_timeline::TimelineWriter;

use crate::{settle_recording, ActResult, App, SettleFrom, Soon};

/// How many tabs in a row an app may lead through, each opened or closed by
/// the one before as it settles.
const IN_A_ROW: usize = 10;

/// Brings the screen that the app has gone to to the front and settles it, on
/// the virtual clock if there is one. Says whether the app had gone to one.
/// `cause` led there. A tab that closes as it is looked at leads on. Fails on
/// a page whose first scripts Spul did not see.
pub async fn follow(
    app: &dyn App,
    timeline: &dyn TimelineWriter,
    soon: Option<&Soon<'_>>,
    ceiling: Duration,
    cause: Option<&str>,
) -> ActResult<bool> {
    let mut arrived = Ok(());
    for tabs in 0..IN_A_ROW {
        let moved = app.follow().await?;
        app.watched().await?;
        if !moved {
            return arrived.map(|()| tabs > 0);
        }
        arrived = settle_there(app, timeline, soon, ceiling, cause).await;
    }
    arrived.map(|()| true)
}

async fn settle_there(
    app: &dyn App,
    timeline: &dyn TimelineWriter,
    soon: Option<&Soon<'_>>,
    ceiling: Duration,
    cause: Option<&str>,
) -> ActResult<()> {
    if let Some(soon) = soon {
        return soon.settle_arrived(app, timeline, ceiling, cause).await;
    }
    let mark = serde_json::to_value(ProbeCommand::Mark { reason: None })
        .map_err(|e| ToolError::Internal(format!("cannot write a mark: {e}")))?;
    app.probe_call(mark).await?;
    let settled = settle_recording(app, SettleFrom::Input { inputs: 1 }, ceiling, timeline).await?;
    for (level, text) in settled.logs {
        timeline.append(Stream::Log, cause, json!({"level": level, "text": text}))?;
    }
    Ok(())
}
