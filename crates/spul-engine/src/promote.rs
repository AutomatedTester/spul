//! Where `session.promote` writes a session's test (spec/agents.md,
//! "Promotion"): a new test file inside the repository, where its
//! package's test script finds it, the test's name as the build driver
//! will give it, and how it imports the client.

use std::path::{Component, Path, PathBuf};

use spul_build::npm::Npm;
use spul_daemon::engine::{EngineResult, PromoteTarget, Session};
use spul_protocol::{
    protocol::{Error, ErrorKind, Method, NextCall, SessionPromoteParams},
    tool::ToolError,
    world::{Tape, World},
};
use spul_world::{redact::Redactor, tape};

use crate::world;
use serde_json::{json, Value};

/// Where the client lives in the Spul repository itself; a promoted
/// test there imports it by path, since the package is not installed.
const CLIENT_IN_REPO: &str = "client/ts/src/index.ts";

/// The client's package name there.
const CLIENT_IN_REPO_PACKAGE: &str = "@spul/client";

/// The npm package a project installs, which has the client in it.
const PACKAGE: &str = "@spul/test";

/// A test file's ending when its package's test script names none.
const TEST_SUFFIX: &str = ".test.ts";

/// Directories a promoted test never goes in.
const NEVER: [&str; 2] = [".git", "node_modules"];

/// Works out where `params` puts the session's test, in the repository at
/// `root`.
pub(crate) fn target(
    root: &Path,
    session: &Session,
    params: &SessionPromoteParams,
) -> EngineResult<PromoteTarget> {
    let path = match &params.path {
        Some(path) => inside(path)?,
        None => beside_suites(root, session, params)?,
    };
    let dir = path.parent().unwrap_or(Path::new(""));
    let package = workspace_package_of(root, dir);
    let mut suffixes: Vec<String> = match &package {
        Some((_, pkg)) => test_globs(&root.join(pkg))
            .into_iter()
            .map(|g| g.suffix)
            .collect(),
        None => Vec::new(),
    };
    if suffixes.is_empty() {
        suffixes.push(TEST_SUFFIX.to_owned());
    }
    suffixes.dedup();
    let file = path.file_name().map(|f| f.to_string_lossy().into_owned());
    if !file.is_some_and(|f| suffixes.iter().any(|s| f.ends_with(s.as_str()))) {
        return Err(invalid(format!(
            "{} is not a test file its package runs: name it ending in {}",
            slashed(&path),
            suffixes.join(" or ")
        )));
    }
    if root.join(&path).symlink_metadata().is_ok() {
        return Err(exists(&slashed(&path)));
    }
    let test = match &package {
        Some((name, _)) => format!("{name}::{}", params.name),
        None => params.name.clone(),
    };
    let client = if is_spul(root) {
        match dir.components().count() {
            0 => format!("./{CLIENT_IN_REPO}"),
            n => format!("{}{CLIENT_IN_REPO}", "../".repeat(n)),
        }
    } else {
        PACKAGE.to_owned()
    };
    Ok(PromoteTarget {
        path: slashed(&path),
        test,
        client,
    })
}

/// Writes `code` as a new file at the target's path under `root`, making
/// its directory. The file must not exist, and its directory must resolve
/// inside the repository: a symbolic link cannot carry it out.
pub(crate) fn write(root: &Path, target: &PromoteTarget, code: &str) -> EngineResult<()> {
    let path = root.join(inside(&target.path)?);
    let dir = path.parent().unwrap_or(root);
    let internal = |what: &str, p: &Path, e: std::io::Error| -> Error {
        ToolError::Internal(format!("cannot {what} {}: {e}", p.display())).into()
    };
    std::fs::create_dir_all(dir).map_err(|e| internal("make", dir, e))?;
    let real_root = root
        .canonicalize()
        .map_err(|e| internal("resolve", root, e))?;
    let real_dir = dir
        .canonicalize()
        .map_err(|e| internal("resolve", dir, e))?;
    if !real_dir.starts_with(&real_root) {
        return Err(invalid(format!(
            "{} resolves outside the repository",
            target.path
        )));
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => exists(&target.path),
            _ => internal("write", &path, e),
        })?;
    std::io::Write::write_all(&mut file, code.as_bytes()).map_err(|e| internal("write", &path, e))
}

fn invalid(message: String) -> Error {
    Error::new(ErrorKind::InvalidParams, message)
}

