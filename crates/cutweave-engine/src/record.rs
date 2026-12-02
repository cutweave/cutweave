// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine's part of voiceover recording (WP-2E.04): [`EngineRecorder`] owns the input
//! device, the file in the open project's `generated/recordings/` folder and the one take that
//! may be running, and publishes `audio.recording` while it runs.
//!
//! - **Where a take goes.** `<project>/generated/recordings/<media id>.wav`. The id is new to
//!   the document and to the folder; the registration `audio.record_stop` commits names both,
//!   so replaying the journal writes nothing and gives the same document. With
//!   `--deterministic-ids` the id comes from a seeded stream of its own, as imported frames do.
//! - **An untitled document** has no project folder: the call is `Invalid` and asks the person
//!   to save first. Recording straight into the temporary folder would lose the take on the
//!   next open.
//! - **One take at a time.** A second `audio.record_start` is a `Conflict`.
//! - **Where the clip goes.** The capture callback reads the master clock at the first frame it
//!   is running for (`ClockAnchor`): one file offset tied to one timeline position, with the
//!   device's own capture latency already out of it. From that the clip's position follows, so
//!   the count-in, the pre-roll while the transport starts and the input latency are measured
//!   rather than added up (`place`). The anchor wins over the position that was asked for: a
//!   take recorded while the timeline was before it goes where it was sung instead of being
//!   thrown away. `latency_ms` trims the result (the measured round trip of Settings > Audio).
//! - **With nothing playing** there is no timeline to line up with, and the arithmetic stands
//!   in: the clip goes where it was asked for, skipping the count-in and what the devices
//!   report. `audio.record_stop` says which of the two placed it (`anchored`).
//! - **Nothing records by itself, and no take outlives its reason.** The stream opens in
//!   `start` and nowhere else, and it is closed and the file removed on `cancel`, when the
//!   project closes ([`EngineRecorder::project_closing`]) and at shutdown. A device that goes
//!   away ends the take but keeps the file, so `audio.record_stop` can still place what was
//!   sung.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration as StdDuration;

use cutweave_audio::{
    AudioInput, AudioOutput, Capture, DEFAULT_BUFFER_FRAMES, InputConfig, InputDevice, InputError,
    OutputDevice, RecordState,
};
use cutweave_commands::{CmdError, ConflictReason, DocHandle};
use cutweave_model::{Duration, FLICKS_PER_SECOND, IdGen, MediaId, SeededGen, Time, Uuid7Gen};
use cutweave_ops::audio::{
    AudioInputDevice, AudioOutputDevice, AudioRecording, DeviceChoice, DevicesInUse,
    RecordPlacement, RecordRequest, Recorder, RecordingStarted, RecordingState, RecordingStopped,
};

use crate::events::{EngineEvent, EventBus};

/// Mixed into the `--deterministic-ids` seed for the ids of recordings: a stream separate from
/// the document's (which only a transaction may advance).
const RECORD_ID_STREAM: u64 = 0x5245_434F_5244_5321; // "RECORDS!"

/// The folder of a project the takes go into, relative to its root (also where an open looks
/// for the takes a crash left behind, [`crate::takes`]).
pub(crate) const RECORDINGS_DIR: [&str; 2] = ["generated", "recordings"];

/// How many ids are tried before giving up on finding a free one.
const ID_ATTEMPTS: usize = 4096;

/// How often `audio.recording` is published (as the meters are, WP-2E.02).
const EVENT_PERIOD: StdDuration = StdDuration::from_millis(33);

/// How long `start` waits for the device's first audio, so the latency it reports is known
/// before the take's compensation is worked out.
const FIRST_FRAME_WAIT: StdDuration = StdDuration::from_millis(200);

/// Levels at or below this are reported as `null` (silence).
const LEVEL_FLOOR_DB: f64 = -144.0;

/// `20 log10(x)`, `None` for silence.
fn level_db(linear: f32) -> Option<f64> {
    let linear = f64::from(linear);
    (linear > 0.0)
        .then(|| 20.0 * linear.log10())
        .filter(|db| db.is_finite() && *db > LEVEL_FLOOR_DB)
}

/// `d` as whole flicks of `frames` frames at `rate`.
pub(crate) fn duration_of_frames(frames: u64, rate: u32) -> Duration {
    let rate = i128::from(rate.max(1));
    let flicks = i128::from(frames) * i128::from(FLICKS_PER_SECOND) / rate;
    Duration::from_flicks(i64::try_from(flicks).unwrap_or(i64::MAX)).unwrap_or(Duration::MAX)
}

/// A `std` duration as flicks.
fn flicks_of(d: StdDuration) -> Duration {
    let nanos = i128::try_from(d.as_nanos()).unwrap_or(i128::MAX);
    let flicks = nanos.saturating_mul(i128::from(FLICKS_PER_SECOND)) / 1_000_000_000;
    Duration::from_flicks(i64::try_from(flicks).unwrap_or(i64::MAX)).unwrap_or(Duration::ZERO)
}

/// The take that is running.
struct Active {
    input: Arc<AudioInput>,
    media_id: MediaId,
    path: PathBuf,
    placement: RecordPlacement,
    /// Where the clip was asked to go.
    at: Time,
    /// The count-in the person asked for (skipped at the front of the take).
    count_in: Duration,
    /// The compensation `latency_ms` asked for on top of what the clock and the device report.
    extra: Duration,
    /// What the clip would skip with no clock to anchor against (the arithmetic fallback).
    estimate: Duration,
    device: String,
    rate: u32,
    channels: u16,
    pump: Option<Pump>,
}

