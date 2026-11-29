// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio capture (WP-2E.04): [`AudioInput`] records one take from an input device (cpal) or from
//! a synthetic device into a 32-bit float WAV, and reports its level while it runs.
//!
//! # Threads
//!
//! ```text
//!  caller                         device thread (cpal / fake)        writer thread
//!  ──────                         ───────────────────────────        ─────────────
//!  AudioInput::start ─────────────────────────────────────────────▶  open the stream,
//!                                                                    create the WAV
//!       ◀───────────────── InputInfo (or the error) ────────────────┘
//!  level / stats ◀─(atomics)─┬── capture: samples ──(rtrb)────────▶  drain → WAV
//!                            └── peak, dropped, latency              checkpoint every 5 s
//!  finish / cancel ───(stop)──────────────────────────────────────▶  drop the stream,
//!                                                                    drain, finish or delete
//! ```
//!
//! * **Nothing records by itself.** A stream is opened by [`AudioInput::start`] and by nothing
//!   else: there is no capture at start-up, none while idle, and the stream is closed again by
//!   [`finish`](AudioInput::finish), by [`cancel`](AudioInput::cancel) and by dropping the
//!   recorder, whichever comes first. A take that was not finished takes its file with it.
//! * **The device callback is real-time safe**: it converts to `f32` and pushes into an `rtrb`
//!   ring (2 s). No allocation, no lock, no file. The writer thread does the file and the peak.
//!   A ring that ever fills counts the frames it lost ([`InputStats::dropped`]), so a take is
//!   never silently short.
//! * **A device that goes away ends the take**, unlike the output, which rebuilds its stream
//!   ([`output`](crate::output)): a take spliced out of two devices (different latency, maybe a
//!   different rate) is worse than a short one. The file is finished with everything captured so
//!   far and [`Capture::interrupted`] says why, so the person keeps what they sang.
//! * **A crash keeps the take too**: the WAV's lengths are rewritten every [`CHECKPOINT`], and
//!   [`wav::repair`] recovers the rest from the file's own size.
//!
//! # Testing without a microphone
//!
//! [`InputDevice::Null`] and [`InputConfig::fake`] put a synthetic device in the cpal path's
//! place: silence, a sine or a click train, paced by the wall clock like a device, or
//! ([`Pace::Fast`]) as fast as the machine can for a fixed number of frames. Everything above the
//! backend seam — the WAV, the checkpoints, the frame count, the level, the stop paths — is
//! exercised by the unit tests without any hardware; only the cpal backend itself needs a real
//! device, and the manual checklist of WP-2E.04 covers it per operating system.

mod fake;
#[cfg(test)]
mod tests;
pub mod wav;

#[cfg(all(feature = "device", any(windows, target_os = "macos")))]
mod cpal_input;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration as StdDuration;

use cutweave_model::{SampleRate, Time};
use rtrb::{Consumer, Producer, RingBuffer};

use crate::clock::AudioClock;
use crate::error::InputError;
use crate::output::DeviceInfo;
use wav::WavWriter;

/// Environment variable that picks the input: `null` (a silent synthetic device, for CI and
/// machines without a microphone), `default` (or unset: the system default input), or a device
/// name (case-insensitive substring).
pub const INPUT_ENV: &str = "CUTWEAVE_AUDIO_INPUT";

/// The frames per callback requested by default, as the output asks for
/// ([`DEFAULT_BUFFER_FRAMES`](crate::DEFAULT_BUFFER_FRAMES)).
pub const DEFAULT_INPUT_FRAMES: u32 = 256;
/// How much audio the ring holds at 48 kHz before frames are lost.
pub const RING_SECONDS: u32 = 2;
/// How often the WAV header's lengths are written again (WBS 2E.04: every 5 s, so a crash leaves
/// a recoverable file).
pub const CHECKPOINT: StdDuration = StdDuration::from_secs(5);
/// How often the writer thread looks for captured audio.
const DRAIN_POLL: StdDuration = StdDuration::from_millis(10);
/// How long [`AudioInput::start`] waits for the device and the file.
const START_TIMEOUT: StdDuration = StdDuration::from_secs(10);
/// Channels a recording keeps at most: a voiceover is mono or stereo, and the mixer reads two.
pub const MAX_RECORD_CHANNELS: u16 = 2;

/// Which input to record from.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum InputDevice {
    /// The system default input device.
    #[default]
    Default,
    /// The first input device whose name contains this text (case-insensitive), or whose id
    /// equals it.
    Named(String),
    /// No device: a synthetic device hands in silence (or whatever [`InputConfig::fake`] says) at
    /// the wall-clock rate. For CI, headless MCP and machines without a microphone.
    Null,
}

