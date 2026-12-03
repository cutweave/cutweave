// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading font folders (feature `system`): the scan, its cached index and the background
//! catalog. Not wasm: it reads files and starts threads.
//!
//! **The cached index.** A scan lists the font files of its folders (path, size, modification
//! time) and parses only those that differ from the index kept in the [`IndexStore`] (the
//! editor keeps it in `cache.sqlite`, via `cutweave-cache`). A warm scan therefore costs one
//! directory walk plus decoding the index; a cold one parses every file, on several threads.
//! An index that cannot be read, or that is from another version, is ignored and rebuilt.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::{FaceRecord, FontDb, FontError, FontSource, face_count, face_record};

/// Version of the index layout; an index of another version is discarded.
pub const INDEX_VERSION: u32 = 1;

const EXTENSIONS: &[&str] = &["ttf", "otf", "ttc", "otc"];

/// Where a scan keeps its index between runs.
pub trait IndexStore: Send + Sync {
    /// The blob saved under `key`.
    fn load(&self, key: &str) -> Option<Vec<u8>>;
    /// Saves `blob` under `key`, replacing the old one. Failures are the store's to log: the
    /// next scan just starts cold.
    fn save(&self, key: &str, blob: &[u8]);
}

/// An [`IndexStore`] in memory (tests, and callers without a cache database).
#[derive(Debug, Default)]
pub struct MemoryStore(Mutex<HashMap<String, Vec<u8>>>);

impl IndexStore for MemoryStore {
    fn load(&self, key: &str) -> Option<Vec<u8>> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .cloned()
    }

    fn save(&self, key: &str, blob: &[u8]) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key.to_owned(), blob.to_vec());
    }
}

/// What a scan did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanReport {
    /// Font files found.
    pub files: usize,
    /// Faces added.
    pub faces: usize,
    /// Files parsed (not found in the index).
    pub parsed: usize,
    /// Files whose faces came from the index.
    pub reused: usize,
    /// Files that are not fonts or could not be read; they are remembered so they are not
    /// parsed again.
    pub unreadable: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct FileEntry {
    path: String,
    size: u64,
    mtime_ns: u64,
    /// Empty for a file that is not a font.
    faces: Vec<FaceRecord>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Index {
    version: u32,
    files: Vec<FileEntry>,
}

fn mtime_ns(meta: &fs::Metadata) -> u64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| u64::try_from(d.as_nanos()).ok())
        .unwrap_or(0)
}

fn is_font_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Font files below `dir`, sorted (so a scan never depends on the OS's listing order).
fn list_files(dir: &Path, out: &mut Vec<(PathBuf, u64, u64)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            list_files(&path, out);
        } else if meta.is_file() && is_font_file(&path) {
            out.push((path, meta.len(), mtime_ns(&meta)));
        }
    }
}

fn parse_file(path: &Path) -> Vec<FaceRecord> {
    let Ok(data) = fs::read(path) else {
        return Vec::new();
    };
    (0..face_count(&data))
        .filter_map(|i| face_record(&data, i).ok())
        .collect()
}

/// The index key of a folder set.
fn index_key(dirs: &[PathBuf]) -> String {
    let mut sorted: Vec<String> = dirs
        .iter()
        .map(|d| d.to_string_lossy().replace('\\', "/"))
        .collect();
    sorted.sort();
    format!(
        "fonts.v{INDEX_VERSION}.{}",
        blake3::hash(sorted.join("\n").as_bytes()).to_hex()
    )
}

/// The folders the operating system keeps fonts in (the user's and the machine's).
#[must_use]
pub fn system_dirs() -> Vec<PathBuf> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut dirs = Vec::new();
    if cfg!(windows) {
        if let Some(w) = env("WINDIR").or_else(|| env("SystemRoot")) {
            dirs.push(w.join("Fonts"));
        }
        if let Some(l) = env("LOCALAPPDATA") {
            dirs.push(l.join("Microsoft").join("Windows").join("Fonts"));
        }
    } else if cfg!(target_os = "macos") {
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        dirs.push(PathBuf::from("/Library/Fonts"));
        if let Some(h) = env("HOME") {
            dirs.push(h.join("Library").join("Fonts"));
        }
    } else {
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
        if let Some(h) = env("HOME") {
            dirs.push(h.join(".fonts"));
            dirs.push(h.join(".local").join("share").join("fonts"));
        }
        if let Some(x) = env("XDG_DATA_HOME") {
            dirs.push(x.join("fonts"));
        }
    }
    dirs.retain(|d| d.is_dir());
    dirs.sort();
    dirs.dedup();
    dirs
}

