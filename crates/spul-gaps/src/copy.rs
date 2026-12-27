//! A copy of the repository to corrupt, so the working tree is never
//! touched: nothing a person or a watcher sees changes.
//!
//! It holds everything under its real path: `/home/me/app` is at
//! `<copy>/home/me/app`, and what a link there leads to outside it, say
//! `/home/me/lib`, is copied to `<copy>/home/me/lib`. So links lead to the
//! same things as before, and what builds and tests write through them stays
//! in the copy. Two kinds of link still lead out: those among the scripts of
//! a Python environment, to its interpreter, and those to devices and
//! sockets. A path written in an ordinary file, such as `.env`, is not
//! changed either.
//!
//! On Windows a drive is a directory of the copy: `C:\Users\me\app` is at
//! `<copy>\C\Users\me\app`. Not everyone may make links there, so one to a
//! directory is made as a junction, which needs no permission, and one to a
//! file, where it is refused, as a second name of the copied file.
//!
//! The copy is removed when dropped. One left by a Spul that was killed is
//! removed when the next is made, once it is too old to be in use.

use std::{
    cell::Cell,
    collections::HashSet,
    ffi::{OsStr, OsString},
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

use spul_build::moved;
use spul_protocol::tool::{ToolError, ToolResult};

/// Left out at any depth: history, and what is only a cache.
const SKIP: &[&str] = &[
    ".git",
    ".hg",
    ".jj",
    ".svn",
    "__pycache__",
    ".pytest_cache",
    ".spul",
];

/// What a copy may take: past it the repository holds data, not code.
const MOST_BYTES: u64 = 4 << 30;
/// How many files and directories it may have.
const MOST_ENTRIES: usize = 1_000_000;

const PREFIX: &str = "spul-gaps-";
/// A file in each copy, so nothing else is taken for one.
const MARK: &str = ".made-by-spul-gaps";
/// No check takes this long, so a copy this old was left behind.
const LEFT_BEHIND: Duration = Duration::from_secs(3600);

/// What is no files on a disk.
const NOT_FILES: [&str; 3] = ["/dev", "/proc", "/sys"];

/// A copy of a repository, removed when dropped.
pub struct Copy {
    dir: tempfile::TempDir,
    /// Its real path.
    base: PathBuf,
    root: PathBuf,
    places: Vec<(PathBuf, PathBuf)>,
    /// The date of the last file written over.
    last: Cell<SystemTime>,
}

impl Copy {
    /// Copies the working tree at `root` as it is: sources, build output,
    /// installed packages and Python environments, as a build may write to
    /// them. Cargo's `target` is left out: it is large, and only Rust
    /// builds read it. An error once it is `until`.
    pub fn of(root: &Path, until: Instant) -> ToolResult<Copy> {
        Copy::with(root, until, symlink)
    }

    fn with(root: &Path, until: Instant, symlink: Symlink) -> ToolResult<Copy> {
        let temp = std::env::temp_dir();
        remove_left_behind(&temp);
        let mut builder = tempfile::Builder::new();
        builder.prefix(PREFIX);
        // Others may not read here what they cannot read there.
        #[cfg(unix)]
        builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let dir = builder.tempdir().map_err(|e| io(&temp, &e))?;
        fs::write(dir.path().join(MARK), "").map_err(|e| io(dir.path(), &e))?;
        // Tools report the real path, on macOS a longer one.
        let base = real(dir.path()).map_err(|e| io(dir.path(), &e))?;
        let from = real(root).map_err(|e| io(root, &e))?;
        let mut copying = Copying {
            base,
            places: Vec::new(),
            placed: HashSet::new(),
            named: None,
            outside: false,
            todo: Vec::new(),
            environments: Vec::new(),
            links: Vec::new(),
            symlink,
            bytes: 0,
            entries: 0,
            until,
        };
        copying.place(&from, root)?;
        // Tools may have written the root down as it was given.
        let to = copying.at(&from);
        if root.is_absolute() && root != from {
            copying.named = Some((root.to_path_buf(), to.clone()));
        }
        copying.all()?;
        copying.places.extend(copying.named.take());
        Ok(Copy {
            dir,
            base: copying.base,
            root: to,
            places: copying.places,
            last: Cell::new(SystemTime::now()),
        })
    }

    /// What was copied, and where to: the repository, and what it links to.
    pub fn places(&self) -> &[(PathBuf, PathBuf)] {
        &self.places
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// `text` with the copy's own place, new each time, left out.
    pub fn unplaced(&self, text: &str) -> String {
        let mut text = text.to_owned();
        for (place, short) in [(&*self.root, "."), (&*self.base, ""), (self.dir.path(), "")] {
            for spelled in spellings(place) {
                text = text.replace(&spelled, short);
            }
        }
        text
    }

    /// What the file at `path`, relative to the root, holds. An error if it
    /// is a link that leads out of the copy: to write there would change
    /// something that is not a copy.
    pub fn read(&self, path: &str) -> ToolResult<String> {
        let at = self.root.join(path);
        let real = real(&at).map_err(|e| io(&at, &e))?;
        if !real.starts_with(&self.base) {
            return Err(ToolError::Internal(format!(
                "{path} leads outside the repository"
            )));
        }
        fs::read_to_string(&at).map_err(|e| io(&at, &e))
    }

    /// Writes `text` over the file at `path`, relative to the root, once
    /// [`Copy::read`] has read it. Each
    /// write is dated at least two seconds after the one before, as Python
    /// tells a changed file by its size and the second it changed in, and
    /// never in the past, as others tell it by being newer than a build.
    pub fn write(&self, path: &str, text: &str) -> ToolResult<()> {
        let at = self.root.join(path);
        let write = || {
            overwrite(&at, text)?;
            let date = SystemTime::now().max(self.last.get() + Duration::from_secs(2));
            self.last.set(date);
            fs::File::options()
                .write(true)
                .open(&at)?
                .set_modified(date)
        };
        write().map_err(|e| io(&at, &e))
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        remove(self.dir.path());
    }
}

/// Removes the directory at `dir`, also where a test made part of it
/// read-only.
fn remove(dir: &Path) {
    if fs::remove_dir_all(dir).is_ok() {
        return;
    }
    let mut todo = vec![dir.to_path_buf()];
    while let Some(dir) = todo.pop() {
        #[cfg(unix)]
        let _ = fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        let entries = fs::read_dir(&dir).into_iter().flatten().flatten();
        todo.extend(
            entries
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path()),
        );
    }
    let _ = fs::remove_dir_all(dir);
}

fn remove_left_behind(temp: &Path) {
    for entry in fs::read_dir(temp).into_iter().flatten().flatten() {
        let ours = entry.file_name().to_string_lossy().starts_with(PREFIX);
        // Not through a link.
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        let old = || {
            let made = entry.metadata().and_then(|m| m.modified()).ok()?;
            made.elapsed().ok()
        };
        let ours = ours && is_dir && entry.path().join(MARK).is_file();
        if ours && old().is_some_and(|age| age > LEFT_BEHIND) {
            remove(&entry.path());
        }
    }
}

/// Makes a link to its first path at its second: on Windows, to a file.
type Symlink = fn(&Path, &Path) -> std::io::Result<()>;

#[cfg(unix)]
fn symlink(to: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(to, at)
}

#[cfg(windows)]
fn symlink(to: &Path, at: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(to, at)
}

struct Copying {
    /// The copy's real path.
    base: PathBuf,
    /// What is copied, and where to.
    places: Vec<(PathBuf, PathBuf)>,
    /// The first of each of those.
    placed: HashSet<PathBuf>,
    /// The repository as it was named, through a link.
    named: Option<(PathBuf, PathBuf)>,
    /// Whether what is copied now is outside the repository.
    outside: bool,
    /// What of that is still to be copied, with the link that leads to it.
    todo: Vec<(PathBuf, PathBuf)>,
    /// The copied Python environments.
    environments: Vec<PathBuf>,
    /// The links to make once all is copied: which, where, and what each
    /// leads to if nothing is there yet.
    links: Vec<(PathBuf, PathBuf, PathBuf)>,
    symlink: Symlink,
    bytes: u64,
    entries: usize,
    until: Instant,
}

impl Copying {
    /// Where `real`, a path without links, is in the copy.
    fn at(&self, real: &Path) -> PathBuf {
        let names = real.components().filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_os_string()),
            // Two drives may hold the same path.
            Component::Prefix(drive) => Some(drive_name(drive.as_os_str())),
            _ => None,
        });
        self.base.join(names.collect::<PathBuf>())
    }

    /// Has `real` copied too, which `link` leads to.
    fn place(&mut self, real: &Path, link: &Path) -> ToolResult<()> {
        let at = self.at(real);
        make(at.parent().unwrap_or(&at))?;
        self.placed.insert(real.to_path_buf());
        self.places.push((real.to_path_buf(), at));
        self.todo.push((real.to_path_buf(), link.to_path_buf()));
        Ok(())
    }

    fn is_placed(&self, real: &Path) -> bool {
        real.ancestors().any(|a| self.placed.contains(a))
    }

    /// Has what `link` leads to copied with what it needs: a package finds
    /// others beside it, or beside a directory it is in, and code finds what
    /// is in its package.
    fn place_whole(&mut self, real: &Path, link: &Path) -> ToolResult<()> {
        let packages = real.ancestors().filter(|a| a.ends_with("node_modules"));
        let whole = packages.last().or_else(|| {
            let of = real.parent().filter(|_| real.is_file() && is_code(real))?;
            let package = |a: &&Path| a.join("package.json").is_file();
            // Not one the repository is in, such as a home directory.
            let apart = |a: &&Path| !self.places[0].0.starts_with(a);
            let package = of.ancestors().find(package).filter(apart);
            package.or(Some(of).filter(apart))
        });
        let whole = whole.filter(|w| !self.base.starts_with(w)).unwrap_or(real);
        self.place(whole, link)?;
        for dir in whole.ancestors().skip(1) {
            let beside = dir.join("node_modules");
            if beside.is_dir() && !self.is_placed(&beside) {
                // It may be a link itself.
                let beside = self::real(&beside).map_err(|e| io(&beside, &e))?;
                if beside == dir.join("node_modules") {
                    self.place(&beside, link)?;
                }
            }
        }
        Ok(())
    }

    /// What `done` gave, or nothing where Spul may not read something
    /// outside the repository, which it may well not need.
    fn readable<T>(&self, path: &Path, done: std::io::Result<T>) -> ToolResult<Option<T>> {
        match done {
            Err(e) if self.outside && e.kind() == ErrorKind::PermissionDenied => Ok(None),
            done => done.map(Some).map_err(|e| io(path, &e)),
        }
    }

    fn all(&mut self) -> ToolResult<()> {
        let mut first = true;
        while let Some((from, link)) = self.todo.pop() {
            let to = self.at(&from);
            let copied = if from.is_dir() {
                make(&to).and_then(|()| self.dir(&from, &to))
            } else {
                self.file(&from, &to)
            };
            copied.map_err(|e| match e {
                ToolError::Internal(why) if !first => {
                    let (link, from) = (link.display(), from.display());
                    ToolError::Internal(format!("{link} leads to {from}: {why}"))
                }
                e => e,
            })?;
            first = false;
            self.outside = true;
        }
        for (link, at, there) in std::mem::take(&mut self.links) {
            // What it leads to may be a link too, not made yet.
            let end = real(&link).ok().filter(|end| self.is_placed(end));
            let to = end.map_or(there, |end| self.at(&end));
            (self.symlink)(&to, &at)
                .or_else(|_| stand_in(&at, &to, &self.base))
                .map_err(|e| io(&at, &e))?;
        }
        // Once all they can name is copied.
        let mut places = self.places.clone();
        places.extend(self.named.clone());
        let places = as_spelled(&places);
        for environment in &self.environments {
            self.lead_to_copy(environment, &places)?;
        }
        Ok(())
    }

    fn dir(&mut self, from: &Path, to: &Path) -> ToolResult<()> {
        if from.join("pyvenv.cfg").is_file() {
            self.environments.push(to.to_path_buf());
        }
        let packages = from.file_name() == Some(OsStr::new("node_modules"));
        let all = fs::read_dir(from).and_then(Iterator::collect);
        let all: Vec<fs::DirEntry> = self.readable(from, all)?.unwrap_or_default();
        for entry in all {
            let (path, name) = (entry.path(), entry.file_name());
            if SKIP.iter().any(|s| name == OsStr::new(s))
                || is_cargo_output(&path)
                || packages && name == ".cache"
                || path == self.base
                // Copied by itself.
                || self.placed.contains(&path)
            {
                continue;
            }
            let (at, kind) = (to.join(&name), kind(&entry)?);
            if kind.is_symlink() {
                self.count(0)?;
                self.link(&path, &at)?;
            } else if kind.is_dir() {
                self.count(0)?;
                make(&at)?;
                self.dir(&path, &at)?;
            } else if kind.is_file() {
                self.file(&path, &at)?;
            }
        }
        Ok(())
    }

    /// Counts one more entry of `bytes`, before it is copied.
    fn count(&mut self, bytes: u64) -> ToolResult<()> {
        self.bytes = self.bytes.saturating_add(bytes);
        self.entries += 1;
        if self.bytes > MOST_BYTES || self.entries > MOST_ENTRIES {
            return Err(ToolError::Internal("it is too large".into()));
        }
        self.in_time()
    }

    fn in_time(&self) -> ToolResult<()> {
        if Instant::now() >= self.until {
            return Err(ToolError::Internal("it takes too long".into()));
        }
        Ok(())
    }

    fn file(&mut self, from: &Path, to: &Path) -> ToolResult<()> {
        self.count(fs::metadata(from).map_err(|e| io(from, &e))?.len())?;
        self.readable(from, fs::copy(from, to)).map(drop)
    }

    /// The link at `path` again at `at`, to the copy of what it leads to,
    /// which is copied as well if it was not to be.
    fn link(&mut self, path: &Path, at: &Path) -> ToolResult<()> {
        let to = fs::read_link(path).map_err(|e| io(path, &e))?;
        let dir = path.parent().unwrap_or(path);
        // One step only: what it leads to may be a link as well.
        let next = plain_after_links(&dir.join(&to));
        let next = if self.is_placed(&next) {
            next
        } else if let Ok(real) = real(path) {
            let there = fs::metadata(&real).map_err(|e| io(path, &e))?;
            let scripts = dir
                .file_name()
                .is_some_and(|n| n == "bin" || n == "Scripts");
            let interpreter = scripts
                && there.is_file()
                && dir.parent().is_some_and(|d| d.join("pyvenv.cfg").is_file());
            if interpreter
                || NOT_FILES.iter().any(|not| real.starts_with(not))
                || !there.is_file() && !there.is_dir()
            {
                return self.make_link(path, at, &real, &real);
            }
            if self.base.starts_with(&real) {
                // It would hold itself. What was copied of it is there.
                make(&self.at(&real))?;
            } else if !self.is_placed(&real) {
                self.place_whole(&real, path)?;
            }
            real
        } else {
            // Nothing is there yet. A test may write it.
            if next.parent().is_some_and(Path::is_dir) {
                let there = self.at(&next);
                make(there.parent().unwrap_or(&there))?;
            }
            next
        };
        let there = self.at(&next);
        let same = to.is_relative() && plain(&at.parent().unwrap_or(at).join(&to)) == there;
        self.make_link(path, at, if same { &to } else { &there }, &there)
    }

    /// Makes the link at `at`, for the one at `path`, with `text` in it,
    /// which leads to `there`.
    #[cfg(unix)]
    fn make_link(&mut self, _: &Path, at: &Path, text: &Path, _: &Path) -> ToolResult<()> {
        (self.symlink)(text, at).map_err(|e| io(at, &e))
    }

    #[cfg(windows)]
    fn make_link(&mut self, path: &Path, at: &Path, _: &Path, there: &Path) -> ToolResult<()> {
        use std::os::windows::fs::FileTypeExt;
        let kind = fs::symlink_metadata(path).map_err(|e| io(path, &e))?;
        if kind.file_type().is_symlink_dir() {
            return junction::create(there, at).map_err(|e| io(at, &e));
        }
        // What it leads to may not be copied yet.
        self.links
            .push((path.to_path_buf(), at.to_path_buf(), there.to_path_buf()));
        Ok(())
    }

    /// A Python environment names its own place, and that of projects
    /// installed editable, in its scripts and path files. In the copy they
    /// are to name the copy, or its tests would import the original.
    fn lead_to_copy(&self, environment: &Path, places: &[(PathBuf, PathBuf)]) -> ToolResult<()> {
        let mut todo = vec![environment.to_path_buf()];
        while let Some(dir) = todo.pop() {
            let is = |name: &str| dir.file_name().is_some_and(|n| n == name);
            let (scripts, packages) = (is("bin") || is("Scripts"), is("site-packages"));
            for entry in entries(&dir)? {
                let (path, kind) = (entry.path(), kind(&entry)?);
                let name = entry.file_name();
                let name = name.to_string_lossy();
                // Nothing under a package names either.
                let on_the_way = matches!(
                    &*name,
                    "bin" | "Scripts" | "lib" | "lib64" | "Lib" | "site-packages"
                ) || name.starts_with("python");
                if kind.is_dir() && on_the_way {
                    todo.push(path);
                // A module that stands alone there may be what an editable
                // install finds its project with.
                } else if kind.is_file()
                    && (scripts
                        || packages
                            && [".pth", ".py", ".egg-link"]
                                .iter()
                                .any(|end| name.ends_with(end)))
                {
                    self.in_time()?;
                    rename_root(&path, places)?;
                }
            }
        }
        Ok(())
    }
}