/// Where a take of `whole` goes and how much of its file the clip skips.
///
/// `first` is the timeline position of the take's first sample, from the clock anchor
/// (`EngineRecorder::anchor_position`); without one the take is placed where it was asked for,
/// skipping `fallback` (the count-in plus what the devices report).
///
/// With an anchor the clip skips the file up to the position that was asked for and starts
/// there. The anchor wins over that position: a take recorded while the timeline was before it
/// goes where it was sung, with nothing skipped, rather than being thrown away for holding
/// nothing at `at`.
fn place(at: Time, fallback: Duration, first: Option<i64>, whole: Duration) -> Placed {
    let Some(first) = first else {
        return Placed {
            at,
            source_in: fallback,
            anchored: false,
        };
    };
    let ahead = at.flicks() - first;
    let skip = if ahead > 0 && ahead < whole.flicks() {
        ahead
    } else {
        if ahead >= whole.flicks() && !whole.is_zero() {
            tracing::info!(
                "the timeline was before the position asked for while recording: the take goes \
                 where it was sung"
            );
        }
        0
    };
    Placed {
        at: Time::from_flicks(first.saturating_add(skip)).unwrap_or(Time::ZERO),
        source_in: Duration::from_flicks(skip).unwrap_or(Duration::ZERO),
        anchored: true,
    }
}

/// Where a take's clip goes, from [`place`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Placed {
    /// Where the clip starts on the timeline.
    at: Time,
    /// How much of the file it skips.
    source_in: Duration,
    /// Whether the clock anchored it (else the arithmetic did).
    anchored: bool,
}

/// Where the playhead is, when there is one to ask.
pub(crate) type PlayheadFn = Arc<dyn Fn() -> Option<Time> + Send + Sync>;

/// The input an engine records from when nothing chose one: `CUTWEAVE_AUDIO_INPUT` when it is
/// set, else the silent input when `CUTWEAVE_AUDIO` asks for the null output, else the system
/// default. A run told to stay off the sound hardware (`CUTWEAVE_AUDIO=null`: CI, the user
/// flows) must never open a microphone: before this a take there recorded the real default
/// input, and F72's meter read the room.
pub(crate) fn input_from_env() -> InputDevice {
    input_for(
        std::env::var(cutweave_audio::INPUT_ENV).ok().as_deref(),
        std::env::var(cutweave_audio::AUDIO_ENV).ok().as_deref(),
    )
}

fn input_for(input: Option<&str>, audio: Option<&str>) -> InputDevice {
    match input.map(str::trim).filter(|v| !v.is_empty()) {
        Some(value) => InputDevice::parse(value),
        None if OutputDevice::parse(audio.unwrap_or("")) == OutputDevice::Null => InputDevice::Null,
        None => InputDevice::Default,
    }
}

/// How long `audio.set_devices` waits for the output to be playing on what was asked for.
const SETTLE_WAIT: StdDuration = StdDuration::from_secs(3);

/// What Settings > Audio chose for this computer, as `audio.set_devices` sent it (WP-2E.08).
#[derive(Clone, Debug, Default)]
struct Chosen {
    /// The input a take records from when it names none; `""` the system default.
    input: String,
    /// The output buffer asked for, in frames; `0` Auto.
    buffer: u32,
    /// The compensation a take adds when it names none, in ms.
    latency_ms: f64,
}

/// The name the null output goes by in the list of outputs: the engine plays on the wall clock,
/// there is no sound card to name.
const NULL_OUTPUT_NAME: &str = "Null output";

/// Records the takes of one engine.
pub(crate) struct EngineRecorder {
    /// What `audio.set_devices` chose.
    chosen: Mutex<Chosen>,
    /// The take that is running, if any.
    active: Mutex<Option<Active>>,
    /// The open document, for the ids already in use.
    doc: Mutex<Option<DocHandle>>,
    /// The open project's folder; `None` for an untitled document.
    root: Mutex<Option<PathBuf>>,
    /// The output, for the latency it reports; `None` with manual audio (tests).
    output: Mutex<Option<Arc<AudioOutput>>>,
    /// Where the playhead is (the default start of a take).
    playhead: Mutex<Option<PlayheadFn>>,
    /// Where `audio.recording` goes.
    events: EventBus,
    /// `--deterministic-ids`.
    seed: Option<u64>,
    /// `CUTWEAVE_AUDIO_INPUT`, or the configured input.
    device: InputDevice,
    /// A synthetic device the tests inject (one that is unplugged part-way, say); the silent
    /// input's own default otherwise.
    #[cfg(test)]
    fake: Mutex<Option<cutweave_audio::FakeInput>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The command error an input failure becomes. Keeping [`InputError::PermissionDenied`] apart
/// all the way to the wire is what lets the editor explain how to allow the microphone.
fn command_error(e: &InputError) -> CmdError {
    match e {
        InputError::PermissionDenied(_) => CmdError::permission_denied("microphone", e.to_string()),
        InputError::NoDevice | InputError::NoBackend | InputError::DeviceNotFound(_) => {
            CmdError::invalid("/device", e.to_string())
        }
        InputError::Unsupported(_) => CmdError::unsupported(e.to_string()),
        InputError::Io(_) | InputError::Backend(_) | InputError::Thread(_) => {
            CmdError::internal(e.to_string())
        }
        _ => CmdError::internal(e.to_string()),
    }
}

impl EngineRecorder {
    /// The input a take opens: the one it names, else the one Settings > Audio chose, unless the
    /// engine was told to stay off the hardware (a silent engine never opens a microphone).
    fn input_device(&self, named: Option<&str>, chosen: &Chosen) -> InputDevice {
        match named {
            Some(name) => InputDevice::Named(name.to_owned()),
            None if !chosen.input.is_empty() && self.device != InputDevice::Null => {
                InputDevice::Named(chosen.input.clone())
            }
            None => self.device.clone(),
        }
    }

