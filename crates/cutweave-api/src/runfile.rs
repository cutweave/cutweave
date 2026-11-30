// SPDX-License-Identifier: GPL-3.0-or-later
//! The run-file `~/.cutweave/run/<pid>.json` (arch §6, WP-1I.01).
//!
//! It tells local clients (CLI, MCP proxy) how to attach: port, pid and the **agent** tokens.
//! It never contains the UI credential. It is created with user-only permissions (POSIX
//! `0600`; on Windows the DACL is reduced to the current user), removed on exit, and stale
//! files left by a crashed engine are ignored by [`RunFile::discover`] and reaped at startup.
//!
//! Restricting a file on Windows used to start `whoami` and `icacls`, seconds on a busy machine
//! (issues #143, #232); it is now one set of Win32 calls in this process. [`RunFile::prepare`]
//! still makes the folder and the empty file ahead of the first write, on a spare thread while
//! the engine starts, so the write that precedes the ready line only fills the file.

use std::{
    collections::HashMap,
    fmt, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
};

use serde::{Deserialize, Serialize};

/// One agent token entry.
#[derive(Clone, Serialize, Deserialize)]
pub struct RunFileToken {
    /// The label (`cli`, `mcp`).
    pub label: String,
    /// The secret.
    pub token: String,
}

impl fmt::Debug for RunFileToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunFileToken")
            .field("label", &self.label)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// Which kind of engine wrote a run-file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    /// A desktop app's engine (it has a window, so it has a "last focused" time).
    Gui,
    /// A script's or service's engine (no UI credential).
    #[default]
    Headless,
}

impl RunMode {
    /// `gui` or `headless`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            RunMode::Gui => "gui",
            RunMode::Headless => "headless",
        }
    }
}

/// The project an engine has open, as the run-file records it (WP-1J.04).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFileProject {
    /// The project's name (from its document).
    pub name: String,
    /// The project folder.
    pub path: String,
}

impl RunFileProject {
    /// A project known only by its path; the name is the folder's name (the path of a
    /// `.cutweave` document stands for its folder).
    #[must_use]
    pub fn from_path(path: &str) -> RunFileProject {
        let p = Path::new(path);
        let folder = if p.extension().is_some_and(|e| e == "cutweave") {
            p.parent().unwrap_or(p)
        } else {
            p
        };
        let name = folder
            .file_name()
            .map_or_else(|| path.to_owned(), |n| n.to_string_lossy().into_owned());
        RunFileProject {
            name,
            path: folder.to_string_lossy().into_owned(),
        }
    }

    /// Whether `wanted` names this project: its name or its folder's name (case-insensitive),
    /// or its folder or its document, given as a path.
    #[must_use]
    pub fn matches(&self, wanted: &str) -> bool {
        let wanted = wanted.trim();
        if wanted.is_empty() {
            return false;
        }
        let mine = Path::new(&self.path);
        if self.name.eq_ignore_ascii_case(wanted)
            || mine
                .file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(wanted))
        {
            return true;
        }
        let wanted = Path::new(wanted);
        let same = |a: &Path, b: &Path| match (fs::canonicalize(a), fs::canonicalize(b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => same_text(a, b),
        };
        same(wanted, mine) || wanted.parent().is_some_and(|dir| same(dir, mine))
    }
}

/// Paths compared as text when they cannot be resolved (separators and case folded: the
/// filesystems of Windows and macOS ignore case).
fn same_text(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

/// Reads `project` as an object, or (run-files before WP-1J.04) as a bare path.
fn project_field<'de, D>(d: D) -> Result<Option<RunFileProject>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Field {
        Full(RunFileProject),
        Path(String),
    }
    Ok(Option::<Field>::deserialize(d)?.map(|f| match f {
        Field::Full(p) => p,
        Field::Path(path) => RunFileProject::from_path(&path),
    }))
}