fn rename_root(path: &Path, places: &[(PathBuf, PathBuf)]) -> ToolResult<()> {
    let Ok(bytes) = fs::read(path) else {
        return Ok(());
    };
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(e) if cfg!(windows) && may_lead_back(path, e.as_bytes(), places) => {
            return fs::remove_file(path).map_err(|e| io(path, &e));
        }
        // An interpreter, which names no project.
        Err(_) => return Ok(()),
    };
    let renamed = moved(&text, places);
    if renamed != text {
        overwrite(path, &renamed).map_err(|e| io(path, &e))?;
    }
    Ok(())
}

/// Whether what is no text may run the original's code, so tests that need it
/// are to fail instead. On Windows a script is a program that names its
/// interpreter, and a path file may be in an encoding of the machine's own.
fn may_lead_back(path: &Path, bytes: &[u8], places: &[(PathBuf, PathBuf)]) -> bool {
    let names = |(from, _): &(PathBuf, PathBuf)| {
        let from = from.to_string_lossy();
        bytes.windows(from.len()).any(|w| w == from.as_bytes())
    };
    let of_paths = path
        .extension()
        .is_some_and(|e| e == "pth" || e == "egg-link");
    of_paths || places.iter().any(names)
}

/// The ways a file or a message may spell `path`. On Windows that is also
/// with `/`, as in an address, and as a string in code. A drive ends in `\`,
/// which is left out, as in any other directory.
fn spellings(path: &Path) -> Vec<String> {
    let path = path.to_string_lossy().into_owned();
    if !cfg!(windows) {
        return vec![path];
    }
    let path = path.trim_end_matches('\\').to_owned();
    let (slashes, escaped) = (path.replace('\\', "/"), path.replace('\\', r"\\"));
    vec![path, slashes, escaped]
}

