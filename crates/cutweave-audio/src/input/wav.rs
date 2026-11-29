// SPDX-License-Identifier: GPL-3.0-or-later
//! The crash-safe WAV writer of the recorder (WP-2E.04): 32-bit float PCM, with the sizes in the
//! header rewritten while the recording runs.
//!
//! ```text
//!  byte 0        4            12          36        44
//!  ┌────────────┬────────────┬───────────┬─────────┬───────────────────────────┐
//!  │ "RIFF" len │ "WAVE"     │ "fmt " 16 │ "data"  │ f32 samples, interleaved  │
//!  │        ▲   │            │ format 3  │   len ▲ │                           │
//!  └────────┼───┴────────────┴───────────┴───────┼─┴───────────────────────────┘
//!           └──────── rewritten every 5 s and on stop ───┘
//! ```
//!
//! A WAV header carries the length of the audio, which a recorder only learns when it stops: a
//! crash would otherwise leave a file every player reads as empty. So the two length fields are
//! written again every [`CHECKPOINT`](super::CHECKPOINT) of audio and on stop, each time followed
//! by `sync_data`, and the file is always a playable WAV of everything up to the last checkpoint.
//! [`repair`] finishes the job after a crash: it takes the lengths from the file's own size, so
//! even the samples written after the last checkpoint are kept.
//!
//! 32-bit float is what the capture callback converts to and what the mixer reads, so nothing is
//! quantised on the way in; it costs twice the bytes of 24-bit, which a voiceover can afford.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// Bytes before the first sample: the RIFF, `fmt ` and `data` headers this writer writes.
pub const HEADER_BYTES: u64 = HEADER_LEN as u64;
/// [`HEADER_BYTES`] as a length, for the header array itself.
pub const HEADER_LEN: usize = 44;
/// `WAVE_FORMAT_IEEE_FLOAT`.
const FORMAT_FLOAT: u16 = 3;
/// Bits per sample.
const BITS: u16 = 32;
/// Where the RIFF chunk's length sits.
const RIFF_LEN_AT: u64 = 4;
/// Where the `data` chunk's length sits.
const DATA_LEN_AT: u64 = 40;
/// The largest `data` chunk a 32-bit RIFF length can describe.
const MAX_DATA_BYTES: u64 = u32::MAX as u64 - HEADER_BYTES;

/// A WAV file being recorded into: samples are appended, the header's lengths are rewritten at
/// every [`checkpoint`](Self::checkpoint).
#[derive(Debug)]
pub struct WavWriter {
    file: File,
    rate: u32,
    channels: u16,
    /// Frames written and flushed into the file (not the ones still in `bytes`).
    frames: u64,
    /// Frames since the last checkpoint.
    since_checkpoint: u64,
    /// Scratch for the little-endian conversion, kept to avoid allocating per chunk.
    bytes: Vec<u8>,
}

/// The 44-byte header of a float WAV with `data_bytes` of audio.
fn header(rate: u32, channels: u16, data_bytes: u64) -> [u8; HEADER_LEN] {
    let block_align = channels * (BITS / 8);
    let byte_rate = rate * u32::from(block_align);
    let data_len = u32::try_from(data_bytes).unwrap_or(u32::MAX);
    let riff_len = data_len.saturating_add(u32::try_from(HEADER_BYTES - 8).unwrap_or(u32::MAX));
    let mut h = [0u8; HEADER_LEN];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&riff_len.to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&FORMAT_FLOAT.to_le_bytes());
    h[22..24].copy_from_slice(&channels.to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&byte_rate.to_le_bytes());
    h[32..34].copy_from_slice(&block_align.to_le_bytes());
    h[34..36].copy_from_slice(&BITS.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data_len.to_le_bytes());
    h
}

impl WavWriter {
    /// Creates `path` (it must not exist yet) and writes the header of an empty recording.
    ///
    /// # Errors
    /// Any I/O error: the folder is missing, the disk is full, the file exists, or the process
    /// may not write there.
    pub fn create(path: &Path, rate: u32, channels: u16) -> std::io::Result<WavWriter> {
        let channels = channels.max(1);
        let mut file = OpenOptions::new()
            .write(true)
            .read(true)
            .create_new(true)
            .open(path)?;
        file.write_all(&header(rate, channels, 0))?;
        file.sync_data()?;
        Ok(WavWriter {
            file,
            rate,
            channels,
            frames: 0,
            since_checkpoint: 0,
            bytes: Vec::new(),
        })
    }