/// The run-file's JSON content.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RunFileContents {
    /// Engine process id.
    pub pid: u32,
    /// The loopback port the server listens on.
    pub port: u16,
    /// Agent tokens (never the UI credential).
    pub agent_tokens: Vec<RunFileToken>,
    /// The open project, if any (kept current as projects are opened and closed).
    #[serde(default, deserialize_with = "project_field")]
    pub project: Option<RunFileProject>,
    /// `gui` for a desktop app's engine (it has a UI credential), else `headless`.
    #[serde(default)]
    pub mode: RunMode,
    /// GUI engines: when the window last gained focus, milliseconds since the Unix epoch.
    /// Absent until it has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focused_at: Option<u64>,
    /// Start time, seconds since the Unix epoch.
    pub started: u64,
    /// Engine version.
    pub version: String,
    /// Name of the shared-memory frame ring (arrives with WP-1I.05).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shm: Option<String>,
}

/// A written run-file; remove it with [`RunFile::remove`].
#[derive(Debug)]
pub struct RunFile {
    path: PathBuf,
}

impl RunFile {
    /// `~/.cutweave/run`, or `None` when no home directory is known.
    #[must_use]
    pub fn default_dir() -> Option<PathBuf> {
        let home = std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))?;
        Some(PathBuf::from(home).join(".cutweave").join("run"))
    }

    /// Writes `<dir>/<pid>.json` with user-only permissions.
    ///
    /// The write is atomic: the content goes to a private `<pid>.tmp` first and is renamed over
    /// the run-file, so a reader sees the old file or the new one, never none or half of one
    /// (engines rewrite their run-file as the focus and the project change).
    ///
    /// Fails closed: if the permissions cannot be restricted, the file is removed and an
    /// error returned, so a token is never left readable by other users.
    pub fn write(dir: &Path, contents: &RunFileContents) -> io::Result<RunFile> {
        create_private_dir(dir)?;
        let path = dir.join(format!("{}.json", contents.pid));
        let tmp = dir.join(format!("{}.tmp", contents.pid));
        let mut file = if let Some(prepared) = take_prepared(&tmp) {
            prepared
        } else {
            let _ = fs::remove_file(&tmp);
            create_private_file(&tmp)?
        };
        let result = serde_json::to_vec_pretty(contents)
            .map_err(io::Error::other)
            .and_then(|bytes| file.write_all(&bytes))
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(e) = result.and_then(|()| replace_file(&tmp, &path)) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(RunFile { path })
    }

    /// Makes this process's first [`write`](Self::write) into `dir` fast: creates the folder and
    /// the private, still empty `<pid>.tmp` the write fills (both touch the disk, and on Windows
    /// the file's DACL is replaced). Call it early, on a spare thread: a write that comes while the
    /// preparation still runs waits for it and uses its file. Failures are left to the write,
    /// which tries again (and reports them).
    pub fn prepare(dir: &Path) {
        let tmp = dir.join(format!("{}.tmp", std::process::id()));
        let cell = Arc::new(Mutex::new(None));
        // Held until the file is ready: a write that takes the cell meanwhile waits on it.
        let mut slot = lock(&cell);
        {
            let mut prepared = lock(&PREPARED);
            // Prepared already, or written: a write may be using `<pid>.tmp` right now.
            if prepared.contains_key(&tmp) {
                return;
            }
            prepared.insert(tmp.clone(), Some(Arc::clone(&cell)));
        }
        let made = create_private_dir(dir).and_then(|()| {
            let _ = fs::remove_file(&tmp);
            create_private_file(&tmp)
        });
        match made {
            Ok(file) => *slot = Some(file),
            Err(e) => {
                tracing::debug!(error = %e, dir = %dir.display(), "cannot prepare the run-file");
            }
        }
    }

    /// Drops what [`prepare`](Self::prepare) made in `dir` when no run-file will be written
    /// after all (the engine failed to start): removes the empty `<pid>.tmp`.
    pub fn discard_prepared(dir: &Path) {
        let tmp = dir.join(format!("{}.tmp", std::process::id()));
        if take_prepared(&tmp).is_some() {
            let _ = fs::remove_file(&tmp);
        }
    }

    /// Reads the run-file at `path`, applies `change` and writes it back atomically. A
    /// run-file that is gone (the engine is stopping) is not recreated; `change` returns
    /// whether anything changed (nothing is written otherwise).
    pub fn update(
        path: &Path,
        change: impl FnOnce(&mut RunFileContents) -> bool,
    ) -> io::Result<()> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let mut contents: RunFileContents =
            serde_json::from_str(&text).map_err(io::Error::other)?;
        if !change(&mut contents) {
            return Ok(());
        }
        let dir = path
            .parent()
            .ok_or_else(|| io::Error::other("the run-file has no folder"))?;
        RunFile::write(dir, &contents).map(|_| ())
    }

    /// The file's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Deletes the file (idempotent).
    pub fn remove(&self) {
        let _ = fs::remove_file(&self.path);
    }

    /// Run-files in `dir` whose engine is still alive (a `kill -9` leaves a stale file whose
    /// pid is dead; those are ignored). Unreadable or malformed files are ignored too.
    #[must_use]
    pub fn discover(dir: &Path) -> Vec<RunFileContents> {
        let mut found: Vec<RunFileContents> = entries(dir)
            .into_iter()
            .filter_map(|(_, pid)| {
                let text = fs::read_to_string(dir.join(format!("{pid}.json"))).ok()?;
                let c: RunFileContents = serde_json::from_str(&text).ok()?;
                (c.pid == pid && process_alive(pid)).then_some(c)
            })
            .collect();
        found.sort_by_key(|c| c.pid);
        found
    }

    /// Removes run-files whose engine is dead (and the `<pid>.tmp` such an engine prepared or
    /// was writing); returns how many run-files were removed. On Windows every pid checked
    /// costs a `tasklist`, so the server reaps in the background.
    #[must_use]
    pub fn reap_stale(dir: &Path) -> usize {
        entries_with(dir, &["json", "tmp"])
            .into_iter()
            .filter(|(_, pid)| *pid != std::process::id() && !process_alive(*pid))
            .filter(|(path, _)| fs::remove_file(path).is_ok())
            .filter(|(path, _)| path.extension().is_some_and(|e| e == "json"))
            .count()
    }
}