impl InputDevice {
    /// Parses an [`INPUT_ENV`] value: `null`/`none`/`off` → [`Null`](Self::Null), empty or
    /// `default` → [`Default`](Self::Default), anything else names a device.
    #[must_use]
    pub fn parse(value: &str) -> InputDevice {
        let v = value.trim();
        match v.to_ascii_lowercase().as_str() {
            "null" | "none" | "off" => InputDevice::Null,
            "" | "default" => InputDevice::Default,
            _ => InputDevice::Named(v.to_owned()),
        }
    }

    /// The input [`INPUT_ENV`] (`CUTWEAVE_AUDIO_INPUT`) asks for.
    #[must_use]
    pub fn from_env() -> InputDevice {
        InputDevice::parse(std::env::var(INPUT_ENV).ok().as_deref().unwrap_or(""))
    }
}

/// What a synthetic device hands in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Signal {
    /// Digital silence.
    Silence,
    /// A sine of `hz` at `amplitude` (both channels in phase).
    Sine {
        /// Frequency in Hz.
        hz: f64,
        /// Peak amplitude, `0..=1`.
        amplitude: f32,
    },
    /// One full-scale sample every `every_frames` frames, silence between: a click track to
    /// measure alignment against.
    Clicks {
        /// Frames between clicks.
        every_frames: u32,
        /// The click's amplitude.
        amplitude: f32,
    },
}

/// How fast a synthetic device hands its audio in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    /// Like a device: one period every period, by the wall clock, until the recording stops.
    Realtime,
    /// As fast as the machine can, until `frames` frames were handed in, then nothing more.
    /// Lets a test record minutes of audio in milliseconds.
    Fast {
        /// How much to hand in, in frames.
        frames: u64,
    },
}

/// A synthetic input device: no hardware, a known signal, a chosen pace.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FakeInput {
    /// What it hands in.
    pub signal: Signal,
    /// Its rate.
    pub rate: SampleRate,
    /// Its channel count (1 or 2).
    pub channels: u16,
    /// Frames per callback.
    pub period_frames: u32,
    /// How fast.
    pub pace: Pace,
    /// The capture latency it reports.
    pub latency: StdDuration,
    /// Act like a device that is unplugged after this many frames: report the fault once, then
    /// hand in nothing more (the stop-on-device-loss path).
    pub fails_after: Option<u64>,
}

impl Default for FakeInput {
    fn default() -> FakeInput {
        FakeInput {
            signal: Signal::Silence,
            rate: SampleRate::HZ_48_000,
            channels: 1,
            period_frames: 480,
            pace: Pace::Realtime,
            latency: StdDuration::from_millis(10),
            fails_after: None,
        }
    }
}

impl FakeInput {
    /// A synthetic device handing in `signal` at 48 kHz mono, paced like a device.
    #[must_use]
    pub fn of(signal: Signal) -> FakeInput {
        FakeInput {
            signal,
            ..FakeInput::default()
        }
    }

    /// The same device, handing `frames` frames in as fast as it can.
    #[must_use]
    pub fn fast(mut self, frames: u64) -> FakeInput {
        self.pace = Pace::Fast { frames };
        self
    }

    /// The same device, unplugged after `frames` frames.
    #[must_use]
    pub fn unplugged_after(mut self, frames: u64) -> FakeInput {
        self.fails_after = Some(frames);
        self
    }
}

/// How [`AudioInput`] opens its stream.
#[derive(Clone, Debug, PartialEq)]
pub struct InputConfig {
    /// The device.
    pub device: InputDevice,
    /// Record at most this many channels (1 or 2; default [`MAX_RECORD_CHANNELS`]). A device
    /// with more is recorded from its first `channels` channels.
    pub channels: u16,
    /// Frames per callback to request (`None`: the backend's default).
    pub buffer_frames: Option<u32>,
    /// How often the WAV header's lengths are written again.
    pub checkpoint: StdDuration,
    /// The synthetic device to use instead of a real one. Set for [`InputDevice::Null`]
    /// (silence) and by tests; ignored for a real device.
    pub fake: Option<FakeInput>,
}