    /// A recorder that publishes to `events` and records from `device`.
    pub(crate) fn new(events: EventBus, device: InputDevice, seed: Option<u64>) -> EngineRecorder {
        EngineRecorder {
            chosen: Mutex::new(Chosen::default()),
            active: Mutex::new(None),
            doc: Mutex::new(None),
            root: Mutex::new(None),
            output: Mutex::new(None),
            playhead: Mutex::new(None),
            events,
            seed,
            device,
            #[cfg(test)]
            fake: Mutex::new(None),
        }
    }

    /// Records from `fake` instead of the silent input's default (tests only).
    #[cfg(test)]
    pub(crate) fn set_fake(&self, fake: Option<cutweave_audio::FakeInput>) {
        *lock(&self.fake) = fake;
    }

    /// The output (for its latency) and where to read the playhead, once playback is up.
    pub(crate) fn attach(&self, output: Option<Arc<AudioOutput>>, playhead: Option<PlayheadFn>) {
        *lock(&self.output) = output;
        *lock(&self.playhead) = playhead;
    }

    /// Whether a take is capturing right now: what locks the transport (issue #296).
    ///
    /// A take whose device went away is not capturing any more, so the transport is free again
    /// at once, even though `audio.record_stop` can still place what was captured.
    pub(crate) fn is_recording(&self) -> bool {
        lock(&self.active)
            .as_ref()
            .is_some_and(|take| take.input.interrupted().is_none())
    }

    /// The document and project folder takes are recorded into from now on.
    pub(crate) fn set_document(&self, doc: Option<DocHandle>, root: Option<PathBuf>) {
        *lock(&self.doc) = doc;
        *lock(&self.root) = root;
    }

    /// Ends a take the project no longer has a place for: the stream closes and the file goes.
    /// Called when the document is about to be replaced or closed, and at shutdown.
    pub(crate) fn project_closing(&self) {
        let take = lock(&self.active).take();
        if let Some(take) = take {
            tracing::info!("the project closed while recording: the take is discarded");
            Self::end(take, true);
            self.publish(&AudioRecording {
                state: RecordingState::Stopped,
                level: [None, None],
                at: Time::ZERO,
                duration: Duration::ZERO,
                count_in_left: None,
                device: String::new(),
            });
        }
    }

    /// Closes the take's stream, and (`cancel`) removes its file.
    fn end(mut take: Active, cancel: bool) -> Option<Capture> {
        drop(take.pump.take());
        // The pump held the last other reference; this cannot fail in practice, and a take
        // that somehow stayed shared is still closed when the last reference goes.
        match Arc::try_unwrap(take.input) {
            Ok(input) if cancel => {
                input.cancel();
                None
            }
            Ok(input) => match input.finish() {
                Ok(capture) => Some(capture),
                Err(e) => {
                    tracing::warn!(error = %e, "the take did not close cleanly");
                    None
                }
            },
            Err(shared) => {
                tracing::warn!("the recording is still shared; it closes with its last reader");
                drop(shared);
                None
            }
        }
    }

    /// Publishes one `audio.recording`.
    fn publish(&self, event: &AudioRecording) {
        self.events.publish(EngineEvent::Audio(
            cutweave_ops::audio::AudioEvent::Recording(event.clone()),
        ));
    }

    /// A media id neither the document nor `dir` uses, and the file it names.
    fn fresh(&self, dir: &Path) -> Result<(MediaId, PathBuf), CmdError> {
        let snapshot = lock(&self.doc).as_ref().map(DocHandle::snapshot);
        let mut seeded = self
            .seed
            .map(|seed| SeededGen::new(seed ^ RECORD_ID_STREAM));
        let mut random = Uuid7Gen;
        for _ in 0..ID_ATTEMPTS {
            let raw = match &mut seeded {
                Some(ids) => ids.next_u128(),
                None => random.next_u128(),
            };
            let id = MediaId::from_u128(raw);
            let path = dir.join(format!("{id}.wav"));
            let taken = snapshot
                .as_ref()
                .is_some_and(|s| s.doc.media.contains_key(&id));
            if !taken && !path.exists() {
                return Ok((id, path));
            }
        }
        Err(CmdError::internal(
            "no free name was found for the take in the project's generated/recordings folder",
        ))
    }

    /// The timeline position the take's very first sample belongs to, from the anchor the
    /// capture callback read; `None` when nothing played during the take (then there is no
    /// timeline to line up with) or the engine has no output.
    ///
    /// The anchor gives the position of a known file offset, so the frames before it -- the
    /// pre-roll while the transport was starting -- are measured, not assumed, and the device's
    /// own capture latency is already out of it. `latency_ms` trims the result.
    fn anchor_position(&self, take: &Active) -> Option<i64> {
        let anchor = take.input.anchor()?;
        if lock(&self.output)
            .as_ref()
            .is_some_and(|o| o.clock().generation() != anchor.generation)
        {
            // A seek during the take: the file no longer runs alongside the timeline it was
            // anchored to. The clip still goes where the take's audio began (WP-2E.04, as built).
            tracing::warn!(
                "the timeline was moved while recording: the take is placed where it began"
            );
        }
        let before = duration_of_frames(anchor.frame, take.rate);
        Some(
            anchor
                .at
                .flicks()
                .saturating_sub(before.flicks())
                .saturating_sub(take.extra.flicks())
                .max(0),
        )
    }