/// A run-file being prepared ([`RunFile::prepare`]): the cell is locked while the file is made,
/// then holds it until the first write takes it.
type Prepared = Arc<Mutex<Option<fs::File>>>;

/// Preparations by `<pid>.tmp` path; `None` once a write (or a discard) took the path over, so
/// a preparation that comes late never touches a temp file a write is using.
static PREPARED: LazyLock<Mutex<HashMap<PathBuf, Option<Prepared>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes `tmp` over for a write (or a discard): its prepared file, after waiting for a
/// preparation that still runs, or `None`.
fn take_prepared(tmp: &Path) -> Option<fs::File> {
    let cell = lock(&PREPARED).insert(tmp.to_path_buf(), None).flatten()?;
    lock(&cell).take()
}

/// Renames `from` over `to`. On Windows a reader that has the target open can make the first
/// attempts fail; they are retried for a moment.
fn replace_file(from: &Path, to: &Path) -> io::Result<()> {
    let mut last = None;
    for attempt in 0..20 {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => last = Some(e),
        }
        std::thread::sleep(std::time::Duration::from_millis(5 * (attempt + 1)));
    }
    Err(last.unwrap_or_else(|| io::Error::other("cannot replace the run-file")))
}

/// `<pid>.json` files in `dir` as `(path, pid)`.
fn entries(dir: &Path) -> Vec<(PathBuf, u32)> {
    entries_with(dir, &["json"])
}

/// `<pid>.<ext>` files in `dir` with one of `extensions`, as `(path, pid)`.
fn entries_with(dir: &Path, extensions: &[&str]) -> Vec<(PathBuf, u32)> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };
    read.filter_map(Result::ok)
        .filter_map(|e| {
            let path = e.path();
            let ext = path.extension()?.to_str()?;
            if !extensions.contains(&ext) {
                return None;
            }
            let pid = path.file_stem()?.to_str()?.parse::<u32>().ok()?;
            Some((path, pid))
        })
        .collect()
}