impl InputConfig {
    /// `device` with the defaults: stereo at most, 256-frame requests, 5 s checkpoints.
    #[must_use]
    pub fn new(device: InputDevice) -> InputConfig {
        let fake = matches!(device, InputDevice::Null).then(FakeInput::default);
        InputConfig {
            device,
            channels: MAX_RECORD_CHANNELS,
            buffer_frames: Some(DEFAULT_INPUT_FRAMES),
            checkpoint: CHECKPOINT,
            fake,
        }
    }

    /// The input [`INPUT_ENV`] asks for.
    #[must_use]
    pub fn from_env() -> InputConfig {
        InputConfig::new(InputDevice::from_env())
    }

    /// The same configuration recording from `fake` instead of a device.
    #[must_use]
    pub fn with_fake(mut self, fake: FakeInput) -> InputConfig {
        self.device = InputDevice::Null;
        self.fake = Some(fake);
        self
    }
}

impl Default for InputConfig {
    fn default() -> InputConfig {
        InputConfig::new(InputDevice::Default)
    }
}

/// The stream a recording runs on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputInfo {
    /// Backend (`WASAPI`, `CoreAudio`, `fake`).
    pub host: String,
    /// Device name.
    pub device: String,
    /// The rate the file is written at (the device's own: nothing is resampled on the way in).
    pub rate: SampleRate,
    /// Channels in the file (1 or 2).
    pub channels: u16,
    /// The device's sample format, before the conversion to `f32`.
    pub sample_format: String,
    /// Frames per callback the backend reports, if it does.
    pub period_frames: Option<u32>,
}

/// Where a recording stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RecordState {
    /// Capturing into the file.
    Recording,
    /// The device went away or the backend failed; the file holds what was captured.
    Interrupted,
    /// Finished (or cancelled): the stream is closed.
    #[default]
    Stopped,
}

impl RecordState {
    const fn to_u8(self) -> u8 {
        match self {
            RecordState::Recording => 0,
            RecordState::Interrupted => 1,
            RecordState::Stopped => 2,
        }
    }

    const fn from_u8(v: u8) -> RecordState {
        match v {
            0 => RecordState::Recording,
            1 => RecordState::Interrupted,
            _ => RecordState::Stopped,
        }
    }
}

/// How a recording is going.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputStats {
    /// Where it stands.
    pub state: RecordState,
    /// Frames the device handed in.
    pub captured: u64,
    /// Frames written into the file.
    pub written: u64,
    /// Frames lost because the ring was full (must stay 0).
    pub dropped: u64,
    /// Over/underruns the backend reported.
    pub xruns: u64,
    /// The capture latency the device last reported (how old the newest sample is).
    pub latency: StdDuration,
    /// Peak of each channel since the last [`AudioInput::level`] (linear).
    pub peak: [f32; 2],
    /// The last error, if any.
    pub last_error: Option<String>,
}

/// Where the timeline was when the take's audio was captured (WP-2E.04): the one reading that
/// ties a file offset to a sequence position.
///
/// It is taken inside the capture callback, at the first frame the master clock was *running*
/// for — not at the first frame of the file. A take usually begins while the transport is still
/// starting (the editor presses record, then plays), and those early frames are pre-roll: the
/// anchor says which file offset the clock reading belongs to, so the pre-roll is measured
/// instead of assumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClockAnchor {
    /// File offset, in frames, of the sample this reading describes.
    pub frame: u64,
    /// The timeline position that sample was captured at (the clock's position at the device's
    /// own capture instant, so the input latency is already out of it).
    pub at: Time,
    /// The clock generation it was read in. A seek since (a different generation) means the
    /// take no longer lines up with the timeline.
    pub generation: u64,
}

/// What a finished recording left on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capture {
    /// The WAV.
    pub path: PathBuf,
    /// Its rate.
    pub rate: SampleRate,
    /// Its channel count.
    pub channels: u16,
    /// Frames in it.
    pub frames: u64,
    /// Frames lost because the ring was full (0 in a healthy take).
    pub dropped: u64,
    /// Why the take ended early, if it did (the device went away).
    pub interrupted: Option<String>,
}

impl Capture {
    /// How long the take is.
    #[must_use]
    pub fn duration(&self) -> StdDuration {
        let rate = u64::from(self.rate.hz()).max(1);
        StdDuration::from_nanos(self.frames.saturating_mul(1_000_000_000) / rate)
    }
}