    /// Frames written so far.
    #[must_use]
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Whether [`checkpoint`](Self::checkpoint) is due: a whole `every` frames of audio were
    /// written since the last one.
    #[must_use]
    pub fn checkpoint_due(&self, every: u64) -> bool {
        self.since_checkpoint >= every
    }

    /// Appends `samples` (interleaved, `channels` per frame). A trailing partial frame is
    /// written too: it is the next frame's beginning, and the header never counts it.
    ///
    /// # Errors
    /// Any I/O error, and once the recording reaches the 4 GiB a RIFF length can describe.
    pub fn write(&mut self, samples: &[f32]) -> std::io::Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let written = self.frames * u64::from(self.channels) * u64::from(BITS / 8);
        if written + (samples.len() * 4) as u64 > MAX_DATA_BYTES {
            return Err(std::io::Error::other(
                "the recording reached the 4 GiB a WAV file can hold",
            ));
        }
        self.bytes.clear();
        self.bytes.reserve(samples.len() * 4);
        for s in samples {
            self.bytes.extend_from_slice(&s.to_le_bytes());
        }
        self.file.write_all(&self.bytes)?;
        let frames = samples.len() as u64 / u64::from(self.channels);
        self.frames += frames;
        self.since_checkpoint += frames;
        Ok(())
    }

    /// Writes the lengths of everything written so far into the header and flushes the file to
    /// the disk, so a crash from here on leaves a playable WAV.
    ///
    /// # Errors
    /// Any I/O error.
    pub fn checkpoint(&mut self) -> std::io::Result<()> {
        let data_bytes = self.frames * u64::from(self.channels) * u64::from(BITS / 8);
        let h = header(self.rate, self.channels, data_bytes);
        let end = self.file.stream_position()?;
        self.file.seek(SeekFrom::Start(RIFF_LEN_AT))?;
        self.file.write_all(&h[4..8])?;
        self.file.seek(SeekFrom::Start(DATA_LEN_AT))?;
        self.file.write_all(&h[40..44])?;
        self.file.seek(SeekFrom::Start(end))?;
        self.file.sync_data()?;
        self.since_checkpoint = 0;
        Ok(())
    }

    /// Finishes the file: a last checkpoint, and the partial frame at the end (if a device
    /// handed us one) cut off, so the file holds whole frames only.
    ///
    /// # Errors
    /// Any I/O error.
    pub fn finish(mut self) -> std::io::Result<u64> {
        let data_bytes = self.frames * u64::from(self.channels) * u64::from(BITS / 8);
        self.file.set_len(HEADER_BYTES + data_bytes)?;
        self.file.seek(SeekFrom::End(0))?;
        self.checkpoint()?;
        Ok(self.frames)
    }
}

/// What [`repair`] found in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repaired {
    /// Whole frames the file holds.
    pub frames: u64,
    /// Its sample rate.
    pub rate: u32,
    /// Its channel count.
    pub channels: u16,
    /// Whether the header had to be corrected (a recording the engine never finished).
    pub repaired: bool,
}

/// Reads `bytes` of a [`WavWriter`] header: the rate, the channels and the `data` length.
fn read_header(bytes: &[u8; HEADER_LEN]) -> Option<(u32, u16, u64)> {
    let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32_at =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" || &bytes[12..16] != b"fmt " {
        return None;
    }
    // Only this writer's own layout is repaired: a 16-byte `fmt ` chunk followed by `data`.
    if u32_at(16) != 16 || &bytes[36..40] != b"data" {
        return None;
    }
    let channels = u16_at(22);
    let rate = u32_at(24);
    if channels == 0 || rate == 0 {
        return None;
    }
    Some((rate, channels, u64::from(u32_at(40))))
}