fn exists(path: &str) -> Error {
    invalid(format!(
        "{path} already exists: promote under another name or path"
    ))
}

/// `path` as a relative path that stays inside the repository and out of
/// `.git` and `node_modules`, without `.` parts; else `invalid_params`.
/// Paths are `/`-separated on every platform.
fn inside(path: &str) -> EngineResult<PathBuf> {
    let p = Path::new(path);
    let ok = !path.contains('\\')
        && p.components().all(|c| match c {
            Component::Normal(name) => !NEVER.iter().any(|n| name == *n),
            Component::CurDir => true,
            _ => false,
        });
    let parts: PathBuf = p
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .collect();
    if !ok || parts.as_os_str().is_empty() {
        return Err(invalid(format!(
            "the path {path:?} is not one a test can go at: give one relative to spul.toml, \
             `/`-separated, without `..`, and outside {}",
            NEVER.join(" and ")
        )));
    }
    Ok(parts)
}

/// Where the package of the session's test keeps its suites: the
/// directory of the first glob its test script runs, then `promoted/`.
fn beside_suites(
    root: &Path,
    session: &Session,
    params: &SessionPromoteParams,
) -> EngineResult<PathBuf> {
    let name = spul_world::tape::file_name(&params.name);
    let package = session
        .test
        .as_deref()
        .and_then(|t| t.split_once("::"))
        .map(|(package, _)| package);
    let dir = package.and_then(|p| Npm::new(root).package_dir(p).ok().flatten());
    match dir {
        Some(dir) => {
            let glob = test_globs(&dir).into_iter().next().unwrap_or(Glob {
                dir: String::new(),
                suffix: TEST_SUFFIX.to_owned(),
            });
            let dir = dir.strip_prefix(root).unwrap_or(&dir).to_path_buf();
            Ok(dir
                .join(&glob.dir)
                .join("promoted")
                .join(format!("{name}{}", glob.suffix)))
        }
        None => Err(invalid(match &session.test {
            Some(test) => format!(
                "the session's test {test:?} names no npm package here, so the \
                 promoted test has no package to go beside: give a path"
            ),
            None => "the session named no test, so the promoted test has no package to go \
                     beside: give a path"
                .to_owned(),
        })
        .with_next(vec![NextCall {
            method: Method::SessionPromote,
            params: Some(json!({
                "session": params.session,
                "name": params.name,
                "language": params.language,
                "path": format!("promoted/{name}{TEST_SUFFIX}"),
            })),
            why: Some("say where the test goes, relative to spul.toml".into()),
        }])),
    }
}

/// One file glob a package's test script runs, such as
/// `suite/**/*.e2e.ts`: the directory before its first wildcard and the
/// ending after its last.
struct Glob {
    dir: String,
    suffix: String,
}

/// The quoted file globs in the `test` script of the package at `dir`,
/// in the order the script names them.
fn test_globs(dir: &Path) -> Vec<Glob> {
    let Some(script) = manifest(dir).and_then(|m| m["scripts"]["test"].as_str().map(str::to_owned))
    else {
        return Vec::new();
    };
    script
        .split(['"', '\''])
        .skip(1)
        .step_by(2)
        .filter_map(|quoted| {
            let first = quoted.find('*')?;
            let last = quoted.rfind('*')?;
            let suffix = &quoted[last + 1..];
            if !suffix.starts_with('.') || suffix.contains('/') {
                return None;
            }
            let dir = &quoted[..first];
            let dir = &dir[..dir.rfind('/').map_or(0, |i| i + 1)];
            Some(Glob {
                dir: dir.to_owned(),
                suffix: suffix.to_owned(),
            })
        })
        .collect()
}

/// The npm package that holds `dir`, by its name and directory
/// relative to `root`: the nearest `package.json` at or above `dir`, when
/// Spul builds it.
fn workspace_package_of(root: &Path, dir: &Path) -> Option<(String, PathBuf)> {
    let npm = Npm::new(root);
    let mut at = Some(dir);
    while let Some(d) = at {
        let name = manifest(&root.join(d)).and_then(|m| m["name"].as_str().map(str::to_owned));
        if let Some(name) = name {
            let listed = npm.package_dir(&name).ok().flatten()?;
            let listed = listed.strip_prefix(root).unwrap_or(&listed);
            return (listed == d).then(|| (name, d.to_path_buf()));
        }
        at = d.parent();
    }
    None
}