/// State shared by the caller, the device callback and the writer thread.
#[derive(Debug, Default)]
pub(crate) struct InputShared {
    /// The caller asked the recording to end.
    stop: AtomicBool,
    /// The file is to be deleted rather than finished.
    cancel: AtomicBool,
    /// The device is gone: the writer thread finishes the file.
    lost: AtomicBool,
    state: AtomicU8,
    captured: AtomicU64,
    written: AtomicU64,
    /// The clock anchor, once a running clock was read in a callback.
    anchored: AtomicBool,
    anchor_frame: AtomicU64,
    anchor_flicks: AtomicI64,
    anchor_generation: AtomicU64,
    dropped: AtomicU64,
    xruns: AtomicU64,
    latency_ns: AtomicU64,
    peak: [AtomicU32; 2],
    last_error: Mutex<Option<String>>,
}

impl InputShared {
    fn new() -> InputShared {
        let s = InputShared::default();
        s.state
            .store(RecordState::Recording.to_u8(), Ordering::Relaxed);
        s
    }

    fn set_error(&self, msg: impl Into<String>) {
        *self
            .last_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(msg.into());
    }

    fn error(&self) -> Option<String> {
        self.last_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Raises the published peak of each channel to `peak` (the meter reads and clears it).
    fn raise_peak(&self, peak: [f32; 2]) {
        for (slot, value) in self.peak.iter().zip(peak) {
            let mut current = slot.load(Ordering::Relaxed);
            loop {
                if f32::from_bits(current) >= value {
                    break;
                }
                match slot.compare_exchange_weak(
                    current,
                    value.to_bits(),
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(seen) => current = seen,
                }
            }
        }
    }
}

/// What a fault in the capture stream means.
#[derive(Clone, Debug)]
// Only the device backend reports xruns and warnings.
#[cfg_attr(
    not(all(feature = "device", any(windows, target_os = "macos"))),
    allow(dead_code)
)]
pub(crate) enum InputFault {
    /// An over/underrun: counted only, the take goes on.
    Xrun,
    /// Informational (e.g. real-time priority refused): logged only.
    Warning(String),
    /// The device is gone or the stream is broken: the take ends here.
    Fatal(String),
}

/// The error callback's handle. Never blocks on the device thread.
#[derive(Clone, Debug)]
pub(crate) struct InputErrors {
    shared: Arc<InputShared>,
}

impl InputErrors {
    pub(crate) fn report(&self, fault: InputFault) {
        match fault {
            InputFault::Xrun => {
                self.shared.xruns.fetch_add(1, Ordering::Relaxed);
            }
            InputFault::Warning(msg) => tracing::warn!("audio input: {msg}"),
            InputFault::Fatal(msg) => {
                tracing::warn!("the recording's device failed: {msg}");
                self.shared.set_error(msg);
                self.shared.lost.store(true, Ordering::Release);
            }
        }
    }
}

/// Where the device callback puts the audio it captured: the ring the writer thread drains.
///
/// Dropped with the stream, which is how the writer thread knows no more samples can arrive.
pub(crate) struct CaptureSink {
    ring: Producer<f32>,
    shared: Arc<InputShared>,
    /// The master clock, to anchor the take against the timeline (`None`: no output).
    clock: Option<AudioClock>,
}

impl CaptureSink {
    /// How many samples the ring can take right now. A real device never asks: it hands its
    /// callback over and the count of what did not fit is the dropped-frame count. A synthetic
    /// device running [`Pace::Fast`] waits for room, so a test records faster than real time
    /// and still proves nothing was dropped.
    pub(crate) fn room(&self) -> usize {
        self.ring.slots()
    }

    /// Reads the master clock, once, at the first callback it is running for: the timeline
    /// position of this buffer's first sample, and that sample's own file offset.
    ///
    /// Before that the clock holds (the transport has not started yet, or there is none) and
    /// nothing is stored: those frames are the take's pre-roll.
    fn anchor(&self, latency_ns: u64) {
        if self.shared.anchored.load(Ordering::Acquire) {
            return;
        }
        let Some(clock) = &self.clock else { return };
        let reading = clock.read();
        if !reading.is_running() {
            return;
        }
        // The device says the first sample of this buffer was captured `latency` before this
        // callback, and the clock says what was audible at the callback: the sample belongs to
        // that position less the latency. (`AudioClock::position_at` cannot be used for an
        // instant in the past: a clock never reads backwards, so it would return the floor.)
        let heard = reading.position.flicks();
        let age =
            i128::from(latency_ns) * i128::from(cutweave_model::FLICKS_PER_SECOND) / 1_000_000_000;
        let at = heard
            .saturating_sub(i64::try_from(age).unwrap_or(i64::MAX))
            .max(0);
        let dropped = self.shared.dropped.load(Ordering::Relaxed);
        let frame = self
            .shared
            .captured
            .load(Ordering::Relaxed)
            .saturating_sub(dropped);
        self.shared.anchor_frame.store(frame, Ordering::Relaxed);
        self.shared.anchor_flicks.store(at, Ordering::Relaxed);
        self.shared
            .anchor_generation
            .store(reading.generation, Ordering::Relaxed);
        self.shared.anchored.store(true, Ordering::Release);
    }

