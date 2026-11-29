// SPDX-License-Identifier: GPL-3.0-or-later
//! [`LoudnessStore`]: loudness readings on disk, keyed by what the reading was taken from
//! (ADR-0047).
//!
//! A reading is derived data, like a proxy or a waveform: it lives in the cache folder, never in
//! the project, and is found again by a key that holds the media's **content hash**. A changed
//! file has another hash and so another key, which is why a stale reading cannot be returned.
//!
//! The store keeps opaque bytes (the engine encodes the reading), one small file per key
//! (`<blake3 of the key>.cwlr`): a magic line, the key, a checksum of the payload, then the
//! payload. Writes go to a temporary file renamed into place, so a reader never sees half a file.
//!
//! **It never fails the caller.** A missing, unwritable or full cache folder makes
//! [`put`](LoudnessStore::put) do nothing (it says `false`); a missing, truncated, altered or
//! foreign file makes [`get`](LoudnessStore::get) answer `None` and removes the file when it can.
//! The caller then measures again, which is always possible.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAGIC: &str = "cutweave-loudness-1";
const EXTENSION: &str = "cwlr";

/// Disambiguates the temporary names of concurrent writers in one process.
static WRITES: AtomicU64 = AtomicU64::new(0);

/// The loudness readings of a cache directory.
#[derive(Clone, Debug)]
pub struct LoudnessStore {
    dir: PathBuf,
}

impl LoudnessStore {
    /// A store in `dir` (created on the first write; it need not exist).
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> LoudnessStore {
        LoudnessStore { dir: dir.into() }
    }

    /// The folder the readings are in.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file(&self, key: &str) -> PathBuf {
        let name = blake3::hash(key.as_bytes()).to_hex();
        self.dir
            .join(format!("{}.{EXTENSION}", &name.as_str()[..32]))
    }

    /// The bytes stored under `key`, or `None` when there are none or the file is not an intact
    /// entry of exactly this key (a damaged file is removed).
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        let path = self.file(key);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    tracing::debug!(path = %path.display(), error = %e, "cannot read a loudness reading");
                }
                return None;
            }
        };
        let payload = parse(&bytes, key);
        if payload.is_none() {
            tracing::debug!(path = %path.display(), "a damaged loudness reading is dropped");
            let _ = std::fs::remove_file(&path);
        }
        payload
    }

    /// Stores `payload` under `key`; `false` when it could not be written (nothing is raised:
    /// the reading is only a shortcut).
    pub fn put(&self, key: &str, payload: &[u8]) -> bool {
        let path = self.file(key);
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            let partial = path.with_extension(format!(
                "{EXTENSION}.{}.{}.part",
                std::process::id(),
                WRITES.fetch_add(1, Ordering::Relaxed)
            ));
            let mut bytes = format!(
                "{MAGIC}\n{key}\n{}\n",
                blake3::hash(payload).to_hex().as_str()
            )
            .into_bytes();
            bytes.extend_from_slice(payload);
            if let Err(e) =
                std::fs::write(&partial, &bytes).and_then(|()| std::fs::rename(&partial, &path))
            {
                let _ = std::fs::remove_file(&partial);
                return Err(e);
            }
            Ok(())
        };
        match write() {
            Ok(()) => true,
            Err(e) => {
                tracing::debug!(path = %path.display(), error = %e, "cannot store a loudness reading");
                false
            }
        }
    }
}

/// The payload of an entry for `key`, when the file is intact.
fn parse(bytes: &[u8], key: &str) -> Option<Vec<u8>> {
    let mut rest = bytes;
    let mut line = || -> Option<&[u8]> {
        let end = rest.iter().position(|b| *b == b'\n')?;
        let (head, tail) = rest.split_at(end);
        rest = &tail[1..];
        Some(head)
    };
    if line()? != MAGIC.as_bytes() || line()? != key.as_bytes() {
        return None;
    }
    let checksum = line()?;
    (checksum == blake3::hash(rest).to_hex().as_str().as_bytes()).then(|| rest.to_vec())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cutweave-loudness-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_reading_comes_back_and_a_missing_one_does_not() {
        let root = dir("roundtrip");
        let store = LoudnessStore::new(root.join("not-made-yet"));
        assert_eq!(store.get("clip|abc"), None, "no folder is a miss");
        assert!(store.put("clip|abc", b"{\"lufs\":-23.5}"));
        assert_eq!(store.get("clip|abc").unwrap(), b"{\"lufs\":-23.5}");
        assert_eq!(store.get("clip|other"), None);
        // A binary payload with newlines survives.
        assert!(store.put("k", b"a\nb\n\0c"));
        assert_eq!(store.get("k").unwrap(), b"a\nb\n\0c");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_damaged_or_foreign_file_is_a_miss_and_is_removed() {
        let root = dir("damaged");
        let store = LoudnessStore::new(&root);
        assert!(store.put("k", b"payload"));
        let path = store.file("k");
        let good = std::fs::read(&path).unwrap();
        for bad in [
            Vec::new(),
            b"not a reading".to_vec(),
            good[..good.len() - 3].to_vec(),
            {
                let mut flipped = good.clone();
                *flipped.last_mut().unwrap() ^= 1;
                flipped
            },
            // An entry of another key under this key's name.
            good.iter()
                .copied()
                .map(|b| if b == b'k' { b'x' } else { b })
                .collect(),
        ] {
            std::fs::write(&path, &bad).unwrap();
            assert_eq!(store.get("k"), None);
            assert!(!path.exists(), "the damaged file is removed");
        }
        // And the store still works afterwards.
        assert!(store.put("k", b"again"));
        assert_eq!(store.get("k").unwrap(), b"again");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unwritable_folder_stores_nothing_and_raises_nothing() {
        let root = dir("unwritable");
        std::fs::create_dir_all(&root).unwrap();
        // A file where the folder should be.
        let blocker = root.join("loudness");
        std::fs::write(&blocker, "in the way").unwrap();
        let store = LoudnessStore::new(&blocker);
        assert!(!store.put("k", b"x"));
        assert_eq!(store.get("k"), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