    /// The round trip to make up for: what the input and the output report.    /// The round trip to make up for: what the input and the output report.
    fn default_latency(&self, input: StdDuration) -> Duration {
        let output = lock(&self.output)
            .as_ref()
            .map_or(StdDuration::ZERO, |o| o.stats().latency);
        flicks_of(input + output)
    }
}

impl Recorder for EngineRecorder {
    fn devices(&self) -> Result<Vec<AudioInputDevice>, CmdError> {
        let devices = cutweave_audio::input_devices().map_err(|e| command_error(&e))?;
        let mut out: Vec<AudioInputDevice> = devices
            .into_iter()
            .map(|d| AudioInputDevice {
                id: d.id,
                name: d.name,
                default: d.is_default,
                rate: d.default_rate,
                channels: d.channels,
            })
            .collect();
        out.sort_by_key(|d| !d.default);
        Ok(out)
    }

    fn start(&self, request: RecordRequest) -> Result<RecordingStarted, CmdError> {
        let mut active = lock(&self.active);
        if active.is_some() {
            return Err(CmdError::conflict(
                ConflictReason::ItemInGesture,
                "a voiceover is already being recorded; stop it first (audio.record_stop)",
            ));
        }
        let Some(root) = lock(&self.root).clone() else {
            return Err(CmdError::invalid(
                "",
                "the project has never been saved, so it has no folder to record into; save it \
                 first (project.save_as), then record",
            ));
        };
        let dir = RECORDINGS_DIR.iter().fold(root, |dir, part| dir.join(part));
        // No folder in the message (#347); it is the project's own recordings folder.
        std::fs::create_dir_all(&dir).map_err(|e| {
            CmdError::internal(format!(
                "cannot create the recordings folder of the project: {e}"
            ))
        })?;
        let (media_id, path) = self.fresh(&dir)?;
        // An engine on the silent input stays on it even when a device is named: a run told to
        // keep its hands off the hardware (CI, headless MCP) must never open a microphone.
        let chosen = lock(&self.chosen).clone();
        let config = InputConfig {
            device: self.input_device(request.device.as_deref(), &chosen),
            channels: request
                .channels
                .unwrap_or(cutweave_audio::MAX_RECORD_CHANNELS),
            // Only the tests inject one; the silent input uses its own default otherwise.
            #[cfg(test)]
            fake: *lock(&self.fake),
            ..InputConfig::new(self.device.clone())
        };
        let clock = lock(&self.output).as_ref().map(|o| o.clock());
        let input = match clock {
            Some(clock) => AudioInput::start_against(config, &path, clock),
            None => AudioInput::start(config, &path),
        }
        .map_err(|e| command_error(&e))?;
        let info = input.info().clone();
        // The latency is known from the first callback on, which is a device period away: the
        // wait is bounded and it also proves the device really hands audio in.
        if !input.wait_for_frames(1, FIRST_FRAME_WAIT) {
            tracing::warn!(
                device = %info.device,
                "the input device opened but handed nothing in yet; recording goes on"
            );
        }
        let at = request
            .at
            .or_else(|| lock(&self.playhead).as_ref().and_then(|f| f()))
            .unwrap_or(Time::ZERO);
        // What the clip will skip if the transport never plays during the take: the count-in
        // plus what the devices report. A take recorded against playback is anchored from the
        // master clock instead (see `placement`), which measures this instead of adding it up.
        let extra = request
            .latency
            .unwrap_or_else(|| flicks_of(StdDuration::from_secs_f64(chosen.latency_ms / 1000.0)));
        let estimate = self
            .default_latency(input.stats().latency)
            .saturating_add(extra);
        let input = Arc::new(input);
        let device = info.device.clone();
        let take = Active {
            input: Arc::clone(&input),
            media_id,
            path,
            placement: request.placement,
            at,
            count_in: request.count_in,
            extra,
            estimate,
            device: device.clone(),
            rate: info.rate.hz(),
            channels: info.channels,
            pump: None,
        };
        let started = RecordingStarted {
            device,
            rate: take.rate,
            channels: take.channels,
            at,
            count_in: take.count_in,
            latency: estimate,
        };
        let pump = Pump::spawn(
            Arc::clone(&input),
            self.events.clone(),
            PumpTake {
                at,
                count_in: take.count_in,
                source_in: take.count_in.saturating_add(estimate),
                device: take.device.clone(),
                rate: take.rate,
            },
        );
        *active = Some(Active { pump, ..take });
        tracing::info!(
            device = %started.device,
            rate = started.rate,
            channels = started.channels,
            at = at.flicks(),
            "recording a voiceover"
        );
        Ok(started)
    }

    fn stop(&self, cancel: bool) -> Result<RecordingStopped, CmdError> {
        let Some(take) = lock(&self.active).take() else {
            return Err(CmdError::conflict(
                ConflictReason::ItemInGesture,
                "nothing is being recorded (audio.record_start starts a take)",
            ));
        };
        let interrupted = take.input.interrupted();
        let dropped = take.input.stats().dropped;
        let (media_id, placement) = (take.media_id, take.placement.clone());
        let path = take.path.clone();
        let (rate, asked) = (take.rate, take.at);
        let device = take.device.clone();
        // The anchor is final by now; the file's length is known only once the stream is closed
        // and the writer has drained, so the placement is worked out between the two.
        let first = self.anchor_position(&take);
        let fallback = take.count_in.saturating_add(take.estimate);
        let capture = EngineRecorder::end(take, cancel);
        let whole = capture
            .as_ref()
            .map_or(Duration::ZERO, |c| duration_of_frames(c.frames, rate));
        let placed = place(asked, fallback, first, whole);
        let anchored = placed.anchored;
        self.publish(&AudioRecording {
            state: RecordingState::Stopped,
            level: [None, None],
            at: placed.at,
            duration: Duration::ZERO,
            count_in_left: None,
            device,
        });
        let nothing = || RecordingStopped {
            media_id,
            path: None,
            at: asked,
            source_in: Duration::ZERO,
            duration: Duration::ZERO,
            placement: placement.clone(),
            dropped,
            interrupted: interrupted.clone(),
            anchored,
        };
        if capture.is_none() {
            // Cancelled, or the file could not be closed: nothing to register.
            return Ok(nothing());
        }
        let duration = whole.saturating_sub(placed.source_in);
        if duration.is_zero() {
            // Only the count-in and the latency made it into the file: there is no take.
            self.discard(&path.to_string_lossy());
            return Ok(nothing());
        }
        let (at, source_in) = (placed.at, placed.source_in);
        Ok(RecordingStopped {
            media_id,
            path: Some(path.to_string_lossy().into_owned()),
            at,
            source_in,
            duration,
            placement,
            dropped,
            interrupted,
            anchored,
        })
    }