    /// Takes one callback's `samples` (interleaved), with the capture latency the device
    /// reported. Real-time safe: a ring write, a clock read (lock-free) and a few atomics.
    pub(crate) fn capture(&mut self, samples: &[f32], channels: usize, latency_ns: u64) {
        let channels = channels.max(1);
        let frames = (samples.len() / channels) as u64;
        self.shared.latency_ns.store(latency_ns, Ordering::Relaxed);
        self.anchor(latency_ns);
        self.shared.captured.fetch_add(frames, Ordering::Relaxed);
        let room = self.ring.slots();
        let taken = room.min(samples.len());
        if taken < samples.len() {
            let lost = (samples.len() - taken) as u64 / channels as u64;
            self.shared.dropped.fetch_add(lost, Ordering::Relaxed);
        }
        if taken == 0 {
            return;
        }
        if let Ok(chunk) = self.ring.write_chunk_uninit(taken) {
            chunk.fill_from_iter(samples[..taken].iter().copied());
        }
    }
}

/// What the writer thread asks a backend for.
#[derive(Clone, Debug)]
// The fake backend ignores the device name.
#[cfg_attr(
    not(all(feature = "device", any(windows, target_os = "macos"))),
    allow(dead_code)
)]
pub(crate) struct InputRequest {
    pub device: InputDevice,
    pub channels: u16,
    pub buffer_frames: Option<u32>,
}

/// A running capture stream; dropping it stops the device and drops the [`CaptureSink`].
pub(crate) trait LiveInput {
    fn info(&self) -> InputInfo;
}

/// An input backend (cpal, or the synthetic device). Lives on the writer thread, because cpal
/// objects need not be `Send`.
pub(crate) trait InputBackend {
    /// Opens and starts a stream for `request` that fills `sink`. On failure the sink has been
    /// dropped.
    fn open(
        &mut self,
        request: &InputRequest,
        sink: CaptureSink,
        errors: InputErrors,
    ) -> Result<Box<dyn LiveInput>, InputError>;
}

/// Makes the backend on the writer thread.
pub(crate) type InputBackendFactory = Box<dyn FnOnce() -> Box<dyn InputBackend> + Send>;

// The `Err` arm exists in builds without a device backend.
#[allow(clippy::unnecessary_wraps)]
fn backend_factory(
    device: &InputDevice,
    fake: Option<FakeInput>,
) -> Result<InputBackendFactory, InputError> {
    // A synthetic device stands in for any device when one is configured: that is what the null
    // input is, and what a test injects.
    if let Some(fake) = fake {
        return Ok(Box::new(move || {
            Box::new(fake::FakeBackend::new(fake)) as Box<dyn InputBackend>
        }));
    }
    match device {
        InputDevice::Null => Ok(Box::new(|| {
            Box::new(fake::FakeBackend::new(FakeInput::default())) as Box<dyn InputBackend>
        })),
        #[cfg(all(feature = "device", any(windows, target_os = "macos")))]
        InputDevice::Default | InputDevice::Named(_) => Ok(Box::new(|| {
            Box::new(cpal_input::CpalInput::new()) as Box<dyn InputBackend>
        })),
        #[cfg(not(all(feature = "device", any(windows, target_os = "macos"))))]
        InputDevice::Default | InputDevice::Named(_) => Err(InputError::NoBackend),
    }
}

/// Lists the input devices of the default host. Empty when the build has no device backend.
///
/// # Errors
/// What the backend says when it cannot enumerate its devices.
pub fn input_devices() -> Result<Vec<DeviceInfo>, InputError> {
    #[cfg(all(feature = "device", any(windows, target_os = "macos")))]
    {
        cpal_input::input_devices()
    }
    #[cfg(not(all(feature = "device", any(windows, target_os = "macos"))))]
    {
        Ok(Vec::new())
    }
}

/// One take being recorded into a WAV file (see the module docs).
///
/// Dropping it stops the device and removes the file: a take is kept only by
/// [`finish`](Self::finish).
pub struct AudioInput {
    shared: Arc<InputShared>,
    info: InputInfo,
    path: PathBuf,
    config: InputConfig,
    writer: Option<JoinHandle<Result<u64, InputError>>>,
}