/// `places` in each of their spellings. Python's tools may write a Windows
/// path in lower case, and others only its drive.
fn as_spelled(places: &[(PathBuf, PathBuf)]) -> Vec<(PathBuf, PathBuf)> {
    let mut out = Vec::new();
    for (from, to) in places {
        for (from, to) in spellings(from).into_iter().zip(spellings(to)) {
            if cfg!(windows) {
                let drive = from[..1].to_lowercase() + &from[1..];
                out.push((drive.into(), to.clone().into()));
                out.push((from.to_lowercase().into(), to.clone().into()));
            }
            out.push((from.into(), to.into()));
        }
    }
    out
}

/// Writes `text` over the file at `at`, though it be read-only.
fn overwrite(at: &Path, text: &str) -> std::io::Result<()> {
    let mut mode = fs::metadata(at)?.permissions();
    if mode.readonly() {
        #[allow(clippy::permissions_set_readonly_false)]
        mode.set_readonly(false);
        fs::set_permissions(at, mode)?;
    }
    fs::write(at, text)
}

/// Whether other code can be what the file at `path` needs.
fn is_code(path: &Path) -> bool {
    path.extension().and_then(OsStr::to_str).is_some_and(|e| {
        [
            "js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx", "vue", "svelte", "py",
        ]
        .contains(&e)
    })
}