    fn discard(&self, path: &str) {
        if let Err(e) = std::fs::remove_file(path) {
            tracing::warn!(path, error = %e, "cannot remove an unused take");
        }
    }

    fn output_devices(&self) -> Result<Vec<AudioOutputDevice>, CmdError> {
        let Some(output) = lock(&self.output).clone() else {
            return Ok(Vec::new());
        };
        if output.target().0 == OutputDevice::Null {
            return Ok(vec![AudioOutputDevice {
                id: "null".to_owned(),
                name: NULL_OUTPUT_NAME.to_owned(),
                default: true,
                rate: Some(output.rate().hz()),
                channels: Some(2),
            }]);
        }
        let devices = cutweave_audio::output_devices()
            .map_err(|e| CmdError::internal(format!("cannot list the outputs: {e}")))?;
        let mut out: Vec<AudioOutputDevice> = devices
            .into_iter()
            .map(|d| AudioOutputDevice {
                id: d.id,
                name: d.name,
                default: d.is_default,
                rate: d.default_rate,
                channels: d.channels,
            })
            .collect();
        out.sort_by_key(|d| !d.default);
        Ok(out)
    }

    fn output_in_use(&self) -> Option<String> {
        let output = lock(&self.output).clone()?;
        let info = output.info()?;
        Some(if info.host == "null" {
            NULL_OUTPUT_NAME.to_owned()
        } else {
            info.device
        })
    }

    fn set_devices(&self, choice: DeviceChoice) -> Result<DevicesInUse, CmdError> {
        let output = lock(&self.output).clone().ok_or_else(|| {
            CmdError::unsupported(
                "choosing devices needs the audio subsystem, which this engine does not run",
            )
        })?;
        let in_force = {
            let mut chosen = lock(&self.chosen);
            if let Some(input) = choice.input {
                chosen.input = input;
            }
            if let Some(buffer) = choice.buffer {
                chosen.buffer = buffer;
            }
            if let Some(ms) = choice.latency_ms {
                chosen.latency_ms = ms;
            }
            chosen.clone()
        };
        let (device, _) = output.target();
        let device = match (&device, choice.output) {
            // The null output has no other device to move to: choosing "the" device it lists, or
            // the system default, leaves it where it is.
            (OutputDevice::Null, _) | (_, None) => device,
            (_, Some(name)) if name.is_empty() => OutputDevice::Default,
            (_, Some(name)) => OutputDevice::Named(name),
        };
        let frames = match in_force.buffer {
            0 => DEFAULT_BUFFER_FRAMES,
            n => n,
        };
        output.set_target(device, Some(frames));
        let waited = std::time::Instant::now();
        while !output.settled() && waited.elapsed() < SETTLE_WAIT {
            std::thread::sleep(StdDuration::from_millis(5));
        }
        Ok(DevicesInUse {
            output: self.output_in_use(),
            input: in_force.input,
            buffer: in_force.buffer,
            latency_ms: in_force.latency_ms,
        })
    }
}

/// What the pump needs to describe the take it watches.
struct PumpTake {
    at: Time,
    count_in: Duration,
    source_in: Duration,
    device: String,
    rate: u32,
}

/// The thread that publishes `audio.recording` while a take runs: the level, how much is in the
/// file and what is left of the count-in.
struct Pump {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Pump {
    fn spawn(input: Arc<AudioInput>, events: EventBus, take: PumpTake) -> Option<Pump> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("cutweave-audio-recording".into())
            .spawn(move || {
                while !flag.load(Ordering::Acquire) {
                    std::thread::park_timeout(EVENT_PERIOD);
                    let going = input.stats();
                    let level = input.level();
                    let captured = duration_of_frames(going.captured, take.rate);
                    let state = match going.state {
                        RecordState::Interrupted => RecordingState::Interrupted,
                        RecordState::Stopped => RecordingState::Stopped,
                        RecordState::Recording if captured < take.count_in => {
                            RecordingState::CountIn
                        }
                        RecordState::Recording => RecordingState::Recording,
                    };
                    events.publish(EngineEvent::Audio(
                        cutweave_ops::audio::AudioEvent::Recording(AudioRecording {
                            state,
                            level: [level_db(level[0]), level_db(level[1])],
                            at: take.at,
                            duration: duration_of_frames(going.written, take.rate)
                                .saturating_sub(take.source_in),
                            count_in_left: (captured < take.count_in)
                                .then(|| take.count_in.saturating_sub(captured)),
                            device: take.device.clone(),
                        }),
                    ));
                }
            })
            .map_err(
                |e| tracing::warn!(error = %e, "no recording thread: audio.recording stays silent"),
            )
            .ok()?;
        Some(Pump {
            stop,
            thread: Some(thread),
        })
    }
}

impl Drop for Pump {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            if thread.join().is_err() {
                tracing::error!("the recording event thread panicked");
            }
        }
    }
}