impl std::fmt::Debug for AudioInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioInput")
            .field("path", &self.path)
            .field("info", &self.info)
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl AudioInput {
    /// Opens the device `config` names and records it into a new file at `path`, which must not
    /// exist yet. Returns once its stream is open and the file is created; the first samples
    /// land a device period later ([`wait_for_frames`](Self::wait_for_frames) waits for them).
    ///
    /// # Errors
    /// [`InputError::PermissionDenied`] when the operating system refuses the microphone,
    /// `NoDevice`/`DeviceNotFound` when there is none to record from, `Io` when the file cannot
    /// be created (then no device was left open), and the backend's own errors otherwise.
    pub fn start(config: InputConfig, path: &Path) -> Result<AudioInput, InputError> {
        let factory = backend_factory(&config.device, config.fake)?;
        AudioInput::start_with(config, path, factory, None)
    }

    /// The same, anchored against `clock` (the output's master clock): the take remembers where
    /// the timeline was when its audio was captured ([`anchor`](Self::anchor)), which is what
    /// puts the clip on the right frame instead of trusting arithmetic.
    ///
    /// # Errors
    /// As [`start`](Self::start).
    pub fn start_against(
        config: InputConfig,
        path: &Path,
        clock: AudioClock,
    ) -> Result<AudioInput, InputError> {
        let factory = backend_factory(&config.device, config.fake)?;
        AudioInput::start_with(config, path, factory, Some(clock))
    }

    fn start_with(
        config: InputConfig,
        path: &Path,
        factory: InputBackendFactory,
        clock: Option<AudioClock>,
    ) -> Result<AudioInput, InputError> {
        let shared = Arc::new(InputShared::new());
        let request = InputRequest {
            device: config.device.clone(),
            channels: config.channels.clamp(1, MAX_RECORD_CHANNELS),
            buffer_frames: config.buffer_frames,
        };
        let (ready_tx, ready_rx) = sync_channel::<Result<InputInfo, InputError>>(1);
        let thread_shared = Arc::clone(&shared);
        let thread_path = path.to_path_buf();
        let checkpoint = config.checkpoint;
        let spawned = std::thread::Builder::new()
            .name("cutweave-audio-record".into())
            .spawn(move || {
                let backend = factory();
                run(
                    backend,
                    &request,
                    &thread_path,
                    checkpoint,
                    &thread_shared,
                    clock,
                    &ready_tx,
                )
            });
        let writer = spawned.map_err(|e| InputError::Thread(e.to_string()))?;
        let info = match ready_rx.recv_timeout(START_TIMEOUT) {
            Ok(Ok(info)) => info,
            Ok(Err(e)) => {
                let _ = writer.join();
                return Err(e);
            }
            Err(_) => {
                shared.stop.store(true, Ordering::Release);
                shared.cancel.store(true, Ordering::Release);
                let _ = writer.join();
                return Err(InputError::Thread(
                    "the recording did not start in time".into(),
                ));
            }
        };
        Ok(AudioInput {
            shared,
            info,
            path: path.to_path_buf(),
            config,
            writer: Some(writer),
        })
    }

    /// The stream it records on.
    #[must_use]
    pub fn info(&self) -> &InputInfo {
        &self.info
    }

    /// The file it records into.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What it was configured with.
    #[must_use]
    pub fn config(&self) -> &InputConfig {
        &self.config
    }

    /// How it is going.
    #[must_use]
    pub fn stats(&self) -> InputStats {
        let s = &*self.shared;
        InputStats {
            state: RecordState::from_u8(s.state.load(Ordering::Acquire)),
            captured: s.captured.load(Ordering::Relaxed),
            written: s.written.load(Ordering::Relaxed),
            dropped: s.dropped.load(Ordering::Relaxed),
            xruns: s.xruns.load(Ordering::Relaxed),
            latency: StdDuration::from_nanos(s.latency_ns.load(Ordering::Relaxed)),
            peak: [
                f32::from_bits(s.peak[0].load(Ordering::Relaxed)),
                f32::from_bits(s.peak[1].load(Ordering::Relaxed)),
            ],
            last_error: s.error(),
        }
    }

    /// The peak of each channel since the last call (linear), for the level meter: reading it
    /// clears it, so every reading covers exactly one meter window.
    #[must_use]
    pub fn level(&self) -> [f32; 2] {
        [
            f32::from_bits(self.shared.peak[0].swap(0, Ordering::Relaxed)),
            f32::from_bits(self.shared.peak[1].swap(0, Ordering::Relaxed)),
        ]
    }

    /// Where the timeline was when the take's audio was captured, once the master clock was
    /// running for a callback; `None` while the transport has not played during this take (then
    /// the take has no timeline of its own to line up with) and without an output.
    #[must_use]
    pub fn anchor(&self) -> Option<ClockAnchor> {
        if !self.shared.anchored.load(Ordering::Acquire) {
            return None;
        }
        let flicks = self.shared.anchor_flicks.load(Ordering::Relaxed);
        Some(ClockAnchor {
            frame: self.shared.anchor_frame.load(Ordering::Relaxed),
            at: Time::from_flicks(flicks).unwrap_or(Time::ZERO),
            generation: self.shared.anchor_generation.load(Ordering::Relaxed),
        })
    }

    /// Whether the device went away, and what the backend said about it.
    #[must_use]
    pub fn interrupted(&self) -> Option<String> {
        if !self.shared.lost.load(Ordering::Acquire) {
            return None;
        }
        Some(
            self.shared
                .error()
                .unwrap_or_else(|| "the input device went away".to_owned()),
        )
    }

    /// Waits until the device has handed in `frames` frames, or `timeout` passes; reports
    /// whether it got there. For tests and for a count-in that must be over before the take.
    #[must_use]
    pub fn wait_for_frames(&self, frames: u64, timeout: StdDuration) -> bool {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if self.shared.captured.load(Ordering::Relaxed) >= frames {
                return true;
            }
            if self.shared.lost.load(Ordering::Acquire) || std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(DRAIN_POLL);
        }
    }

    /// Stops the device, writes everything captured into the file and closes it.
    ///
    /// # Errors
    /// `Io` when the file could not be finished (what was flushed at the last checkpoint is
    /// still on disk), `Thread` when the writer thread did not answer.
    pub fn finish(mut self) -> Result<Capture, InputError> {
        let interrupted = self.interrupted();
        let frames = self.shutdown(false)?;
        let dropped = self.shared.dropped.load(Ordering::Relaxed);
        Ok(Capture {
            path: std::mem::take(&mut self.path),
            rate: self.info.rate,
            channels: self.info.channels,
            frames,
            dropped,
            interrupted,
        })
    }

    /// Stops the device and removes the file: the take is gone.
    pub fn cancel(mut self) {
        if let Err(e) = self.shutdown(true) {
            tracing::warn!(error = %e, "a cancelled recording did not close cleanly");
        }
    }

    /// Ends the take: the writer thread drops the stream, drains what is left and either
    /// finishes or deletes the file.
    fn shutdown(&mut self, cancel: bool) -> Result<u64, InputError> {
        let Some(writer) = self.writer.take() else {
            return Ok(self.shared.written.load(Ordering::Relaxed));
        };
        if cancel {
            self.shared.cancel.store(true, Ordering::Release);
        }
        self.shared.stop.store(true, Ordering::Release);
        writer.thread().unpark();
        match writer.join() {
            Ok(result) => result,
            Err(_) => Err(InputError::Thread("the recording thread panicked".into())),
        }
    }
}