/// Whether `dir` is where cargo builds: it marks it as a cache.
fn is_cargo_output(dir: &Path) -> bool {
    dir.file_name() == Some(OsStr::new("target"))
        && (dir.join("CACHEDIR.TAG").is_file() || dir.join("spul").is_dir())
}

/// The path without links of what `path` names, which may be a link itself
/// or not be there.
fn plain_after_links(path: &Path) -> PathBuf {
    let beside = |p: &Path| Some(real(p.parent()?).ok()?.join(p.file_name()?));
    beside(path)
        .or_else(|| real(path).ok())
        .unwrap_or_else(|| plain(path))
}

/// `path` with each `..` taken with what is before it.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

/// The path of `path` without links, as people and tools write it.
fn real(path: &Path) -> std::io::Result<PathBuf> {
    let real = fs::canonicalize(path)?;
    if !cfg!(windows) {
        return Ok(real);
    }
    // Windows gives `\\?\C:\app`, which `cmd` and others cannot work in.
    let text = real.to_string_lossy();
    Ok(match text.strip_prefix(r"\\?\") {
        Some(share) if share.starts_with(r"UNC\") => format!(r"\\{}", &share[4..]).into(),
        Some(plain) if plain.as_bytes().get(1) == Some(&b':') => plain.into(),
        _ => real,
    })
}

/// The directory of the copy that stands for a drive or a share: `C` for
/// `C:`, and `server-share` for `\\server\share`.
fn drive_name(drive: &OsStr) -> OsString {
    let drive = drive.to_string_lossy();
    let parts = drive.split(|c: char| "\\/:?".contains(c));
    let parts: Vec<_> = parts.filter(|p| !p.is_empty()).collect();
    parts.join("-").into()
}

/// What is as good as a link at `at` to the file `to`, for where Windows
/// lets only some people make one: another name of the same file, so what is
/// written through either is seen through both.
fn stand_in(at: &Path, to: &Path, base: &Path) -> std::io::Result<()> {
    let done = if to.starts_with(base) {
        fs::hard_link(to, at)
    } else {
        // Never a name of what is no copy: it could be written to.
        fs::copy(to, at).map(drop)
    };
    match done {
        // A link to nothing cannot be told from no link.
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

fn entries(dir: &Path) -> ToolResult<Vec<fs::DirEntry>> {
    fs::read_dir(dir)
        .and_then(Iterator::collect)
        .map_err(|e| io(dir, &e))
}

fn kind(entry: &fs::DirEntry) -> ToolResult<fs::FileType> {
    entry.file_type().map_err(|e| io(&entry.path(), &e))
}

fn make(dir: &Path) -> ToolResult<()> {
    fs::create_dir_all(dir).map_err(|e| io(dir, &e))
}

fn io(path: &Path, e: &std::io::Error) -> ToolError {
    ToolError::Internal(format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_stands_in_for_a_link_stays_in_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        let at = |p: &str| dir.path().join(p);
        let base = at("copy");
        fs::create_dir(&base).unwrap();
        for file in ["copy/one.js", "outside.js"] {
            fs::write(at(file), "old").unwrap();
        }
        let read = |p: &str| fs::read_to_string(at(p)).unwrap();

        stand_in(&at("copy/two.js"), &at("copy/one.js"), &base).unwrap();
        overwrite(&at("copy/two.js"), "new").unwrap();
        assert_eq!(read("copy/one.js"), "new");
        overwrite(&at("copy/one.js"), "newer").unwrap();
        assert_eq!(read("copy/two.js"), "newer");

        stand_in(&at("copy/out.js"), &at("outside.js"), &base).unwrap();
        overwrite(&at("copy/out.js"), "new").unwrap();
        assert_eq!(read("outside.js"), "old");

        stand_in(&at("copy/lost.js"), &at("copy/gone.js"), &base).unwrap();
        assert!(!at("copy/lost.js").exists());
    }

    #[test]
    fn each_drive_and_share_has_a_directory_of_its_own() {
        let name = |drive: &str| drive_name(OsStr::new(drive));
        assert_eq!(name("C:"), "C");
        assert_eq!(name(r"\\server\share"), "server-share");
    }

    #[cfg(windows)]
    #[test]
    fn a_copy_needs_no_right_to_make_links() {
        use std::os::windows::fs::symlink_file;
        let dir = tempfile::tempdir().unwrap();
        let at = |p: &str| dir.path().join(p);
        for made in ["repo", "out/lib"] {
            fs::create_dir_all(at(made)).unwrap();
        }
        for file in ["repo/one.js", "out/two.js", "out/lib/three.js"] {
            fs::write(at(file), "old").unwrap();
        }
        // Each comes before what it leads to, and through another link.
        symlink_file("b.js", at("repo/a.js")).unwrap();
        symlink_file("one.js", at("repo/b.js")).unwrap();
        symlink_file("d.js", at("repo/c.js")).unwrap();
        symlink_file(at("out/two.js"), at("repo/d.js")).unwrap();
        symlink_file("gone.js", at("repo/lost.js")).unwrap();
        junction::create(at("out/lib"), at("repo/lib")).unwrap();

        let until = Instant::now() + Duration::from_secs(60);
        let refused: Symlink = |_, _| Err(ErrorKind::PermissionDenied.into());
        let copy = Copy::with(&at("repo"), until, refused).unwrap();
        for (written, seen) in [("one.js", "a.js"), ("c.js", "d.js")] {
            copy.write(written, "new").unwrap();
            assert_eq!(copy.read(seen).unwrap(), "new", "{seen}");
        }
        copy.write("lib/three.js", "new").unwrap();
        assert!(!copy.root().join("lost.js").exists());
        for file in ["repo/one.js", "out/two.js", "out/lib/three.js"] {
            assert_eq!(fs::read_to_string(at(file)).unwrap(), "old", "{file}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_whole_drive_is_named_like_any_directory() {
        let places = as_spelled(&[(r"D:\".into(), r"C:\copy\D".into())]);
        for named in [r"D:\src", r"d:\src"] {
            assert_eq!(moved(named, &places), r"C:\copy\D\src");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_path_is_written_as_people_write_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = real(dir.path()).unwrap();
        assert!(!path.to_string_lossy().starts_with(r"\\"), "{path:?}");
        assert_eq!(
            fs::canonicalize(&path).unwrap(),
            fs::canonicalize(dir.path()).unwrap()
        );
    }
}
