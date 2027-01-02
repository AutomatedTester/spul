//! Saved snapshots. Each one's state is a blob in the timeline store, and
//! its [`SnapshotInfo`] is kept as JSON at `snapshots/<hex>.json` under the
//! store's root, named by the hex of its id, so a snapshot outlives the
//! engine that saved it.
//!
//! A snapshot saved while recording tapes is kept apart, under
//! `snapshots/recording/`: its setup ran against the live network, and a
//! replayed one against the tapes, often at another origin, so neither is
//! the state the other mode's tests expect. A recording engine forgets the
//! recordings before it ([`forget_recordings`]).
//!
//! Pruning removes blobs no run names, once they are old; [`keep`] makes
//! every saved snapshot's blob new again first, so a snapshot stays until
//! it is saved over. A snapshot whose blob is gone anyway is not found, so
//! the client saves it again.

use std::{
    io::Write,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

use spul_daemon::engine::EngineResult;
use spul_protocol::{
    protocol::{Error, ErrorKind, Method, NextCall, SnapshotInfo},
    tool::ToolError,
};
use spul_timeline::{Hash, Store};
use spul_world::gate::Mode;

/// The directory of the snapshots saved in `mode`.
fn dir(store: &Store, mode: Mode) -> PathBuf {
    let dir = store.root().join("snapshots");
    match mode {
        Mode::Replay => dir,
        Mode::Record => dir.join("recording"),
    }
}

/// Where `id`'s record is kept in `mode`. An id that is not `sha256:` and
/// 64 lowercase hex digits is the caller's mistake.
fn path(store: &Store, mode: Mode, id: &str) -> EngineResult<PathBuf> {
    let hex = id
        .strip_prefix("sha256:")
        .filter(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
        .ok_or_else(|| {
            Error::new(
                ErrorKind::InvalidParams,
                format!("{id:?} is not a snapshot id (sha256: and 64 lowercase hex digits)"),
            )
        })?;
    Ok(dir(store, mode).join(format!("{hex}.json")))
}

/// Records `info` as saved in `mode`, replacing any earlier snapshot with
/// its id there.
pub(crate) fn put(store: &Store, mode: Mode, info: &SnapshotInfo) -> EngineResult<()> {
    let path = path(store, mode, &info.id)?;
    let dir = path.parent().expect("a snapshot path has a directory");
    let failed =
        |e: std::io::Error| ToolError::Internal(format!("cannot save snapshot {}: {e}", info.id));
    std::fs::create_dir_all(dir).map_err(failed)?;
    let json = serde_json::to_vec(info).expect("a snapshot info is JSON");
    // Written beside it under a name no other save uses, synced, then
    // renamed: a reader sees the old record or the new one, never half of
    // one, and saves of the same id at once each succeed.
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let partial = path.with_extension(format!(
        "json.{}.{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut file = std::fs::File::create(&partial)?;
        file.write_all(&json)?;
        file.sync_all()?;
        std::fs::rename(&partial, &path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    written.map_err(failed)?;
    Ok(())
}

/// The snapshot saved as `id` in `mode` and its state, or `not_found`
/// (next: `snapshot.save`) when nothing has saved it in that mode or its
/// blob is gone.
pub(crate) fn get(store: &Store, mode: Mode, id: &str) -> EngineResult<(SnapshotInfo, Vec<u8>)> {
    let path = path(store, mode, id)?;
    let unsaved = |why: &str| {
        Error::new(ErrorKind::NotFound, format!("no snapshot {id:?}: {why}")).with_next(vec![
            NextCall {
                method: Method::SnapshotSave,
                params: None,
                why: None,
            },
        ])
    };
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(unsaved("nothing has saved it"))
        }
        Err(e) => {
            return Err(ToolError::Internal(format!("cannot read {}: {e}", path.display())).into())
        }
    };
    let info: SnapshotInfo = serde_json::from_slice(&bytes).map_err(|e| {
        ToolError::Internal(format!("{} is not a snapshot record: {e}", path.display()))
    })?;
    let blob = Hash(info.blob.clone());
    if !store.blobs().contains(&blob)? {
        return Err(unsaved("its state has been pruned"));
    }
    let state = store.blobs().get(&blob)?;
    Ok((info, state))
}

/// Forgets the snapshot saved as `id` in `mode`, if it is there.
pub(crate) fn forget(store: &Store, mode: Mode, id: &str) -> EngineResult<()> {
    match std::fs::remove_file(path(store, mode, id)?) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(ToolError::Internal(format!("cannot forget snapshot {id}: {e}")).into())
        }
        _ => Ok(()),
    }
}

/// Forgets the snapshots saved while recording tapes. Best effort: one
/// that cannot be removed is still found.
pub(crate) fn forget_recordings(store: &Store) {
    let _ = std::fs::remove_dir_all(dir(store, Mode::Record));
}

/// Marks every saved snapshot's blob as written now, so pruning, which
/// removes only old blobs no run names, keeps them. Best effort: a record
/// or blob that cannot be read or touched is left for pruning.
pub(crate) fn keep(store: &Store) {
    let entries = [Mode::Replay, Mode::Record]
        .into_iter()
        .filter_map(|mode| std::fs::read_dir(dir(store, mode)).ok())
        .flat_map(|entries| entries.flatten());
    for entry in entries {
        let path = entry.path();
        if path.extension() != Some("json".as_ref()) {
            continue;
        }
        let Some(info) = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<SnapshotInfo>(&bytes).ok())
        else {
            continue;
        };
        let hash = Hash(info.blob);
        let Ok(hex) = hash.hex() else {
            continue;
        };
        let blob = store.blobs().root().join("sha256").join(hex);
        if let Ok(file) = std::fs::File::options().write(true).open(&blob) {
            let _ = file.set_modified(SystemTime::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("timelines")).unwrap();
        (dir, store)
    }

    fn id() -> String {
        format!("sha256:{}", "ab".repeat(32))
    }

    #[test]
    fn a_saved_snapshot_is_found_with_its_state() {
        let (_dir, store) = store();
        let blob = store.blobs().put(b"{}").unwrap();
        let info = SnapshotInfo {
            id: id(),
            name: "n".into(),
            blob: blob.0,
            bytes: 2,
            databases: None,
        };
        put(&store, Mode::Replay, &info).unwrap();
        assert_eq!(
            get(&store, Mode::Replay, &id()).unwrap(),
            (info, b"{}".to_vec())
        );
    }

    #[test]
    fn an_unsaved_or_pruned_snapshot_is_not_found() {
        let (_dir, store) = store();
        let err = get(&store, Mode::Replay, &id()).unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotFound);
        assert_eq!(err.data.next[0].method, Method::SnapshotSave);
        let info = SnapshotInfo {
            id: id(),
            name: "n".into(),
            blob: format!("sha256:{}", "cd".repeat(32)),
            bytes: 2,
            databases: None,
        };
        put(&store, Mode::Replay, &info).unwrap();
        let err = get(&store, Mode::Replay, &id()).unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotFound, "{err:?}");
        assert!(err.message.contains("pruned"), "{err:?}");
    }

    #[test]
    fn an_id_that_is_not_a_hash_is_the_callers_mistake() {
        let (_dir, store) = store();
        for id in [
            "",
            "sha256:",
            "sha256:../../etc",
            "md5:ab",
            &format!("sha256:{}", "AB".repeat(32)),
        ] {
            let err = get(&store, Mode::Replay, id).unwrap_err();
            assert_eq!(err.data.kind, ErrorKind::InvalidParams, "{id}");
        }
    }

    #[test]
    fn each_tape_mode_keeps_its_own_snapshots() {
        let (_dir, store) = store();
        let blob = store.blobs().put(b"{}").unwrap();
        let info = SnapshotInfo {
            id: id(),
            name: "n".into(),
            blob: blob.0.clone(),
            bytes: 2,
            databases: None,
        };
        put(&store, Mode::Record, &info).unwrap();
        assert!(get(&store, Mode::Record, &id()).is_ok());
        let err = get(&store, Mode::Replay, &id()).unwrap_err();
        assert_eq!(err.data.kind, ErrorKind::NotFound, "{err:?}");

        // Pruning keeps a recording's snapshot too.
        let path = store
            .blobs()
            .root()
            .join("sha256")
            .join(blob.hex().unwrap());
        let old = SystemTime::now() - std::time::Duration::from_secs(86_400);
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(old).unwrap();
        keep(&store);
        let touched = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert!(touched > old + std::time::Duration::from_secs(3600));
    }
}