impl Drop for AudioInput {
    fn drop(&mut self) {
        // A take nobody finished is a take nobody wants: the stream closes and the file goes.
        if self.writer.is_some() {
            let _ = self.shutdown(true);
        }
    }
}

/// Moves what the device captured into the file, and publishes the peak and the count.
///
/// `phase` is the channel the next sample belongs to: a ring chunk can begin in the middle of a
/// frame, and the level meter is per channel, so it is carried across calls.
fn drain(
    consumer: &mut Consumer<f32>,
    wav: &mut WavWriter,
    shared: &InputShared,
    channels: usize,
    phase: &mut usize,
) -> std::io::Result<()> {
    loop {
        let available = consumer.slots();
        if available == 0 {
            return Ok(());
        }
        let Ok(chunk) = consumer.read_chunk(available) else {
            return Ok(());
        };
        let (first, second) = chunk.as_slices();
        let mut peak = [0.0f32; 2];
        for part in [first, second] {
            for s in part {
                let slot = &mut peak[(*phase).min(1)];
                *slot = slot.max(s.abs());
                *phase = (*phase + 1) % channels;
            }
            wav.write(part)?;
        }
        // A mono take drives both meter channels: the editor shows one bar either way.
        if channels == 1 {
            peak[1] = peak[0];
        }
        shared.raise_peak(peak);
        shared.written.store(wav.frames(), Ordering::Relaxed);
        chunk.commit_all();
    }
}

