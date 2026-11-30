// SPDX-License-Identifier: GPL-3.0-or-later
//! The cache of rendered voice effects: one WAV per clip, found again by what it was made from.
//!
//! A render is derived data, like a proxy or a waveform: it lives in the cache folder, never in
//! the project. Its key holds everything that decides the samples: the media's content hash (a
//! changed file is another key), the source range, the rate, and the effect's own
//! [`key`](super::VoiceFx::key). Two clips with the same range and effect share a file; a clip
//! whose parameters change looks up a new key and leaves every other clip's file alone.
//!
//! **Preview equals export.** Both ask for the same key and get the same file, which is rendered
//! the first time either asks (inline when no job has made it yet), so there is nothing for the
//! two to disagree about.
//!
//! **Layout and safety.** `<hash>.wav` is the audio (32-bit float, stereo) and `<hash>.key` the
//! full key text, written after the WAV is complete, so a key file means a whole WAV. The file
//! name is a 64-bit hash of the key; the key text is compared on every lookup, so a collision or
//! a different compiler's hash is a miss, never a wrong file. Both are written to temporary names
//! and renamed into place, so a reader never sees half a render. A damaged entry is a miss.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{VoiceFx, render};
use crate::input::wav::WavWriter;

/// Disambiguates the temporary names of concurrent writers in one process.
static WRITES: AtomicU64 = AtomicU64::new(0);

/// What a rendered clip was made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceFxKey {
    /// The content hash of the media file (its identity, not its path).
    pub media_hash: String,
    /// The audio stream of the container (`None`: the first).
    pub stream: Option<u32>,
    /// The start of the source range, in flicks of media time.
    pub start: i64,
    /// The end of the range (exclusive), in flicks.
    pub end: i64,
    /// The effect and its parameters.
    pub effect: VoiceFx,
}

impl VoiceFxKey {
    /// The key as text: equal for equal keys, different for any difference. The range is in
    /// flicks, so the key needs no sample rate: the render runs at the media's own rate, which
    /// the media hash already fixes.
    #[must_use]
    pub fn text(&self) -> String {
        format!(
            "voicefx-1|{}|{}|{}..{}|{}",
            self.media_hash,
            self.stream
                .map_or_else(|| "first".to_owned(), |s| s.to_string()),
            self.start,
            self.end,
            self.effect.key()
        )
    }
}

/// How [`VoiceFxCache::get_or_render`] got its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Served {
    /// The file was there.
    Hit,
    /// It was rendered by this call.
    Rendered,
}

/// The renders of one cache folder.
#[derive(Clone, Debug)]
pub struct VoiceFxCache {
    dir: PathBuf,
}

impl VoiceFxCache {
    /// A cache in `dir` (created on the first write; it need not exist).
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> VoiceFxCache {
        VoiceFxCache { dir: dir.into() }
    }

    /// The folder the renders are in.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn stem(key: &str) -> String {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        format!("{:016x}", hasher.finish())
    }

    fn paths(&self, key: &str) -> (PathBuf, PathBuf) {
        let stem = Self::stem(key);
        (
            self.dir.join(format!("{stem}.wav")),
            self.dir.join(format!("{stem}.key")),
        )
    }

    /// The WAV of `key`, if it has been rendered and is intact.
    #[must_use]
    pub fn lookup(&self, key: &VoiceFxKey) -> Option<PathBuf> {
        let text = key.text();
        let (wav, key_file) = self.paths(&text);
        let stored = std::fs::read_to_string(key_file).ok()?;
        (stored == text && wav.is_file()).then_some(wav)
    }

    /// The WAV of `key`: the cached one, or else the effect rendered over `input()` (the clip's
    /// source range, decoded to interleaved stereo at `rate` Hz; only called on a miss) and
    /// written. Returns the file and whether it was a hit.
    ///
    /// # Errors
    /// Any I/O error writing the render. Nothing half-written is left under the final names.
    pub fn get_or_render(
        &self,
        key: &VoiceFxKey,
        rate: u32,
        input: impl FnOnce() -> Vec<f32>,
    ) -> io::Result<(PathBuf, Served)> {
        if let Some(wav) = self.lookup(key) {
            return Ok((wav, Served::Hit));
        }
        let samples = render(key.effect, rate, &input());
        let text = key.text();
        let (wav, key_file) = self.paths(&text);
        std::fs::create_dir_all(&self.dir)?;
        let id = WRITES.fetch_add(1, Ordering::Relaxed);
        let tmp = |ext: &str| {
            self.dir.join(format!(
                ".{}.{}.{id}.{ext}.part",
                Self::stem(&text),
                std::process::id()
            ))
        };
        let (wav_tmp, key_tmp) = (tmp("wav"), tmp("key"));
        let written = (|| {
            let mut writer = WavWriter::create(&wav_tmp, rate, 2)?;
            writer.write(&samples)?;
            writer.finish()?;
            std::fs::write(&key_tmp, &text)?;
            // The key goes last: its presence says the WAV is whole.
            std::fs::rename(&wav_tmp, &wav)?;
            std::fs::rename(&key_tmp, &key_file)
        })();
        if written.is_err() {
            let _ = std::fs::remove_file(&wav_tmp);
            let _ = std::fs::remove_file(&key_tmp);
        }
        written?;
        Ok((wav, Served::Rendered))
    }
}