/// Parses `files` on several threads; the result is in the order of `files`.
fn parse_all(files: &[(PathBuf, u64, u64)]) -> Vec<FileEntry> {
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .clamp(1, 8);
    let chunk = files.len().div_ceil(threads).max(1);
    let mut out: Vec<FileEntry> = Vec::with_capacity(files.len());
    std::thread::scope(|scope| {
        let handles: Vec<_> = files
            .chunks(chunk)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .map(|(path, size, mtime)| FileEntry {
                            path: path.to_string_lossy().into_owned(),
                            size: *size,
                            mtime_ns: *mtime,
                            faces: parse_file(path),
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        for h in handles {
            if let Ok(part) = h.join() {
                out.extend(part);
            }
        }
    });
    out
}

impl FontDb {
    /// Adds the fonts below `dirs` as `source`, using and refreshing the index in `store`.
    pub fn add_dirs(
        &mut self,
        dirs: &[PathBuf],
        source: FontSource,
        store: Option<&dyn IndexStore>,
    ) -> ScanReport {
        let mut found: Vec<(PathBuf, u64, u64)> = Vec::new();
        for dir in dirs {
            list_files(dir, &mut found);
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found.dedup_by(|a, b| a.0 == b.0);

        let key = index_key(dirs);
        let cached: HashMap<String, FileEntry> = store
            .and_then(|s| s.load(&key))
            .and_then(|blob| serde_json::from_slice::<Index>(&blob).ok())
            .filter(|i| i.version == INDEX_VERSION)
            .map_or_else(HashMap::new, |i| {
                i.files.into_iter().map(|f| (f.path.clone(), f)).collect()
            });

        let mut report = ScanReport {
            files: found.len(),
            ..ScanReport::default()
        };
        let mut entries: Vec<FileEntry> = Vec::with_capacity(found.len());
        let mut stale: Vec<(PathBuf, u64, u64)> = Vec::new();
        for (path, size, mtime) in found {
            match cached.get(path.to_string_lossy().as_ref()) {
                Some(c) if c.size == size && c.mtime_ns == mtime => {
                    report.reused += 1;
                    entries.push(c.clone());
                }
                _ => stale.push((path, size, mtime)),
            }
        }
        report.parsed = stale.len();
        let changed = !stale.is_empty() || cached.len() != entries.len();
        entries.extend(parse_all(&stale));
        if let (true, Some(store)) = (changed, store) {
            entries.sort_by(|a, b| a.path.cmp(&b.path));
            let index = Index {
                version: INDEX_VERSION,
                files: entries.clone(),
            };
            if let Ok(blob) = serde_json::to_vec(&index) {
                store.save(&key, &blob);
            }
        }
        report.unreadable = entries.iter().filter(|e| e.faces.is_empty()).count();
        let records = entries.into_iter().flat_map(|e| {
            let path = PathBuf::from(e.path);
            e.faces.into_iter().map(move |f| (f, path.clone()))
        });
        report.faces = self.add_file_records(records, source);
        report
    }

    /// Adds the operating system's fonts ([`system_dirs`]).
    pub fn add_system(&mut self, store: Option<&dyn IndexStore>) -> ScanReport {
        self.add_dirs(&system_dirs(), FontSource::System, store)
    }

    /// Adds every face of one font file (not through the index).
    ///
    /// # Errors
    /// [`FontError::Io`] when the file cannot be read, [`FontError::Parse`] when it is not a font.
    pub fn add_file(&mut self, path: &Path, source: FontSource) -> Result<usize, FontError> {
        let data = fs::read(path).map_err(|e| FontError::Io {
            path: path.display().to_string(),
            message: e.to_string(),
        })?;
        let mut records = Vec::new();
        for index in 0..face_count(&data) {
            records.push((face_record(&data, index)?, path.to_path_buf()));
        }
        Ok(self.add_file_records(records, source))
    }
}

/// The bundled font folder: `CUTWEAVE_FONTS_DIR`, else `assets/fonts` or `fonts` next to the
/// executable (an installed app), else the checkout's `assets/fonts` (development).
#[must_use]
pub fn bundled_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(d) = std::env::var_os("CUTWEAVE_FONTS_DIR") {
        candidates.push(PathBuf::from(d));
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        candidates.push(dir.join("assets").join("fonts"));
        candidates.push(dir.join("fonts"));
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts"));
    candidates.into_iter().find(|d| d.is_dir())
}

/// The fonts of the process: the bundled set, loaded at once, and the system fonts, scanned in
/// the background. [`snapshot`](Self::snapshot) never blocks; it shows what is known so far.
///
/// **Waiting for the scan (#429).** Until the scan publishes, text that names a system family,
/// or any text on a machine without the bundled set, is laid out with fewer fonts than it will
/// be a moment later. A render that must not depend on that moment (an agent's frame, an
/// export) waits for it with [`wait_scanned`](Self::wait_scanned); the preview never waits and
/// watches [`generation`](Self::generation) to draw its frame again once the set grew.
#[derive(Debug)]
pub struct FontCatalog {
    db: RwLock<Arc<FontDb>>,
    scanning: AtomicBool,
    /// Grows by one every time a scan publishes.
    generation: AtomicU64,
    /// Guards the change of `scanning` to `false`, so a waiter cannot miss it.
    done: Mutex<()>,
    finished: Condvar,
}

impl FontCatalog {
    /// A catalog holding the fonts of `bundled` (when given) and nothing else yet.
    #[must_use]
    pub fn new(bundled: Option<&Path>, store: Option<&dyn IndexStore>) -> Arc<FontCatalog> {
        let mut db = FontDb::new();
        if let Some(dir) = bundled {
            db.add_dirs(&[dir.to_path_buf()], FontSource::Bundled, store);
        }
        Arc::new(FontCatalog {
            db: RwLock::new(Arc::new(db)),
            scanning: AtomicBool::new(false),
            generation: AtomicU64::new(0),
            done: Mutex::new(()),
            finished: Condvar::new(),
        })
    }

    /// The fonts known now.
    #[must_use]
    pub fn snapshot(&self) -> Arc<FontDb> {
        Arc::clone(&self.db.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// Whether a background scan is running.
    #[must_use]
    pub fn is_scanning(&self) -> bool {
        self.scanning.load(Ordering::Acquire)
    }

    /// How many times a scan has published a new set: a change means
    /// [`snapshot`](Self::snapshot) holds more fonts than before. One atomic load.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Blocks until no scan is running, at most `timeout`; whether none is. Returns at once
    /// when no scan was started.
    pub fn wait_scanned(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut guard = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        while self.is_scanning() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            guard = self
                .finished
                .wait_timeout(guard, left)
                .map_or_else(|e| e.into_inner().0, |(g, _)| g);
        }
        true
    }

    /// Scans `dirs` as system fonts on a new thread and publishes the result when done. A scan
    /// that is already running is not started twice (the handle then reports an empty scan).
    pub fn scan_async(
        self: &Arc<Self>,
        dirs: Vec<PathBuf>,
        store: Option<Arc<dyn IndexStore>>,
    ) -> JoinHandle<ScanReport> {
        self.scan_with(move |db| db.add_dirs(&dirs, FontSource::System, store.as_deref()))
    }

    /// Runs `scan` on a new thread over a copy of the fonts known now, then publishes what it
    /// made of them: [`scan_async`](Self::scan_async) with the work given (tests use it to
    /// hold a scan open). The scan is marked running before this returns. A scan that is
    /// already running is not started twice (the handle then reports an empty scan).
    pub fn scan_with(
        self: &Arc<Self>,
        scan: impl FnOnce(&mut FontDb) -> ScanReport + Send + 'static,
    ) -> JoinHandle<ScanReport> {
        let this = Arc::clone(self);
        if this.scanning.swap(true, Ordering::AcqRel) {
            return std::thread::spawn(ScanReport::default);
        }
        std::thread::spawn(move || {
            let mut db = (*this.snapshot()).clone();
            // A panicking scan still ends: whoever waits for it must not wait in vain.
            let report = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| scan(&mut db)))
                .unwrap_or_default();
            *this.db.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(db);
            this.generation.fetch_add(1, Ordering::AcqRel);
            {
                let _guard = this.done.lock().unwrap_or_else(PoisonError::into_inner);
                this.scanning.store(false, Ordering::Release);
            }
            this.finished.notify_all();
            report
        })
    }
}