/// The writer thread: opens the stream, creates the file, drains the ring into it, and closes
/// both. Returns the frames the file holds.
fn run(
    mut backend: Box<dyn InputBackend>,
    request: &InputRequest,
    path: &Path,
    checkpoint: StdDuration,
    shared: &Arc<InputShared>,
    clock: Option<AudioClock>,
    ready: &std::sync::mpsc::SyncSender<Result<InputInfo, InputError>>,
) -> Result<u64, InputError> {
    // The ring must exist before the stream it feeds, so it is sized from the request: the
    // channel count the stream will keep at most, and 48 kHz, which makes it `RING_SECONDS` at
    // the usual rate and half that at 96 kHz. Either is far more than a writer thread that is
    // descheduled for a moment can need.
    let slots = (48_000 * RING_SECONDS as usize * usize::from(request.channels.max(1)))
        .max(usize::from(request.channels.max(1)) * 4096);
    let (producer, mut consumer) = RingBuffer::<f32>::new(slots);
    let sink = CaptureSink {
        ring: producer,
        shared: Arc::clone(shared),
        clock,
    };
    let errors = InputErrors {
        shared: Arc::clone(shared),
    };
    let stream = match backend.open(request, sink, errors) {
        Ok(stream) => stream,
        Err(e) => {
            // Nothing was created: no device is open and no file is on disk.
            let _ = ready.send(Err(e.clone()));
            shared
                .state
                .store(RecordState::Stopped.to_u8(), Ordering::Release);
            return Err(e);
        }
    };
    let info = stream.info();
    let channels = usize::from(info.channels.max(1));
    let mut wav = match WavWriter::create(path, info.rate.hz(), info.channels) {
        Ok(wav) => wav,
        Err(e) => {
            drop(stream);
            let e = InputError::Io(format!("cannot create `{}`: {e}", path.display()));
            let _ = ready.send(Err(e.clone()));
            shared
                .state
                .store(RecordState::Stopped.to_u8(), Ordering::Release);
            return Err(e);
        }
    };
    let _ = ready.send(Ok(info.clone()));
    let millis = u64::try_from(checkpoint.as_millis())
        .unwrap_or(5_000)
        .max(1);
    let every = u64::from(info.rate.hz()) * millis / 1000;
    let mut failure = None;
    let mut stream = Some(stream);
    let mut phase = 0;
    while !shared.stop.load(Ordering::Acquire) {
        if let Err(e) = drain(&mut consumer, &mut wav, shared, channels, &mut phase) {
            failure = Some(InputError::Io(e.to_string()));
            break;
        }
        if wav.checkpoint_due(every)
            && let Err(e) = wav.checkpoint()
        {
            failure = Some(InputError::Io(e.to_string()));
            break;
        }
        if shared.lost.load(Ordering::Acquire) {
            shared
                .state
                .store(RecordState::Interrupted.to_u8(), Ordering::Release);
            break;
        }
        std::thread::park_timeout(DRAIN_POLL);
    }
    // The stream goes first: once it is dropped the device is stopped and no further sample can
    // reach the ring, so the drain below is the last one.
    drop(stream.take());
    let cancelled = shared.cancel.load(Ordering::Acquire);
    if shared.state.load(Ordering::Acquire) != RecordState::Interrupted.to_u8() {
        shared
            .state
            .store(RecordState::Stopped.to_u8(), Ordering::Release);
    }
    if cancelled {
        drop(wav);
        if let Err(e) = std::fs::remove_file(path) {
            tracing::warn!(path = %path.display(), error = %e, "cannot remove a cancelled take");
        }
        return Ok(0);
    }
    if failure.is_none()
        && let Err(e) = drain(&mut consumer, &mut wav, shared, channels, &mut phase)
    {
        failure = Some(InputError::Io(e.to_string()));
    }
    // The file is closed either way: what the last checkpoint flushed is on disk, and
    // `wav::repair` recovers whatever came after it.
    let finished = wav
        .finish()
        .map_err(|e| InputError::Io(format!("cannot finish `{}`: {e}", path.display())));
    let result = failure.map_or(finished, Err);
    match &result {
        Ok(frames) => shared.written.store(*frames, Ordering::Relaxed),
        Err(e) => shared.set_error(e.to_string()),
    }
    result
}