/// Whether `root` is the Spul repository: its client package is there
/// by name, so tests import it by path.
fn is_spul(root: &Path) -> bool {
    root.join(CLIENT_IN_REPO).is_file()
        && manifest(&root.join("client/ts")).is_some_and(|m| m["name"] == CLIENT_IN_REPO_PACKAGE)
}

fn manifest(dir: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(dir.join("package.json")).ok()?;
    serde_json::from_str(&text).ok()
}

fn slashed(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// The tape a promoted test replays: the entries of the tapes that
/// answered the session's requests (`used`, by tape and index), once
/// each, at the promoted test's tape path. Within a tape, entries keep
/// their order, which is the order the gate handed them out: replay takes
/// the first unused entry for a method and URL. `None` when no tape
/// answered anything.
pub(crate) struct PromotedTape {
    pub path: PathBuf,
    /// From the repository root, as events and results name it.
    pub name: String,
    pub tape: Tape,
}

pub(crate) fn tape(
    root: &Path,
    world: Option<&World>,
    used: &[(String, u64)],
    test: &str,
) -> EngineResult<Option<PromotedTape>> {
    let mut used = used.to_vec();
    used.dedup();
    if used.is_empty() {
        return Ok(None);
    }
    // Tapes in the order first used; each tape's entries by index.
    let mut tapes: Vec<&str> = Vec::new();
    for (name, _) in &used {
        if !tapes.contains(&name.as_str()) {
            tapes.push(name);
        }
    }
    let rank = |name: &str| tapes.iter().position(|t| *t == name);
    let mut used: Vec<(String, u64)> = used.clone();
    used.sort_by_key(|(name, index)| (rank(name), *index));
    used.dedup();
    let mut sources: Vec<(String, Tape)> = Vec::new();
    let mut entries = Vec::new();
    for (name, index) in used {
        if !sources.iter().any(|(n, _)| *n == name) {
            let path = root.join(inside(&name).map_err(|_| {
                Error::from(ToolError::Internal(format!(
                    "a network event names the tape {name:?}, which is not a path inside the \
                     repository"
                )))
            })?);
            let read = tape::read(&path).map_err(|e| ToolError::Internal(e.to_string()))?;
            let Some(read) = read else {
                return Err(ToolError::Internal(format!(
                    "the tape {name} that answered the session is gone"
                ))
                .into());
            };
            sources.push((name.clone(), read));
        }
        let (_, source) = sources
            .iter()
            .find(|(n, _)| *n == name)
            .expect("read above");
        let Some(entry) = source.entries.get(index as usize) else {
            return Err(ToolError::Internal(format!(
                "the tape {name} has no entry {index}: it changed while the session ran"
            ))
            .into());
        };
        entries.push(entry.clone());
    }
    let package = test.split_once("::").map_or(test, |(p, _)| p);
    let Some(dir) = Npm::new(root).package_dir(package)? else {
        return Err(ToolError::Internal(format!(
            "the promoted test {test:?} names the package {package:?}, which is not an npm \
             package here"
        ))
        .into());
    };
    let world = world::for_session(world, Some(test));
    let tapes_dir = world
        .as_ref()
        .and_then(|w| w.tapes.as_ref())
        .and_then(|t| t.dir.as_deref());
    let path = tape::tape_path_by_name(&dir, tapes_dir, test)
        .map_err(|e| ToolError::Internal(e.to_string()))?;
    let name = slashed(path.strip_prefix(root).unwrap_or(&path));
    let mut tape = Tape {
        version: 1,
        test: test.to_owned(),
        recorded_at: sources[0].1.recorded_at.clone(),
        entries,
    };
    Redactor::of(world.as_ref()).tape(&mut tape);
    Ok(Some(PromotedTape { path, name, tape }))
}

/// Writes a promoted test's tape, never over one already there.
pub(crate) fn write_tape(promoted: &PromotedTape) -> EngineResult<()> {
    if promoted.path.exists() {
        return Err(exists(&promoted.name));
    }
    if let Some(dir) = promoted.path.parent() {
        std::fs::create_dir_all(dir)
            .map_err(|e| ToolError::Internal(format!("cannot make {}: {e}", dir.display())))?;
    }
    tape::write(&promoted.path, &promoted.tape)
        .map_err(|e| ToolError::Internal(e.to_string()).into())
}
