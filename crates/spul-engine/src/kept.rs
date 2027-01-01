//! What `session.fork` needs of a finished run (the daemon's
//! [`KeptRun`]), kept beside the run in the timeline store, at
//! `<store>/forks/<run>.json`, so a daemon that did not run it can fork
//! it: a test script's own daemon and an agent's share one store.

use std::{io::Write, path::PathBuf};

use spul_daemon::{
    engine::{EngineResult, KeptRun},
    promote::Step,
};
use spul_protocol::timeline::RunOutcome;
use spul_protocol::{
    protocol::{Error, ErrorKind, Method},
    tool::ToolError,
};
use spul_timeline::Store;
use spul_world::redact::Redactor;

fn is_run_id(run: &str) -> bool {
    !run.is_empty()
        && !run.starts_with('.')
        && run
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn dir(store: &Store) -> PathBuf {
    store.root().join("forks")
}

fn path(store: &Store, run: &str) -> EngineResult<PathBuf> {
    if !is_run_id(run) {
        return Err(ToolError::Internal(format!("run id {run:?} is not a run id")).into());
    }
    Ok(dir(store).join(format!("{run}.json")))
}

/// Takes what the world redacts out of the calls a session made: a fork, or a
/// promoted test, then sends them as they are written.
pub(crate) fn redact(steps: &mut [Step], redactor: &Redactor) {
    for step in steps {
        if step.method == Method::HttpSend {
            redactor.sent(&mut step.params);
        }
        redactor.urls_in(&mut step.params);
    }
}

pub(crate) fn keep(store: &Store, run: &str, kept: &KeptRun) -> EngineResult<()> {
    let path = path(store, run)?;
    let internal = |e: std::io::Error| -> spul_protocol::protocol::Error {
        ToolError::Internal(format!("cannot keep {}: {e}", path.display())).into()
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(internal)?;
    }
    let json = serde_json::to_vec(kept)
        .map_err(|e| ToolError::Internal(format!("cannot write what run {run} kept: {e}")))?;
    // Whole or not at all: a reader never sees half a file.
    let partial = path.with_extension("json.partial");
    let written = std::fs::File::create(&partial)
        .and_then(|mut f| f.write_all(&json).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&partial, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written.map_err(internal)
}

/// What `run` kept: none for an id no run can have, and `invalid_params`
/// for a run whose session (on any daemon) has not ended.
pub(crate) fn kept(store: &Store, run: &str) -> EngineResult<Option<KeptRun>> {
    if !is_run_id(run) {
        return Ok(None);
    }
    let path = path(store, run)?;
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let live = store
                .run_info(run)
                .is_ok_and(|r| r.outcome == RunOutcome::Running);
            if live {
                return Err(Error::new(
                    ErrorKind::InvalidParams,
                    format!("run {run:?} is still running: fork it once its session ends"),
                ));
            }
            return Ok(None);
        }
        Err(e) => {
            return Err(ToolError::Internal(format!("cannot read {}: {e}", path.display())).into())
        }
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|e| {
        ToolError::Internal(format!("{} is not what a run kept: {e}", path.display())).into()
    })
}

/// Forgets what every run no longer in the store kept: those pruning just
/// removed, and any a daemon kept but never got to forget.
pub(crate) fn forget_gone(store: &Store) {
    let Ok(entries) = std::fs::read_dir(dir(store)) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(run) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
            continue;
        };
        if is_run_id(run) && store.root().join("runs").join(run).exists() {
            continue;
        }
        let _ = std::fs::remove_file(entry.path());
    }
}