/// Makes a recording the engine never finished playable: when the header's `data` length does
/// not match the bytes that are really there (the process was killed between two checkpoints),
/// the lengths are taken from the file's own size, rounded down to a whole frame.
///
/// Reports what the file holds either way, so a recovery can offer it.
///
/// # Errors
/// `InvalidData` when the file is not a WAV this writer wrote, and any I/O error.
pub fn repair(path: &Path) -> std::io::Result<Repaired> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let mut bytes = [0u8; HEADER_LEN];
    file.read_exact(&mut bytes).map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("the file is shorter than a WAV header: {e}"),
        )
    })?;
    let Some((rate, channels, declared)) = read_header(&bytes) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "not a 32-bit float WAV written by Cutweave",
        ));
    };
    let block = u64::from(channels) * u64::from(BITS / 8);
    let on_disk = file.metadata()?.len().saturating_sub(HEADER_BYTES);
    let whole = (on_disk / block) * block;
    if declared == whole {
        return Ok(Repaired {
            frames: whole / block,
            rate,
            channels,
            repaired: false,
        });
    }
    // A declared length larger than the file (a truncated copy) is corrected the same way: the
    // header is made to describe exactly the audio that is there.
    let h = header(rate, channels, whole);
    file.set_len(HEADER_BYTES + whole)?;
    file.seek(SeekFrom::Start(RIFF_LEN_AT))?;
    file.write_all(&h[4..8])?;
    file.seek(SeekFrom::Start(DATA_LEN_AT))?;
    file.write_all(&h[40..44])?;
    file.sync_data()?;
    Ok(Repaired {
        frames: whole / block,
        rate,
        channels,
        repaired: true,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// A folder of this test's own under the system temp directory.
    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cutweave-wav-{}-{name}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_header_describes_what_was_written() {
        let dir = temp("header");
        let path = dir.join("take.wav");
        let mut wav = WavWriter::create(&path, 48_000, 2).unwrap();
        // An empty recording is already a valid, empty WAV.
        assert_eq!(std::fs::metadata(&path).unwrap().len(), HEADER_BYTES);
        wav.write(&[0.5, -0.5, 0.25, -0.25]).unwrap();
        assert_eq!(wav.frames(), 2);
        assert_eq!(wav.finish().unwrap(), 2);
        let bytes = std::fs::read(&path).unwrap();
        let mut head = [0u8; HEADER_LEN];
        head.copy_from_slice(&bytes[..HEADER_LEN]);
        assert_eq!(read_header(&head), Some((48_000, 2, 16)));
        assert_eq!(bytes.len() as u64, HEADER_BYTES + 16);
        assert_eq!(
            f32::from_le_bytes([bytes[44], bytes[45], bytes[46], bytes[47]]),
            0.5
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_checkpoint_leaves_a_playable_file_and_a_partial_frame_is_cut() {
        let dir = temp("checkpoint");
        let path = dir.join("take.wav");
        let mut wav = WavWriter::create(&path, 24_000, 2).unwrap();
        wav.write(&[0.1, 0.2, 0.3, 0.4]).unwrap();
        assert!(wav.checkpoint_due(2));
        wav.checkpoint().unwrap();
        assert!(!wav.checkpoint_due(2));
        // What a crash right here would leave: the two frames of the checkpoint, intact.
        let found = repair(&path).unwrap();
        assert_eq!((found.frames, found.repaired), (2, false));
        // Half a frame more, as a device that split a frame across two callbacks would give.
        wav.write(&[0.5]).unwrap();
        assert_eq!(wav.frames(), 2);
        assert_eq!(wav.finish().unwrap(), 2);
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            HEADER_BYTES + 16,
            "the half frame is cut off"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_recording_killed_between_checkpoints_is_repaired_from_the_file_length() {
        let dir = temp("repair");
        let path = dir.join("take.wav");
        let mut wav = WavWriter::create(&path, 48_000, 1).unwrap();
        wav.write(&[0.0; 100]).unwrap();
        wav.checkpoint().unwrap();
        // 50 more frames, then the process dies: the file has them, the header does not.
        wav.write(&[0.0; 50]).unwrap();
        drop(wav);
        let mut bytes = std::fs::read(&path).unwrap();
        let mut head = [0u8; HEADER_LEN];
        head.copy_from_slice(&bytes[..HEADER_LEN]);
        assert_eq!(read_header(&head).unwrap().2, 400, "the stale length");
        let found = repair(&path).unwrap();
        assert_eq!(
            found,
            Repaired {
                frames: 150,
                rate: 48_000,
                channels: 1,
                repaired: true
            }
        );
        // Repairing again finds nothing to do.
        assert!(!repair(&path).unwrap().repaired);
        // A length that is larger than the file is corrected as well.
        bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() - 20]).unwrap();
        let found = repair(&path).unwrap();
        assert_eq!((found.frames, found.repaired), (145, true));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_file_that_is_not_our_wav_is_refused() {
        let dir = temp("foreign");
        let path = dir.join("not.wav");
        std::fs::write(
            &path,
            b"RIFF....WAVEfmt junk and more junk, padded out to 44+",
        )
        .unwrap();
        assert_eq!(
            repair(&path).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        std::fs::write(&path, b"short").unwrap();
        assert_eq!(
            repair(&path).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_same_file_is_never_opened_twice() {
        let dir = temp("exists");
        let path = dir.join("take.wav");
        let first = WavWriter::create(&path, 48_000, 1).unwrap();
        assert!(
            WavWriter::create(&path, 48_000, 1).is_err(),
            "a take must never overwrite another"
        );
        drop(first);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