/// Whether a process with `pid` exists.
#[must_use]
pub fn process_alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    alive_impl(pid)
}

#[cfg(unix)]
fn alive_impl(pid: u32) -> bool {
    if Path::new("/proc/self").exists() {
        return Path::new(&format!("/proc/{pid}")).exists();
    }
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(windows)]
fn alive_impl(pid: u32) -> bool {
    let Ok(out) = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .output()
    else {
        // Cannot tell: treat as alive so a live engine's file is never reaped.
        return true;
    };
    String::from_utf8_lossy(&out.stdout).contains(&format!("\"{pid}\""))
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
fn create_private_file(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(windows)]
fn create_private_file(path: &Path) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    // The file is still empty here, so nothing secret is exposed while the DACL is replaced.
    if let Err(e) = restrict_to_current_user(path) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(e);
    }
    Ok(file)
}

/// Replaces the DACL with a single full-control entry for the current user and protects it, so
/// nothing is inherited from the folder: the run-file holds a port, a pid and the agent tokens,
/// and only this user may read or write it.
///
/// This is what `icacls /inheritance:r /grant:r *<sid>:F` did until issue #232. It cost a
/// `whoami` and an `icacls` child process per file, which on a busy machine was most of the
/// server's share of the time before the engine's ready line, so it is done here instead.
#[cfg(windows)]
#[allow(unsafe_code)]
fn restrict_to_current_user(path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::{
        Foundation::{CloseHandle, ERROR_SUCCESS, GetLastError, HANDLE},
        Security::{
            ACCESS_ALLOWED_ACE, ACL, ACL_REVISION, AddAccessAllowedAce,
            Authorization::{SE_FILE_OBJECT, SetNamedSecurityInfoW},
            DACL_SECURITY_INFORMATION, GetLengthSid, GetTokenInformation, InitializeAcl,
            PROTECTED_DACL_SECURITY_INFORMATION, TOKEN_QUERY, TOKEN_USER, TokenUser,
        },
        Storage::FileSystem::FILE_ALL_ACCESS,
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    let wide: Vec<u16> = path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: every buffer the calls below write into is owned here and outlives the block, and
    // each is aligned for what is read out of it: `user` is a `u64` vector, so the `TOKEN_USER`
    // Windows writes into it is pointer-aligned, and `entry` is a `u32` vector, so the `ACL` is
    // DWORD-aligned as the API requires. Both are sized from the length Windows itself asked
    // for, and the SID that `sid` points at lives inside `user`, so it stays valid for the whole
    // block, including after the token handle is closed. That handle is the one resource the
    // block owns: it is closed on the line after its last use, on the success and the failure
    // path alike, and nothing else here allocates, so no path out of the block leaks (there is
    // nothing to free: the DACL is copied into the file's security descriptor by
    // `SetNamedSecurityInfoW`, which allocates nothing for us). Every call's failure is taken
    // from `GetLastError` (or, for the last one, its own return) and leaves the block at once,
    // so a half-built ACL is never applied; the caller then removes the file it could not
    // restrict, which is why a failure here is safe as well as sound.
    let failed: Option<(&'static str, u32)> = unsafe {
        'win32: {
            let mut token: HANDLE = std::ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) == 0 {
                break 'win32 Some(("OpenProcessToken", GetLastError()));
            }
            // The first call only reports the size the user entry needs.
            let mut needed = 0u32;
            let _ = GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &raw mut needed);
            let mut user = vec![0u64; (needed as usize).div_ceil(size_of::<u64>()).max(1)];
            let read = GetTokenInformation(
                token,
                TokenUser,
                user.as_mut_ptr().cast(),
                needed,
                &raw mut needed,
            );
            let why = GetLastError();
            CloseHandle(token);
            if read == 0 {
                break 'win32 Some(("GetTokenInformation", why));
            }
            let sid = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            // Room for the ACL header and one access-allowed entry: the entry's fixed part
            // already counts a DWORD of its SID, so only the rest of the SID is added.
            let size = size_of::<ACL>() + size_of::<ACCESS_ALLOWED_ACE>() - size_of::<u32>()
                + GetLengthSid(sid) as usize;
            let mut entry = vec![0u32; size.div_ceil(size_of::<u32>())];
            let acl = entry.as_mut_ptr().cast::<ACL>();
            #[allow(clippy::cast_possible_truncation)]
            if InitializeAcl(acl, size as u32, ACL_REVISION) == 0 {
                break 'win32 Some(("InitializeAcl", GetLastError()));
            }
            if AddAccessAllowedAce(acl, ACL_REVISION, FILE_ALL_ACCESS, sid) == 0 {
                break 'win32 Some(("AddAccessAllowedAce", GetLastError()));
            }
            // `PROTECTED_DACL_SECURITY_INFORMATION` is `/inheritance:r`: the folder's entries
            // are not merged in, so this one entry is the whole DACL.
            let set = SetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                acl,
                std::ptr::null(),
            );
            (set != ERROR_SUCCESS).then_some(("SetNamedSecurityInfoW", set))
        }
    };
    match failed {
        None => Ok(()),
        Some((call, code)) => Err(io::Error::other(format!(
            "{call} failed to restrict the run-file (Windows error {code})"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(pid: u32) -> RunFileContents {
        RunFileContents {
            pid,
            port: 1234,
            agent_tokens: vec![RunFileToken {
                label: "cli".into(),
                token: "t".repeat(64),
            }],
            project: None,
            mode: RunMode::Headless,
            focused_at: None,
            started: 1,
            version: "0".into(),
            shm: None,
        }
    }

    #[test]
    fn write_discover_remove_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let rf = RunFile::write(dir.path(), &sample(std::process::id())).unwrap();
        let found = RunFile::discover(dir.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].port, 1234);
        rf.remove();
        assert!(RunFile::discover(dir.path()).is_empty());
    }

    #[test]
    fn stale_file_is_ignored_and_reaped() {
        let dir = tempfile::tempdir().unwrap();
        // A pid that cannot belong to a live process.
        let dead = u32::MAX - 1;
        fs::write(
            dir.path().join(format!("{dead}.json")),
            serde_json::to_vec(&sample(dead)).unwrap(),
        )
        .unwrap();
        fs::write(dir.path().join("garbage.json"), b"{").unwrap();
        // A dead engine's half-written (or prepared) file goes too; it is not a run-file.
        fs::write(dir.path().join(format!("{dead}.tmp")), b"").unwrap();
        assert!(RunFile::discover(dir.path()).is_empty());
        assert_eq!(RunFile::reap_stale(dir.path()), 1);
        assert!(!dir.path().join(format!("{dead}.json")).exists());
        assert!(!dir.path().join(format!("{dead}.tmp")).exists());
    }

    #[test]
    fn the_first_write_fills_the_prepared_file() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        let pid = std::process::id();
        RunFile::prepare(&run);
        let tmp = run.join(format!("{pid}.tmp"));
        assert!(
            tmp.exists(),
            "the folder and the empty private file exist before the write"
        );
        assert_eq!(fs::metadata(&tmp).unwrap().len(), 0);
        // Preparing again while one is ready changes nothing.
        RunFile::prepare(&run);
        let rf = RunFile::write(&run, &sample(pid)).unwrap();
        assert!(!tmp.exists());
        assert_eq!(RunFile::discover(&run)[0].port, 1234);
        rf.remove();
        // Nothing is prepared any more: a discard changes nothing, a write makes its own file.
        RunFile::discard_prepared(&run);
        let again = RunFile::write(&run, &sample(pid)).unwrap();
        assert_eq!(fs::read_dir(&run).unwrap().count(), 1);
        again.remove();
    }

    #[test]
    fn a_discarded_preparation_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        RunFile::prepare(dir.path());
        RunFile::discard_prepared(dir.path());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_write_during_a_preparation_still_leaves_one_run_file() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().to_path_buf();
        let preparing = std::thread::spawn({
            let run = run.clone();
            move || RunFile::prepare(&run)
        });
        let rf = RunFile::write(&run, &sample(std::process::id())).unwrap();
        preparing.join().unwrap();
        // The write used the prepared file, or the preparation came too late and did nothing.
        assert_eq!(fs::read_dir(&run).unwrap().count(), 1);
        assert_eq!(RunFile::discover(&run).len(), 1);
        rf.remove();
    }

    #[test]
    fn a_run_file_from_before_the_project_object_still_reads() {
        let old = r#"{"pid":5,"port":1,"agent_tokens":[],"project":"/work/film.cutweave","started":1,"version":"0"}"#;
        let c: RunFileContents = serde_json::from_str(old).unwrap();
        let p = c.project.unwrap();
        assert_eq!((p.name.as_str(), p.path.as_str()), ("work", "/work"));
        assert_eq!(c.mode, RunMode::Headless);
        assert_eq!(c.focused_at, None);
    }

    #[test]
    fn a_project_matches_by_name_folder_or_document() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("My Film");
        fs::create_dir_all(&folder).unwrap();
        let p = RunFileProject {
            name: "Final Cut".into(),
            path: folder.to_string_lossy().into_owned(),
        };
        assert!(p.matches("final cut") && p.matches("MY FILM"));
        assert!(p.matches(folder.to_str().unwrap()));
        assert!(p.matches(folder.join("project.cutweave").to_str().unwrap()));
        assert!(!p.matches("film") && !p.matches("") && !p.matches(dir.path().to_str().unwrap()));
    }

    #[test]
    fn update_rewrites_in_place_and_never_recreates_a_removed_file() {
        let dir = tempfile::tempdir().unwrap();
        let rf = RunFile::write(dir.path(), &sample(std::process::id())).unwrap();
        RunFile::update(rf.path(), |c| {
            c.focused_at = Some(42);
            true
        })
        .unwrap();
        assert_eq!(RunFile::discover(dir.path())[0].focused_at, Some(42));
        // Nothing but the run-file is left in the folder (no temp file).
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        // No change, no write.
        let before = fs::metadata(rf.path()).unwrap().modified().unwrap();
        RunFile::update(rf.path(), |_| false).unwrap();
        assert_eq!(fs::metadata(rf.path()).unwrap().modified().unwrap(), before);
        rf.remove();
        RunFile::update(rf.path(), |_| true).unwrap();
        assert!(!rf.path().exists());
    }

    #[test]
    fn readers_never_see_a_missing_or_half_written_file_during_rewrites() {
        let dir = tempfile::tempdir().unwrap();
        let rf = RunFile::write(dir.path(), &sample(std::process::id())).unwrap();
        let path = rf.path().to_path_buf();
        let writer = std::thread::spawn(move || {
            for i in 0..25 {
                RunFile::update(&path, |c| {
                    c.focused_at = Some(i);
                    true
                })
                .unwrap();
            }
        });
        while !writer.is_finished() {
            let found = RunFile::discover(dir.path());
            assert_eq!(found.len(), 1, "the run-file vanished during a rewrite");
        }
        writer.join().unwrap();
    }

    /// The security property the run-file depends on, read back from Windows itself: the file's
    /// DACL is exactly one access-allowed entry, for this user's SID, with full control, and the
    /// DACL is protected, so the folder's entries (`Administrators` and `SYSTEM` on a default
    /// profile, among others) are not inherited into it.
    #[cfg(windows)]
    #[test]
    #[allow(unsafe_code)]
    fn the_run_file_dacl_allows_only_the_current_user() {
        use windows_sys::Win32::Security::{
            ACCESS_ALLOWED_ACE, ACL,
            Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT},
            DACL_SECURITY_INFORMATION, GetAce, GetSecurityDescriptorControl, PSECURITY_DESCRIPTOR,
            PSID, SE_DACL_PROTECTED,
        };
        use windows_sys::Win32::{
            Foundation::{ERROR_SUCCESS, LocalFree},
            Storage::FileSystem::FILE_ALL_ACCESS,
        };

        /// `ACCESS_ALLOWED_ACE_TYPE`, which windows-sys does not export.
        const ALLOWED: u8 = 0;

        let dir = tempfile::tempdir().unwrap();
        let rf = RunFile::write(dir.path(), &sample(std::process::id())).unwrap();
        let wide: Vec<u16> = {
            use std::os::windows::ffi::OsStrExt;
            rf.path()
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        };
        // The SID to expect, from outside this crate's own code: `whoami` reports it as text.
        let who = std::process::Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .output()
            .unwrap();
        let expected = String::from_utf8_lossy(&who.stdout)
            .trim()
            .rsplit(',')
            .next()
            .unwrap()
            .trim()
            .trim_matches('"')
            .to_owned();
        assert!(expected.starts_with("S-1-"), "whoami reported no SID");

        // SAFETY: `wide` is a NUL-terminated path that outlives the block. The descriptor
        // `GetNamedSecurityInfoW` allocates is freed with `LocalFree` on every path out, as is
        // the string `ConvertSidToStringSidW` allocates; `dacl` and the ACE pointer point into
        // that descriptor and are read only while it is alive, and only after the call reported
        // success. The ACE is read as an `ACCESS_ALLOWED_ACE` only once its type says it is one.
        let (count, protected, ace_type, flags, mask, sid) = unsafe {
            let mut dacl: *mut ACL = std::ptr::null_mut();
            let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            let got = GetNamedSecurityInfoW(
                wide.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut dacl,
                std::ptr::null_mut(),
                &raw mut sd,
            );
            assert_eq!(got, ERROR_SUCCESS, "cannot read the run-file's DACL");
            assert!(!dacl.is_null(), "the run-file has no DACL");
            let mut control = 0u16;
            let mut revision = 0u32;
            assert_ne!(
                GetSecurityDescriptorControl(sd, &raw mut control, &raw mut revision),
                0
            );
            let count = (*dacl).AceCount;
            let mut ace: *mut std::ffi::c_void = std::ptr::null_mut();
            assert_ne!(GetAce(dacl, 0, &raw mut ace), 0, "the DACL has no entry");
            let header = (*ace.cast::<ACCESS_ALLOWED_ACE>()).Header;
            let allowed = header.AceType == ALLOWED;
            let mask = (*ace.cast::<ACCESS_ALLOWED_ACE>()).Mask;
            let text = if allowed {
                let sid: PSID = (&raw const (*ace.cast::<ACCESS_ALLOWED_ACE>()).SidStart)
                    .cast_mut()
                    .cast();
                let mut out = std::ptr::null_mut();
                assert_ne!(ConvertSidToStringSidW(sid, &raw mut out), 0);
                let mut len = 0;
                while *out.add(len) != 0 {
                    len += 1;
                }
                let text = String::from_utf16_lossy(std::slice::from_raw_parts(out, len));
                LocalFree(out.cast());
                text
            } else {
                String::new()
            };
            LocalFree(sd.cast());
            (
                count,
                control & SE_DACL_PROTECTED != 0,
                header.AceType,
                header.AceFlags,
                mask,
                text,
            )
        };
        rf.remove();

        assert_eq!(count, 1, "the DACL has {count} entries, not one");
        assert!(
            protected,
            "the DACL is not protected, so it inherits entries"
        );
        assert_eq!(ace_type, ALLOWED, "the entry is not access-allowed");
        assert_eq!(
            flags, 0,
            "the entry carries flags (it is inherited or inheritable)"
        );
        assert_eq!(mask, FILE_ALL_ACCESS, "the entry is not full control");
        assert_eq!(sid, expected, "the entry is for another principal");
    }

    #[test]
    fn debug_redacts_tokens() {
        let s = format!("{:?}", sample(1));
        assert!(!s.contains("tttt"));
    }
}