impl Drop for EngineRecorder {
    fn drop(&mut self) {
        // The engine is going away: a take nobody stopped is closed and its file removed.
        let take = lock(&self.active).take();
        if let Some(take) = take {
            EngineRecorder::end(take, true);
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use cutweave_model::SequenceId;
    use cutweave_ops::timeline::PlacementMode;

    use super::*;

    /// A folder of this test's own, removed at the end.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Temp {
            let dir = std::env::temp_dir().join(format!(
                "cutweave-engine-record-{}-{name}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Temp(dir)
        }

        /// The folder takes land in.
        fn recordings(&self) -> PathBuf {
            RECORDINGS_DIR
                .iter()
                .fold(self.0.clone(), |dir, part| dir.join(part))
        }

        /// The one take in it, if there is one.
        fn take(&self) -> Option<PathBuf> {
            let mut files: Vec<PathBuf> = std::fs::read_dir(self.recordings())
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .collect();
            files.sort();
            files.pop()
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A recorder on the silent input, recording into `root` (`None`: an untitled document).
    fn recorder(root: Option<PathBuf>) -> EngineRecorder {
        let recorder = EngineRecorder::new(EventBus::new(16), InputDevice::Null, Some(7));
        recorder.set_document(None, root);
        recorder
    }

    fn request() -> RecordRequest {
        RecordRequest {
            device: None,
            channels: Some(1),
            at: Some(Time::from_secs(2).unwrap()),
            count_in: Duration::ZERO,
            latency: None,
            placement: RecordPlacement {
                sequence: SequenceId::from_u128(7),
                track: None,
                mode: PlacementMode::NewTrack,
                name: "Voiceover 00:00:02:00".to_owned(),
            },
        }
    }

    /// Waits until the take holds more than `flicks` of audio, so a stop keeps it.
    fn wait_for_audio(dir: &Temp, more_than: Duration) {
        let bytes = u64::try_from(more_than.flicks()).unwrap_or(0) * 4 * 48_000
            / u64::try_from(FLICKS_PER_SECOND).unwrap_or(1);
        let deadline = std::time::Instant::now() + StdDuration::from_secs(10);
        loop {
            let big_enough = dir
                .take()
                .and_then(|p| std::fs::metadata(p).ok())
                .is_some_and(|m| m.len() > 44 + bytes);
            if big_enough || std::time::Instant::now() >= deadline {
                return;
            }
            std::thread::sleep(StdDuration::from_millis(10));
        }
    }

    #[test]
    fn frames_become_flicks() {
        assert_eq!(
            duration_of_frames(48_000, 48_000),
            Duration::from_secs(1).unwrap()
        );
        assert_eq!(duration_of_frames(0, 48_000), Duration::ZERO);
        assert_eq!(
            flicks_of(StdDuration::from_millis(500)),
            Duration::from_flicks(FLICKS_PER_SECOND / 2).unwrap()
        );
    }

    #[test]
    fn levels_are_decibels_and_silence_is_null() {
        assert_eq!(level_db(0.0), None);
        assert_eq!(level_db(1.0), Some(0.0));
        assert!(level_db(0.5).unwrap() < -5.0);
    }

    #[test]
    fn the_placement_rule() {
        let at = Time::from_secs(2).unwrap();
        let count_in = Duration::from_secs(3).unwrap();
        let second = Duration::from_secs(1).unwrap();
        // No anchor: the clip goes where it was asked for, skipping the count-in and what the
        // devices report.
        let placed = place(at, count_in, None, Duration::from_secs(9).unwrap());
        assert_eq!(
            (placed.at, placed.source_in, placed.anchored),
            (at, count_in, false)
        );
        // Anchored: the take began a second before the position asked for (the count-in and the
        // pre-roll), so that second is skipped and the clip starts where it was asked for.
        let first = at.flicks() - second.flicks();
        let placed = place(at, count_in, Some(first), Duration::from_secs(9).unwrap());
        assert_eq!(
            (placed.at, placed.source_in, placed.anchored),
            (at, second, true)
        );
        // The take began after the position asked for: nothing to skip, the clip goes where the
        // audio is.
        let later = at.flicks() + second.flicks();
        let placed = place(at, count_in, Some(later), Duration::from_secs(9).unwrap());
        assert_eq!(placed.source_in, Duration::ZERO);
        assert_eq!(placed.at.flicks(), later);
        // The take holds nothing at or after the position asked for: it goes where it was sung
        // rather than being thrown away.
        let placed = place(at, count_in, Some(0), second);
        assert_eq!((placed.at, placed.source_in), (Time::ZERO, Duration::ZERO));
        // A take that captured nothing yet: the same, and never a skip past its own end.
        let placed = place(at, count_in, Some(0), Duration::ZERO);
        assert_eq!((placed.at, placed.source_in), (Time::ZERO, Duration::ZERO));
    }

    #[test]
    fn an_untitled_document_is_asked_to_be_saved_first() {
        let error = recorder(None).start(request()).unwrap_err();
        let CmdError::Invalid { path, msg, .. } = error else {
            panic!("expected Invalid");
        };
        assert_eq!(path, "");
        assert!(msg.contains("save it first"), "{msg}");
    }

    #[test]
    fn nothing_records_until_it_is_started_and_only_one_take_runs() {
        let dir = Temp::new("one");
        let recorder = recorder(Some(dir.0.clone()));
        // Nothing opened a device or wrote a file on its own.
        assert!(dir.take().is_none());
        assert_eq!(
            recorder.stop(false).unwrap_err().code(),
            "conflict",
            "stopping without a take is a conflict"
        );
        let started = recorder.start(request()).unwrap();
        assert_eq!(started.channels, 1);
        assert_eq!(started.rate, 48_000);
        assert_eq!(started.at, Time::from_secs(2).unwrap());
        assert!(started.latency > Duration::ZERO, "the device reports some");
        assert_eq!(recorder.start(request()).unwrap_err().code(), "conflict");
        recorder.stop(true).unwrap();
    }

    #[test]
    fn a_finished_take_keeps_its_file_and_what_it_was_for() {
        let dir = Temp::new("finish");
        let recorder = recorder(Some(dir.0.clone()));
        let started = recorder.start(request()).unwrap();
        wait_for_audio(
            &dir,
            started
                .latency
                .saturating_add(flicks_of(StdDuration::from_millis(50))),
        );
        let stopped = recorder.stop(false).unwrap();
        let path = stopped.path.expect("the take is kept");
        assert!(std::path::Path::new(&path).exists());
        assert!(
            path.ends_with(&format!("{}.wav", stopped.media_id)),
            "the file is named after the asset: {path}"
        );
        assert!(path.contains("recordings"), "{path}");
        assert_eq!(stopped.at, Time::from_secs(2).unwrap());
        assert_eq!(stopped.source_in, started.latency, "the latency is skipped");
        assert!(!stopped.anchored, "nothing played during the take");
        assert!(stopped.duration > Duration::ZERO);
        assert_eq!(stopped.dropped, 0);
        assert_eq!(stopped.interrupted, None);
        assert_eq!(stopped.placement.name, "Voiceover 00:00:02:00");
        assert_eq!(stopped.placement.mode, PlacementMode::NewTrack);
        // The file is a WAV that needs no repair.
        assert!(
            !cutweave_audio::input::wav::repair(std::path::Path::new(&path))
                .unwrap()
                .repaired
        );
        // Its id is free again only after it is registered; a second take gets another file.
        let again = recorder.start(request()).unwrap();
        assert_eq!(again.at, Time::from_secs(2).unwrap());
        recorder.stop(true).unwrap();
        assert!(std::path::Path::new(&path).exists(), "the first take stays");
    }

    /// A real (null) output, so the recorder has a master clock that runs by the wall clock.
    fn null_output() -> Arc<AudioOutput> {
        let (mixer, handle) = cutweave_audio::Mixer::new(
            cutweave_audio::MixerConfig::new(cutweave_model::SampleRate::HZ_48_000),
            Arc::new(cutweave_audio::ToneFactory::default()),
        )
        .expect("a mixer on the null output");
        let output = AudioOutput::start(mixer, cutweave_audio::OutputConfig::null())
            .map_err(|e| e.error)
            .expect("the null output starts");
        // The handle must outlive the output; the take only needs the clock to run.
        std::mem::forget(handle);
        Arc::new(output)
    }

    #[test]
    fn a_take_recorded_against_playback_is_anchored_by_the_clock() {
        // A take against a clock that really runs (the null output's, driven by the wall
        // clock): the clip must be anchored, not placed from arithmetic, and it must land where
        // the take's first sample was sung. How far that is from the truth on a real device is
        // the device's own reported-latency accuracy, which no test here can measure (the
        // as-built note says what was measured and how).
        let dir = Temp::new("anchored");
        let output = null_output();
        let recorder = recorder(Some(dir.0.clone()));
        recorder.attach(Some(Arc::clone(&output)), None);
        let clock = output.clock();
        output.play();
        let mut request = request();
        // The transport is already playing from the start of the sequence, as it is when a
        // person presses record during playback.
        request.at = Some(Time::ZERO);
        let started = recorder.start(request).unwrap();
        assert_eq!(started.at, Time::ZERO);
        // Some audio, with the clock running under it.
        wait_for_audio(&dir, flicks_of(StdDuration::from_millis(400)));
        let stopped = recorder.stop(false).unwrap();
        assert!(stopped.anchored, "a clock that runs anchors the take");
        assert!(stopped.path.is_some());
        assert!(stopped.duration > Duration::ZERO);
        // The take ran alongside the clock, so its end is near what was audible at the stop
        // (the teardown of the stream and the file is in this gap too, so it is a loose check).
        let heard = clock.position().flicks();
        let end = stopped.at.flicks() + stopped.duration.flicks();
        assert!(
            (end - heard).abs() < flicks_of(StdDuration::from_millis(500)).flicks(),
            "the take ends {} flicks from what was audible ({heard})",
            end - heard
        );
        // Nothing is skipped: the take begins at (or after) the position asked for, so its
        // first sample is its clip's first sample, and the clip starts where that sample was
        // sung -- within a few milliseconds of the start of the sequence.
        assert_eq!(stopped.source_in, Duration::ZERO);
        assert!(
            stopped.at.flicks() < flicks_of(StdDuration::from_millis(200)).flicks(),
            "the clip starts at {} flicks",
            stopped.at.flicks()
        );
    }

    #[test]
    fn a_take_with_no_clock_is_placed_from_the_count_in_and_the_latency() {
        let dir = Temp::new("unanchored");
        let recorder = recorder(Some(dir.0.clone()));
        let started = recorder.start(request()).unwrap();
        wait_for_audio(
            &dir,
            started
                .latency
                .saturating_add(flicks_of(StdDuration::from_millis(50))),
        );
        let stopped = recorder.stop(false).unwrap();
        assert!(!stopped.anchored, "nothing played: there is no anchor");
        assert_eq!(stopped.at, Time::from_secs(2).unwrap());
        assert_eq!(stopped.source_in, started.latency);
    }

    #[test]
    fn the_transport_lock_follows_what_is_capturing() {
        // What `FullSubsystems::invoke` asks before it refuses a pause, a seek or a shuttle
        // (issue #296). Every way a take can end must put it back, or the person is left with a
        // transport that refuses everything.
        let dir = Temp::new("lock");
        let rec = recorder(Some(dir.0.clone()));
        assert!(!rec.is_recording(), "nothing is being recorded");
        rec.start(request()).unwrap();
        assert!(rec.is_recording(), "a take locks the transport");
        rec.stop(true).unwrap();
        assert!(!rec.is_recording(), "a cancel releases it");

        // A project that closes takes the take with it.
        rec.start(request()).unwrap();
        rec.project_closing();
        assert!(!rec.is_recording(), "a project close releases it");

        // A start that is refused never takes it: this one has no project folder.
        let untitled = recorder(None);
        assert!(untitled.start(request()).is_err());
        assert!(!untitled.is_recording(), "a refused start takes no lock");

        // The engine shutting down drops the recorder, and `invoke` then finds none.
        let dropped = Temp::new("lock-drop");
        {
            let going = recorder(Some(dropped.0.clone()));
            going.start(request()).unwrap();
            assert!(going.is_recording());
        }
        assert!(dropped.take().is_none(), "and the take went with it");
    }

    #[test]
    fn a_device_that_goes_away_releases_the_transport_but_keeps_the_take() {
        let dir = Temp::new("lock-lost");
        let rec = EngineRecorder::new(EventBus::new(16), InputDevice::Null, Some(7));
        rec.set_document(None, Some(dir.0.clone()));
        let mut request = request();
        request.device = None;
        // The silent input, unplugged after a tenth of a second.
        rec.set_fake(Some(
            cutweave_audio::FakeInput::of(cutweave_audio::Signal::Silence).unplugged_after(4_800),
        ));
        rec.start(request).unwrap();
        assert!(rec.is_recording());
        let mut waited = StdDuration::ZERO;
        while rec.is_recording() && waited < StdDuration::from_secs(10) {
            std::thread::sleep(StdDuration::from_millis(10));
            waited += StdDuration::from_millis(10);
        }
        assert!(
            !rec.is_recording(),
            "a device that went away stops holding the transport"
        );
        // The take is still there to be placed, with what it captured.
        let stopped = rec.stop(false).unwrap();
        assert!(stopped.path.is_some(), "the take is kept");
        assert!(stopped.interrupted.is_some());
    }

    #[test]
    fn a_cancelled_take_leaves_no_file() {
        let dir = Temp::new("cancel");
        let recorder = recorder(Some(dir.0.clone()));
        recorder.start(request()).unwrap();
        wait_for_audio(&dir, Duration::ZERO);
        let stopped = recorder.stop(true).unwrap();
        assert_eq!(stopped.path, None);
        assert_eq!(stopped.duration, Duration::ZERO);
        assert!(dir.take().is_none(), "the file must be gone");
    }

    #[test]
    fn a_take_shorter_than_the_latency_is_no_take_at_all() {
        let dir = Temp::new("empty");
        let recorder = recorder(Some(dir.0.clone()));
        let mut request = request();
        // A count-in longer than anything that can be captured here: nothing usable is left.
        request.count_in = Duration::from_secs(10).unwrap();
        recorder.start(request).unwrap();
        let stopped = recorder.stop(false).unwrap();
        assert_eq!(stopped.path, None, "an empty take is not registered");
        assert!(dir.take().is_none(), "and its file is removed");
    }

    #[test]
    fn a_project_that_closes_takes_the_take_with_it() {
        let dir = Temp::new("closing");
        let recorder = recorder(Some(dir.0.clone()));
        recorder.start(request()).unwrap();
        wait_for_audio(&dir, Duration::ZERO);
        recorder.project_closing();
        assert!(dir.take().is_none(), "no take may outlive its project");
        assert_eq!(
            recorder.stop(false).unwrap_err().code(),
            "conflict",
            "there is nothing left to stop"
        );
    }

    #[test]
    fn a_recorder_that_goes_away_closes_its_take() {
        let dir = Temp::new("drop");
        {
            let recorder = recorder(Some(dir.0.clone()));
            recorder.start(request()).unwrap();
            wait_for_audio(&dir, Duration::ZERO);
        }
        assert!(dir.take().is_none(), "shutdown leaves no stray file");
    }

    #[test]
    fn a_refused_microphone_becomes_the_error_the_editor_explains() {
        let denied = command_error(&InputError::PermissionDenied("the switch is off".into()));
        assert_eq!(denied.code(), "permission_denied");
        let CmdError::PermissionDenied { what, .. } = denied else {
            panic!("expected PermissionDenied");
        };
        assert_eq!(what, "microphone");
        assert_eq!(
            command_error(&InputError::NoDevice).code(),
            "invalid",
            "no microphone is a bad `device` argument, not a refusal"
        );
        assert_eq!(
            command_error(&InputError::Io("full disk".into())).code(),
            "internal"
        );
    }

    #[test]
    fn the_null_output_means_the_silent_input_unless_an_input_is_named() {
        use super::input_for;
        // `CUTWEAVE_AUDIO=null` alone: a flow or CI run never opens a microphone.
        assert_eq!(input_for(None, Some("null")), InputDevice::Null);
        assert_eq!(input_for(Some(""), Some(" NULL ")), InputDevice::Null);
        // An input that was asked for wins, either way.
        assert_eq!(input_for(Some("null"), None), InputDevice::Null);
        assert_eq!(
            input_for(Some("USB mic"), Some("null")),
            InputDevice::Named("USB mic".into())
        );
        // Anything else is the machine's own default.
        assert_eq!(input_for(None, None), InputDevice::Default);
        assert_eq!(input_for(None, Some("default")), InputDevice::Default);
        assert_eq!(input_for(None, Some("Speakers")), InputDevice::Default);
    }
}
