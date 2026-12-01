// SPDX-License-Identifier: GPL-3.0-or-later
//! Voiceover recording (WP-2E.04): `audio.list_devices`, `audio.record_start` and
//! `audio.record_stop`, and the `audio.recording` event the level meter and the countdown read.
//!
//! ```text
//!  audio.record_start ──▶ Recorder::start ──▶ a WAV in generated/recordings/
//!        (device, track, at, count_in)        │  audio.recording{state, level} 30×/s
//!  audio.record_stop  ──▶ Recorder::stop ─────┘
//!        └─ probe the file ─▶ media.register ─▶ timeline.insert ─┐ one transaction,
//!                                                               └─ one undo step
//! ```
//!
//! The commands hold no device and write no file: the engine's [`Recorder`] owns the input
//! stream, picks the media id the file is named after and keeps what the take is for
//! ([`RecordPlacement`]) until it stops, exactly as [`FrameGrabber`](crate::media::FrameGrabber)
//! does for `media.import_frame`. `audio.record_stop` then reads the finished file back through
//! the prober — so the asset is what importing that file would give — and registers it and
//! places the clip in one transaction.
//!
//! **Nothing records unless a person starts it.** `audio.record_start` is the only way in, it
//! refuses a second take while one runs, and the engine stops the stream and removes the file on
//! cancel, on a device that goes away, when the project closes and at shutdown.
//!
//! **Latency compensation and the count-in.** A device hands a sample over some milliseconds after
//! the air moved, and the transport takes a moment to start, so what was sung at timeline
//! position `P` sits further into the file than the arithmetic would say. The engine therefore
//! does not add those up: the capture callback reads the master clock once, at the first frame it
//! is running for, which ties a file offset to a timeline position with the device's own capture
//! latency out of it. The clip then starts where the person asked and the file is skipped up to
//! there (`source_in`), so what is heard at a position is what happened there. `audio.record_stop`
//! reports the skip it used and whether the clock anchored it (`anchored`); without playback there
//! is no anchor and the count-in plus the devices' reported latency stand in. `latency_ms` trims
//! the result — the measured round trip Settings > Audio (WP-2E.08) will keep.
//!
//! **What the person chooses elsewhere.** `device`, `count_in` and `latency_ms` are arguments
//! with documented defaults; nothing here reads a setting. Settings > Audio (WP-2E.08) holds the
//! person's choices and sends the machine's (the input device, the latency trim, the output) to
//! the engine with `audio.set_devices` after each handshake: a take that names no device or no
//! `latency_ms` then uses those. The count-in is the editor's to pass. Monitoring is not among
//! them: recording does not touch the transport, so the timeline is heard while a take runs
//! exactly as `view.play` and the mixer leave it.

use std::sync::Arc;

use cutweave_commands::{
    Annotations, CmdError, Command, CommandSpec, Described, DocSnapshot, EngineCommand, EntryKind,
    McpExposure, Registrable, Registry, RegistryError, Scope, Tx, command, wire,
};
use cutweave_jobs::JobId;
use cutweave_model::{
    Duration, EntityKind, FLICKS_PER_SECOND, FrameRate, ItemId, MediaId, MediaKind, Project,
    Rounding, Sequence, SequenceId, Time, TimeInput, Timecode, Track, TrackId, TrackKind,
};

use crate::media::{
    ImportCtx, MediaRegister, MediaRegistered, MediaRename, Probed, announce, policy,
};
use crate::timeline::{PlacementMode, TimelineInsert, TimelineInsertOutput};
use crate::track::{TrackAdd, TrackAddOutput};
use crate::util::check_name;

/// The longest count-in a take may have: far past the 3-2-1 the editor counts down, and short
/// enough that a mistyped value is not a minute of waiting.
pub const MAX_COUNT_IN_SECS: i64 = 10;
/// The largest latency compensation a take may be given, in milliseconds (a round trip through a
/// loose Bluetooth headset is a few hundred).
pub const MAX_LATENCY_MS: f64 = 1_000.0;

/// The events of the `audio` namespace, as `(name, summary)`: input for the engine's event
/// catalog (WP-1N.01).
pub const EVENTS: &[(&str, &str)] = &[
    (
        "audio.recording",
        "How the voiceover being recorded is going: its state, its input level and how much is in \
         the file (WP-2E.04)",
    ),
    (
        "audio.output_moved",
        "The sound moved to another output device without being asked, because the one in use \
         was unplugged or the default changed: the editor says \"Audio moved to <device>\" \
         (WP-2E.08); payload: {from, to}",
    ),
];

/// Where a recording stands. The states carry their own descriptions, unlike the placement
/// modes: these commands are catalog ones, so their schema is not on the core tools' token
/// budget, and an agent that reads an `audio.recording` event needs to know what each means.
#[wire]
#[derive(Copy, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RecordingState {
    /// Counting in: the device is open and metering, and what it captures is skipped at the
    /// front of the take.
    CountIn,
    /// Capturing into the file.
    Recording,
    /// The device went away; the file holds what was captured.
    Interrupted,
    /// Nothing is being recorded.
    Stopped,
}

/// `audio.recording`: how the take is going, sent about 30 times a second while it runs and once
/// on every change of state.
#[wire]
pub struct AudioRecording {
    /// Where it stands.
    pub state: RecordingState,
    /// Input peak of each channel over the window, in dBFS; null for silence.
    pub level: [Option<f64>; 2],
    /// Where the take will be placed (sequence time).
    pub at: Time,
    /// How much audio is in the file.
    pub duration: Duration,
    /// What is left of the count-in (null once it is over).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count_in_left: Option<Duration>,
    /// The device being recorded from.
    pub device: String,
}

/// `audio.output_moved`: the sound is playing on another device than it was, and nobody asked.
#[wire]
pub struct AudioOutputMoved {
    /// The device that was playing (its name).
    pub from: String,
    /// The device playing now (its name).
    pub to: String,
}

/// The events of the `audio` namespace (see [`EVENTS`]).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "event")]
#[non_exhaustive]
pub enum AudioEvent {
    /// `audio.recording`.
    #[serde(rename = "audio.recording")]
    Recording(AudioRecording),
    /// `audio.output_moved`.
    #[serde(rename = "audio.output_moved")]
    OutputMoved(AudioOutputMoved),
}

// ----- the engine's seam -----------------------------------------------------------------------

/// An input device, as `audio.list_devices` reports it.
#[wire]
pub struct AudioInputDevice {
    /// Backend-specific id (`device` of `audio.record_start` accepts it, as it accepts a part of
    /// the name).
    pub id: String,
    /// What to show.
    pub name: String,
    /// Whether it is the system default input.
    pub default: bool,
    /// Its rate in Hz, if it reports one (a take is recorded at the device's own rate).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<u32>,
    /// Its channel count, if it reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u16>,
}

/// An output device, as `audio.list_devices` reports it.
#[wire]
pub struct AudioOutputDevice {
    /// Backend-specific id (`output` of `audio.set_devices` accepts it, as it accepts a part of
    /// the name).
    pub id: String,
    /// What to show.
    pub name: String,
    /// Whether it is the system default output.
    pub default: bool,
    /// Its rate in Hz, if it reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<u32>,
    /// Its channel count, if it reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u16>,
}

/// What a take is for: where its clip goes when it stops. Chosen by `audio.record_start` and
/// handed back by the recorder at `audio.record_stop`, so moving the playhead or the mouse in
/// between cannot move the take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordPlacement {
    /// The sequence.
    pub sequence: SequenceId,
    /// The audio track to place on; `None`: the first unlocked audio track, or a new one.
    pub track: Option<TrackId>,
    /// What happens to what is already on the range.
    pub mode: PlacementMode,
    /// The bin name for the take.
    pub name: String,
}

/// What `audio.record_start` asks the engine for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordRequest {
    /// The device: an id, or a part of a name (`None`: the system default input).
    pub device: Option<String>,
    /// Channels to record (1 or 2; `None`: what the device gives, up to stereo).
    pub channels: Option<u16>,
    /// Where the take starts on the timeline (`None`: the playhead).
    pub at: Option<Time>,
    /// How long to meter before writing anything.
    pub count_in: Duration,
    /// Extra compensation on top of the clock anchor and what the devices report (`None`:
    /// none).
    pub latency: Option<Duration>,
    /// Where the clip goes when the take stops.
    pub placement: RecordPlacement,
}

/// What the engine opened for a take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordingStarted {
    /// The device it records from.
    pub device: String,
    /// The rate it records at (the device's own).
    pub rate: u32,
    /// The channels it records.
    pub channels: u16,
    /// Where the take starts on the timeline: where its clip will go.
    pub at: Time,
    /// The count-in it is waiting out.
    pub count_in: Duration,
    /// What the take will skip for latency if nothing plays during it (the clock anchor
    /// measures it instead when the transport runs).
    pub latency: Duration,
}

/// What the engine left on disk when the take stopped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordingStopped {
    /// The asset id the file is named after (the registration names it, so replaying the
    /// journal gives the same document).
    pub media_id: MediaId,
    /// Absolute path of the WAV, `None` when the take was cancelled or captured nothing (the
    /// engine removed the file).
    pub path: Option<String>,
    /// Where the clip goes: the position the take was started for.
    pub at: Time,
    /// How far into the file the clip starts: the count-in plus the latency compensation.
    pub source_in: Duration,
    /// How long the clip is (the file after `source_in`).
    pub duration: Duration,
    /// What it was for.
    pub placement: RecordPlacement,
    /// Frames the device handed in but the writer could not keep up with (0 in a healthy take).
    pub dropped: u64,
    /// Why the take ended early, if it did.
    pub interrupted: Option<String>,
    /// Whether the master clock anchored the take (the transport played during it) or the
    /// arithmetic placed it (it did not).
    pub anchored: bool,
}

/// Records the audio of a take: the engine, which owns the input device and the project folder.
pub trait Recorder: Send + Sync {
    /// The inputs this computer can record from, the default one first if it says which.
    ///
    /// # Errors
    /// What the audio backend says when it cannot enumerate its devices.
    fn devices(&self) -> Result<Vec<AudioInputDevice>, CmdError>;

    /// Opens the device and starts writing a new file in the project's `generated/recordings/`.
    ///
    /// # Errors
    /// `Conflict` when a take is already running, `permission_denied` when the operating system
    /// refuses the microphone, `NotFound` for an unknown device, `Invalid` when the project has
    /// no folder yet, `Unsupported` on an engine without audio.
    fn start(&self, request: RecordRequest) -> Result<RecordingStarted, CmdError>;

    /// Stops the take: closes the device and finishes the file, or (`cancel`) removes it.
    ///
    /// # Errors
    /// `Conflict` when nothing is being recorded, `Internal` when the file could not be closed.
    fn stop(&self, cancel: bool) -> Result<RecordingStopped, CmdError>;

    /// Removes the file of a take no asset points at (the registration failed, or the same
    /// audio was already in the project).
    fn discard(&self, path: &str);

    /// The outputs this computer can play on, the default one first if it says which. An engine
    /// that plays on no device (the null clock) lists its one virtual output; one without
    /// audio lists none.
    ///
    /// # Errors
    /// What the audio backend says when it cannot enumerate its devices.
    fn output_devices(&self) -> Result<Vec<AudioOutputDevice>, CmdError> {
        Ok(Vec::new())
    }

    /// The name of the output the sound plays on now; `None` while the stream is being rebuilt
    /// or when nothing plays.
    fn output_in_use(&self) -> Option<String> {
        None
    }

    /// Applies the choices of `audio.set_devices` (WP-2E.08) and reports what is in force.
    ///
    /// # Errors
    /// `Unsupported` on an engine without audio.
    fn set_devices(&self, choice: DeviceChoice) -> Result<DevicesInUse, CmdError> {
        let _ = choice;
        Err(CmdError::unsupported(
            "choosing devices needs the audio subsystem, which this engine does not run",
        ))
    }
}

/// What `audio.set_devices` asks the engine for; a field left out keeps its value.
#[derive(Clone, Debug, PartialEq)]
pub struct DeviceChoice {
    /// The output: an id or part of a name; `""` is the system default.
    pub output: Option<String>,
    /// The input a take records from when it names none; `""` is the system default.
    pub input: Option<String>,
    /// Frames per callback of the output stream; `0` is Auto.
    pub buffer: Option<u32>,
    /// Extra recording compensation in ms (what a take trims when it names no `latency_ms`).
    pub latency_ms: Option<f64>,
}

/// What is in force after `audio.set_devices`.
#[wire]
pub struct DevicesInUse {
    /// The output the sound plays on (its name); null while the stream is being rebuilt, or on
    /// an engine that plays on no device.
    pub output: Option<String>,
    /// The input a take records from by default; `""` is the system default.
    pub input: String,
    /// Frames per callback requested of the output; `0` is Auto.
    pub buffer: u32,
    /// The recording compensation a take uses when it names none, in ms.
    pub latency_ms: f64,
}

/// Reaches the recorder of a call that does not touch the document: `audio.list_devices` (which
/// works without a project, for the settings page) and `audio.record_start`.
pub struct RecordCtx {
    /// The engine's recorder; `None` in an engine without audio (`Unsupported`).
    pub recorder: Option<Arc<dyn Recorder>>,
    /// The document of the moment; `None` when no project is open (listing the inputs still
    /// works then).
    pub snapshot: Option<Arc<DocSnapshot>>,
}

impl RecordCtx {
    /// The recorder, or the error an engine without audio answers with.
    fn recorder(&self) -> Result<&Arc<dyn Recorder>, CmdError> {
        self.recorder.as_ref().ok_or_else(|| {
            CmdError::unsupported(
                "recording needs the audio subsystem, which this engine does not run",
            )
        })
    }
}

// ----- audio.list_devices ----------------------------------------------------------------------

/// Result of `audio.list_devices`.
#[wire]
pub struct AudioListDevicesOutput {
    /// The inputs, the system default first when the backend says which.
    pub devices: Vec<AudioInputDevice>,
    /// The outputs, the system default first when the backend says which (WP-2E.08). An engine
    /// that plays on the null clock lists its one virtual output.
    #[serde(default)]
    pub outputs: Vec<AudioOutputDevice>,
    /// The name of the output playing now; null while it is being rebuilt or when none plays.
    #[serde(default)]
    pub output_in_use: Option<String>,
}

/// Lists the microphones and other inputs this computer can record from, with the ids
/// `audio.record_start` accepts, and the outputs it can play on, with the ids `audio.set_devices`
/// accepts. Read-only, and it needs no open project. An engine without audio answers
/// `unsupported`; a build without a device backend answers empty lists.
#[wire]
pub struct AudioListDevices {}

impl Described for AudioListDevices {
    const SPEC: CommandSpec = CommandSpec {
        name: "audio.list_devices",
        summary: "List the inputs a voiceover can be recorded from and the outputs the sound can play on",
        kind: EntryKind::Engine,
        undoable: false,
        view: false,
        scope: Scope::Any,
        mcp: McpExposure::Catalog,
        annotations: Annotations {
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
        },
        secret_fields: &[],
        rust_type: "AudioListDevices",
    };
}

impl Registrable for AudioListDevices {
    fn register_into(registry: &mut Registry) -> Result<(), RegistryError> {
        registry.add_engine_command::<AudioListDevices>().map(drop)
    }
}

impl EngineCommand for AudioListDevices {
    type Context = RecordCtx;
    type Output = AudioListDevicesOutput;

    fn run(&self, ctx: &mut RecordCtx) -> Result<AudioListDevicesOutput, CmdError> {
        let recorder = ctx.recorder()?;
        Ok(AudioListDevicesOutput {
            devices: recorder.devices()?,
            outputs: recorder.output_devices()?,
            output_in_use: recorder.output_in_use(),
        })
    }
}

// ----- audio.set_devices -----------------------------------------------------------------------

/// The output buffer sizes `audio.set_devices` accepts, in frames per callback; `0` is Auto
/// (what the engine uses when nobody chose: 256).
pub const OUTPUT_BUFFERS: [u32; 3] = [256, 512, 1024];

/// Chooses the devices this computer plays and records on. Machine preferences, so the desktop
/// app sends them after each handshake and on change; an agent only reads what is in force
/// (`audio.list_devices`).
///
/// `output` is an id or a part of a name from `audio.list_devices` (`""`: the system default,
/// which follows the operating system); switching it while the project plays reopens the stream
/// without stopping the transport, with one gap of at most 200 ms, and the audio clock never goes
/// back. A chosen device that is not there falls back to the system default. `input` is the
/// device a take records from when `audio.record_start` names none (`""`: the system default).
/// `buffer` is the output's frames per callback: `0` (Auto), `256`, `512` or `1024`.
/// `latency_ms` (`0..=1000`) is the compensation a take adds when `audio.record_start` names no
/// `latency_ms`. A field left out keeps its value. Not undoable, not journaled and never marks
/// the project dirty; UI credential only. When the sound moves to another device by itself (the
/// device was unplugged) the engine sends `audio.output_moved`.
#[command(
    name = "audio.set_devices",
    summary = "Choose the output and input devices, the output buffer and the recording latency",
    engine,
    scope = "ui",
    undoable = false,
    journaled = false,
    mcp = "catalog",
    annotations(destructive = false, idempotent = true)
)]
pub struct AudioSetDevices {
    /// Output device: an id or a part of a name; `""` the system default. Left out: unchanged.
    pub output: Option<String>,
    /// Input device a take records from by default; `""` the system default. Left out:
    /// unchanged.
    pub input: Option<String>,
    /// Output buffer in frames per callback: `0` (Auto), `256`, `512` or `1024`. Left out:
    /// unchanged.
    pub buffer: Option<u32>,
    /// Recording compensation in ms, `0..=1000`. Left out: unchanged.
    pub latency_ms: Option<f64>,
}

impl EngineCommand for AudioSetDevices {
    type Context = RecordCtx;
    type Output = DevicesInUse;

    fn run(&self, ctx: &mut RecordCtx) -> Result<DevicesInUse, CmdError> {
        if let Some(buffer) = self.buffer
            && buffer != 0
            && !OUTPUT_BUFFERS.contains(&buffer)
        {
            return Err(CmdError::invalid(
                "/buffer",
                "must be 0 (Auto), 256, 512 or 1024 frames",
            ));
        }
        if let Some(ms) = self.latency_ms
            && (!ms.is_finite() || !(0.0..=MAX_LATENCY_MS).contains(&ms))
        {
            return Err(CmdError::invalid(
                "/latency_ms",
                format!("must be between 0 and {MAX_LATENCY_MS} ms"),
            ));
        }
        ctx.recorder()?.set_devices(DeviceChoice {
            output: self.output.clone(),
            input: self.input.clone(),
            buffer: self.buffer,
            latency_ms: self.latency_ms,
        })
    }
}

// ----- audio.record_start ----------------------------------------------------------------------

/// Result of `audio.record_start`.
#[wire]
pub struct AudioRecordStartOutput {
    /// Where it stands: `count_in` with a count-in, else `recording`.
    pub state: RecordingState,
    /// The device being recorded from.
    pub device: String,
    /// The rate the file is written at (the device's own).
    pub rate: u32,
    /// Channels in the file.
    pub channels: u16,
    /// The sequence the take is for.
    pub sequence: SequenceId,
    /// Where the take starts on the timeline: where its clip will go.
    pub at: Time,
    /// The count-in being waited out.
    pub count_in: Duration,
    /// What the take will skip for latency if nothing plays during it; with the transport
    /// running the clock anchor measures it instead, and `audio.record_stop` reports what was
    /// really skipped.
    pub latency: Duration,
}

/// Starts recording a voiceover from an input device. The take is written into the project's
/// `generated/recordings/` folder as it is captured and `audio.record_stop` puts it on the
/// timeline; `audio.recording` events carry the input level and the countdown meanwhile.
///
/// `device` is an id or a part of a name from `audio.list_devices` (default: the system default
/// input), `at` where the take starts (default: the playhead), `count_in` how long to meter
/// before writing (default: none; the editor's countdown passes `"3s"`), `latency_ms` the round
/// trip to make up for (default: what the devices report) and `mode` what happens to what is
/// already on the range (default: `new_track`, which never cuts anything). Recording does not
/// start playback: `view.play` does, and the timeline is heard while a take runs as it is
/// normally heard.
///
/// Fails with `conflict` while a take is already running, `permission_denied` when the operating
/// system refuses the microphone (the person must allow it in the system settings), `invalid`
/// while the project has never been saved (it has no folder to record into) and `unsupported` on
/// an engine without audio. Not undoable and never journaled: a recording is a device action, and
/// only the registration `audio.record_stop` commits is replayed.
#[command(
    name = "audio.record_start",
    summary = "Start recording a voiceover from an input device",
    engine,
    undoable = false,
    journaled = false,
    mcp = "catalog",
    annotations(destructive = false, idempotent = false)
)]
pub struct AudioRecordStart {
    /// Input device: an id or a part of a name (default: the system default input).
    pub device: Option<String>,
    /// Sequence; optional when the project has one.
    pub sequence: Option<SequenceId>,
    /// The audio track to record onto (default: the first unlocked audio track, or a new one).
    pub track: Option<TrackId>,
    /// Where the take starts: flicks, `"2.5s"`, `"f:60"` or a timecode (default: the playhead).
    pub at: Option<TimeInput>,
    /// Meter for this long before writing anything, at most 10 s (default: none).
    pub count_in: Option<TimeInput>,
    /// Channels to record, 1 or 2 (default: what the device gives, up to stereo).
    pub channels: Option<u16>,
    /// Extra compensation in ms, `0..=1000`, on top of the clock anchor and what the devices
    /// report: a positive value moves the take earlier (default: none). The measured round trip
    /// of Settings > Audio goes here.
    pub latency_ms: Option<f64>,
    /// What happens to what is already on the range (default `new_track`).
    pub mode: Option<PlacementMode>,
    /// The bin name for the take (default: `Voiceover`, with the timecode of `at` when `at` is
    /// given).
    pub name: Option<String>,
}

/// `ms` milliseconds as a duration, rounded to the nearest flick. `ms` is already known to be
/// finite and at most [`MAX_LATENCY_MS`], so this cannot overflow.
#[allow(clippy::cast_possible_truncation, clippy::cast_precision_loss)]
fn flicks_of_ms(ms: f64) -> Duration {
    let flicks = (ms * FLICKS_PER_SECOND as f64 / 1000.0).round() as i64;
    Duration::from_flicks(flicks.max(0)).unwrap_or(Duration::ZERO)
}

/// The sequence `id` names, or the project's only one.
fn sequence_of(doc: &Project, id: Option<SequenceId>) -> Result<&Sequence, CmdError> {
    if let Some(id) = id {
        return doc
            .sequences
            .get(&id)
            .ok_or_else(|| CmdError::not_found(EntityKind::Sequence, id));
    }
    let mut all = doc.sequences.values();
    match (all.next(), all.next()) {
        (Some(sequence), None) => Ok(sequence),
        (None, _) => Err(CmdError::invalid(
            "/sequence",
            "the project has no sequence to record into",
        )),
        (Some(_), Some(_)) => Err(CmdError::invalid(
            "/sequence",
            format!(
                "the project has {} sequences; name the one to record into",
                doc.sequences.len()
            ),
        )),
    }
}

/// Checks that `id` is an unlocked audio track of `sequence`.
fn audio_track_of<'a>(
    doc: &Project,
    sequence: &'a Sequence,
    id: TrackId,
) -> Result<&'a Track, CmdError> {
    let Some(track) = sequence.track(&id) else {
        if doc.sequences.values().any(|s| s.track(&id).is_some()) {
            return Err(CmdError::invalid(
                "/track",
                format!("track `{id}` is not in sequence `{}`", sequence.id),
            ));
        }
        return Err(CmdError::not_found(EntityKind::Track, id));
    };
    if track.kind != TrackKind::Audio {
        return Err(CmdError::invalid(
            "/track",
            format!(
                "track `{id}` is a {} track; a voiceover needs an audio track",
                track.kind
            ),
        ));
    }
    if track.locked {
        return Err(CmdError::locked(EntityKind::Track, id));
    }
    Ok(track)
}

/// The bin name of a take whose start is not known yet (it begins at the playhead).
pub const DEFAULT_TAKE_NAME: &str = "Voiceover";

/// The bin name a take gets when the caller gives none but says where it starts: `Voiceover` and
/// the timecode, as an imported frame is named after its source and its timecode.
#[must_use]
pub fn recording_name(at: Time, rate: FrameRate) -> String {
    let frame = rate.time_to_frame(at, Rounding::Floor).max(0);
    let drop_frame = rate.drop_frames_per_minute().is_some();
    match Timecode::from_frame(frame, rate, drop_frame) {
        Ok(timecode) => format!("Voiceover {timecode}"),
        Err(_) => format!("Voiceover f:{frame}"),
    }
}

impl AudioRecordStart {
    /// Resolves the request against `doc`: the sequence, the track, the start, the count-in and
    /// the latency.
    fn request(&self, doc: &Project) -> Result<RecordRequest, CmdError> {
        let sequence = sequence_of(doc, self.sequence)?;
        let rate = sequence.format.frame_rate;
        if let Some(id) = self.track {
            audio_track_of(doc, sequence, id)?;
        }
        let at = match self.at {
            Some(input) => {
                let t = crate::util::resolve_frame_time("/at", input, rate)?;
                if t < Time::ZERO {
                    return Err(CmdError::invalid("/at", "the time must not be negative"));
                }
                Some(t)
            }
            None => None,
        };
        let count_in = match self.count_in {
            Some(input) => {
                // Zero is allowed here (no count-in), so this is not `resolve_duration`.
                let t = crate::util::resolve_time("/count_in", input, rate)?;
                let d = Duration::try_from(t)
                    .map_err(|e| CmdError::invalid("/count_in", e.to_string()))?;
                let max = Duration::from_secs(MAX_COUNT_IN_SECS)
                    .map_err(|e| CmdError::internal(e.to_string()))?;
                if d > max {
                    return Err(CmdError::invalid(
                        "/count_in",
                        format!("at most {MAX_COUNT_IN_SECS} seconds"),
                    ));
                }
                d
            }
            None => Duration::ZERO,
        };
        let latency = match self.latency_ms {
            Some(ms) => {
                if !ms.is_finite() || ms < 0.0 || ms > MAX_LATENCY_MS {
                    return Err(CmdError::invalid(
                        "/latency_ms",
                        format!("must be between 0 and {MAX_LATENCY_MS} ms"),
                    ));
                }
                Some(flicks_of_ms(ms))
            }
            None => None,
        };
        if let Some(channels) = self.channels
            && !(1..=2).contains(&channels)
        {
            return Err(CmdError::invalid("/channels", "record 1 or 2 channels"));
        }
        let name = match (&self.name, at) {
            (Some(name), _) => check_name("/name", name)?,
            (None, Some(at)) => recording_name(at, rate),
            // Without `at` the take starts at the playhead, which only the engine knows: a
            // timecode made up here would name the take after the wrong frame.
            (None, None) => DEFAULT_TAKE_NAME.to_owned(),
        };
        Ok(RecordRequest {
            device: self.device.clone(),
            channels: self.channels,
            at,
            count_in,
            latency,
            placement: RecordPlacement {
                sequence: sequence.id,
                track: self.track,
                mode: self.mode.unwrap_or(PlacementMode::NewTrack),
                name,
            },
        })
    }
}

impl EngineCommand for AudioRecordStart {
    type Context = RecordCtx;
    type Output = AudioRecordStartOutput;

    fn run(&self, ctx: &mut RecordCtx) -> Result<AudioRecordStartOutput, CmdError> {
        let recorder = ctx.recorder()?;
        let Some(doc) = ctx.snapshot.as_ref().map(|s| &s.doc) else {
            return Err(CmdError::invalid(
                "",
                "no project is open to record into; open or create one first",
            ));
        };
        let request = self.request(doc)?;
        let sequence = request.placement.sequence;
        let started = recorder.start(request)?;
        Ok(AudioRecordStartOutput {
            state: if started.count_in > Duration::ZERO {
                RecordingState::CountIn
            } else {
                RecordingState::Recording
            },
            device: started.device,
            rate: started.rate,
            channels: started.channels,
            sequence,
            at: started.at,
            count_in: started.count_in,
            latency: started.latency,
        })
    }
}

// ----- audio.record_stop -----------------------------------------------------------------------

/// Result of `audio.record_stop`.
#[wire]
pub struct AudioRecordStopOutput {
    /// Whether anything was recorded: `false` when the take was cancelled or captured nothing
    /// (then the file is gone and the document is untouched).
    pub recorded: bool,
    /// The take's asset; the existing one when the same audio was already in the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaId>,
    /// The clip the take was placed as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemId>,
    /// The track it went on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<TrackId>,
    /// Tracks the placement created.
    pub created_tracks: Vec<TrackId>,
    /// Where the clip starts.
    pub at: Time,
    /// How long the take is.
    pub duration: Duration,
    /// Absolute path of the WAV the take became; `null` when the same audio was already in the
    /// project (its asset and file are used, and the take's file is removed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The name the take was given in the bin; `null` for an asset that was already there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Frames the writer could not keep up with (0 in a healthy take; anything else is a gap).
    pub dropped: u32,
    /// How much of the take the clip skips: the count-in, and the latency the clock and the
    /// device measured.
    pub source_in: Duration,
    /// Whether the master clock anchored the take: `true` when the timeline played during it,
    /// so the clip sits where the sound happened; `false` when it was placed from the count-in
    /// and the latency the devices report.
    pub anchored: bool,
    /// Why the take ended early, if it did (the device went away mid-take).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<String>,
    /// Background analysis jobs queued for the new asset (wait with `job.wait`).
    pub job_ids: Vec<JobId>,
}

/// Stops the voiceover being recorded, puts the take in the bin and places it on the audio
/// track `audio.record_start` chose, at the position the take was started for, in one undo
/// step. The count-in and the latency compensation are skipped at the front of the clip, so
/// what is heard at a position is what happened there. `cancel` throws the take away instead:
/// the file is removed and the document is untouched.
///
/// A take that captured nothing is treated as a cancel. When the same audio is already in the
/// project the existing asset is used and the new file is removed. Fails with `conflict` when
/// nothing is being recorded.
#[command(
    name = "audio.record_stop",
    summary = "Stop the voiceover being recorded and place the take on its audio track",
    engine,
    undoable = false,
    journaled = false,
    mcp = "catalog",
    annotations(destructive = false, idempotent = false)
)]
pub struct AudioRecordStop {
    /// Throw the take away: remove the file and leave the document alone (default `false`).
    pub cancel: Option<bool>,
}

/// What a recording puts into the document in one transaction ([`place_recording`]).
#[derive(Clone, Debug)]
pub struct RecordingBatch {
    /// The probed take.
    pub take: MediaRegister,
    /// Where its clip goes.
    pub placement: RecordPlacement,
    /// Where the clip starts on the timeline.
    pub at: Time,
    /// How far into the take the clip starts (the count-in and the latency compensation).
    pub source_in: Duration,
    /// How long it is.
    pub duration: Duration,
}

/// What [`place_recording`] did.
#[derive(Clone, Debug)]
pub struct RecordingPlaced {
    /// The registration: the new asset, or the existing one with the same audio.
    pub registered: MediaRegistered,
    /// The file the take was written to, when it became an asset of its own; `None` when the
    /// same audio was already in the project, which keeps its own file (and the take's file is
    /// removed afterwards).
    pub path: Option<String>,
    /// The name the take was given; `None` for an asset that was already there, which keeps the
    /// name it has.
    pub name: Option<String>,
    /// The clip, when one was placed.
    pub item: Option<ItemId>,
    /// The track it went on; `None` when the take went to the bin only.
    pub track: Option<TrackId>,
    /// Where it starts (the placement may have snapped or clamped it).
    pub at: Time,
    /// Tracks the placement created.
    pub created_tracks: Vec<TrackId>,
}

/// The document commands a recording is made of, as the transaction of a
/// [`MediaSink`](crate::media::MediaSink) runs them: [`Tx`] implements it, and the engine
/// implements it by submitting them into one batch transaction.
pub trait RecordSteps {
    /// The document the transaction started from. What its own steps have changed need not be
    /// in it: the engine and the property harness submit them over the actor's seam, which
    /// publishes them on commit, so only what was there before a step is readable here.
    fn doc(&self) -> Project;

    /// `media.register`.
    fn register(&mut self, register: &MediaRegister) -> Result<MediaRegistered, CmdError>;

    /// `media.rename`.
    fn rename(&mut self, rename: &MediaRename) -> Result<(), CmdError>;

    /// `track.add`.
    fn add_track(&mut self, add: &TrackAdd) -> Result<TrackAddOutput, CmdError>;

    /// `timeline.insert`.
    fn insert(&mut self, insert: &TimelineInsert) -> Result<TimelineInsertOutput, CmdError>;
}

impl RecordSteps for Tx<'_> {
    fn doc(&self) -> Project {
        Tx::doc(self).clone()
    }

    fn register(&mut self, register: &MediaRegister) -> Result<MediaRegistered, CmdError> {
        register.validate(&self.query_ctx())?;
        register.apply(self)
    }

    fn rename(&mut self, rename: &MediaRename) -> Result<(), CmdError> {
        rename.validate(&self.query_ctx())?;
        rename.apply(self).map(drop)
    }

    fn add_track(&mut self, add: &TrackAdd) -> Result<TrackAddOutput, CmdError> {
        add.validate(&self.query_ctx())?;
        add.apply(self)
    }

    fn insert(&mut self, insert: &TimelineInsert) -> Result<TimelineInsertOutput, CmdError> {
        insert.validate(&self.query_ctx())?;
        insert.apply(self)
    }
}

/// The audio track a take goes on: the one it was started for while that is still an unlocked
/// audio track of the sequence, else the first unlocked audio track. `None` when the sequence has
/// none and one must be added.
///
/// A track that was deleted or locked during the take does not cost the person their recording:
/// the take goes to another track instead.
fn target_track(sequence: &Sequence, chosen: Option<TrackId>) -> Option<TrackId> {
    let usable = |track: &Track| track.kind == TrackKind::Audio && !track.locked;
    if let Some(track) = chosen
        .and_then(|id| sequence.track(&id))
        .filter(|t| usable(t))
    {
        return Some(track.id);
    }
    sequence.tracks_in_order().find(|t| usable(t)).map(|t| t.id)
}

/// Registers a take, names it and places its clip, for
/// [`MediaSink::recording`](crate::media::MediaSink::recording) implementations that hold a
/// [`Tx`]. An asset that already existed (the same audio) keeps its name and its file, and its
/// clip is placed all the same.
///
/// IDs are drawn in this order: the asset (it is named in the registration), the new audio track
/// if one is needed, then the clip.
///
/// # Errors
/// Whatever `media.register`, `track.add` or `timeline.insert` refuse: a sequence or track that
/// is gone, a locked track, or a busy range the mode will not touch.
pub fn place_recording(
    steps: &mut dyn RecordSteps,
    batch: &RecordingBatch,
) -> Result<RecordingPlaced, CmdError> {
    let registered = steps.register(&batch.take)?;
    if registered.created {
        steps.rename(&MediaRename {
            media: registered.media_id,
            name: Some(batch.placement.name.clone()),
        })?;
    }
    let doc = steps.doc();
    let Some(sequence) = doc.sequences.get(&batch.placement.sequence) else {
        // The sequence was deleted while the take ran. The recording is worth more than its
        // place on a timeline that is gone: the asset stays in the bin, with no clip.
        return Ok(bin_only(registered, batch));
    };
    let mut created_tracks = Vec::new();
    let track = if let Some(id) = target_track(sequence, batch.placement.track) {
        id
    } else {
        let added = steps.add_track(&TrackAdd {
            sequence: batch.placement.sequence,
            kind: TrackKind::Audio,
            name: None,
            index: None,
        })?;
        created_tracks.push(added.track);
        added.track
    };
    let placed = steps.insert(&TimelineInsert {
        sequence: batch.placement.sequence,
        track,
        media: registered.media_id,
        at: TimeInput::from(batch.at),
        // Skipping the count-in and the latency here, rather than moving the clip earlier,
        // keeps the clip on the frame the person asked for.
        source_in: (!batch.source_in.is_zero())
            .then(|| TimeInput::from(Time::from(batch.source_in))),
        duration: None,
        overlap: None,
        link: Some(false),
        mode: Some(batch.placement.mode),
        audio_track: None,
        ripple_all_tracks: None,
    })?;
    created_tracks.extend(placed.created_tracks.iter().copied());
    // What the take is on disk and in the bin is what was just registered: the document cannot
    // be read back here, because a transaction's own changes are visible only to it (the engine
    // and the property harness run these steps over a seam, not over a `Tx`).
    let (path, name) = take_file(&registered, batch);
    Ok(RecordingPlaced {
        registered,
        path,
        name,
        item: placed.clips.first().copied(),
        // `new_track` may have moved the clip to a track of its own above the target.
        track: Some(placed.created_tracks.last().copied().unwrap_or(track)),
        at: placed.at,
        created_tracks,
    })
}

/// The file and the bin name of a take that was just registered; both `None` when the same
/// audio was already in the project, which keeps its own.
fn take_file(
    registered: &MediaRegistered,
    batch: &RecordingBatch,
) -> (Option<String>, Option<String>) {
    if registered.created {
        (
            Some(batch.take.path.clone()),
            Some(batch.placement.name.clone()),
        )
    } else {
        (None, None)
    }
}

/// The take as a bin asset with no clip, for a sequence that is no longer there.
fn bin_only(registered: MediaRegistered, batch: &RecordingBatch) -> RecordingPlaced {
    let (path, name) = take_file(&registered, batch);
    RecordingPlaced {
        registered,
        path,
        name,
        item: None,
        track: None,
        at: Time::ZERO,
        created_tracks: Vec::new(),
    }
}

/// Reads the finished file back and registers it, which also places its clip; the caller
/// discards the file when this fails.
fn register_take(
    ctx: &mut ImportCtx,
    stopped: &RecordingStopped,
    path: &str,
) -> Result<(MediaRegister, RecordingPlaced), CmdError> {
    let probed = probe_one(ctx, path)?;
    let take = MediaRegister {
        media_id: Some(stopped.media_id),
        path: path.to_owned(),
        probe: probed.probe,
        content_hash: probed.content_hash,
        folder: None,
        image_sequence: None,
    };
    if take.kind()? != MediaKind::Audio {
        return Err(CmdError::internal(
            "the recording was not read back as audio",
        ));
    }
    let placed = ctx.sink.recording(RecordingBatch {
        take: take.clone(),
        placement: stopped.placement.clone(),
        at: stopped.at,
        source_in: stopped.source_in,
        duration: stopped.duration,
    })?;
    Ok((take, placed))
}

/// The dropped-frame count for the wire, saturated: the figure is a health signal, and any
/// value at all means the take has a gap.
fn dropped_count(frames: u64) -> u32 {
    u32::try_from(frames).unwrap_or(u32::MAX)
}

/// Probes the one file a recording wrote, as `media.import` probes the files it is given.
fn probe_one(ctx: &ImportCtx, path: &str) -> Result<Probed, CmdError> {
    let owned = path.to_owned();
    policy::probe_all(
        &ctx.prober,
        std::slice::from_ref(&owned),
        &ctx.policy,
        &mut || {},
    )
    .pop()
    .ok_or_else(|| CmdError::internal("the prober returned no result"))?
    .map_err(|e| CmdError::internal(format!("the recording cannot be read back: {e}")))
}

impl EngineCommand for AudioRecordStop {
    type Context = ImportCtx;
    type Output = AudioRecordStopOutput;

    fn run(&self, ctx: &mut ImportCtx) -> Result<AudioRecordStopOutput, CmdError> {
        let Some(recorder) = ctx.recorder.clone() else {
            return Err(CmdError::unsupported(
                "recording needs the audio subsystem, which this engine does not run",
            ));
        };
        let cancel = self.cancel.unwrap_or(false);
        let stopped = recorder.stop(cancel)?;
        let Some(path) = stopped.path.clone() else {
            // Cancelled, or nothing was captured: the engine removed the file.
            return Ok(AudioRecordStopOutput {
                recorded: false,
                media: None,
                item: None,
                track: None,
                created_tracks: Vec::new(),
                at: stopped.at,
                duration: stopped.duration,
                source_in: stopped.source_in,
                anchored: stopped.anchored,
                path: None,
                name: None,
                dropped: dropped_count(stopped.dropped),
                interrupted: stopped.interrupted,
                job_ids: Vec::new(),
            });
        };
        let (take, placed) = match register_take(ctx, &stopped, &path) {
            Ok(done) => done,
            Err(e) => {
                recorder.discard(&path);
                return Err(e);
            }
        };
        if !placed.registered.created {
            // The same audio is in the project already: the bin keeps one, and its file.
            recorder.discard(&path);
        }
        let mut job_ids = Vec::new();
        let imported = announce(ctx, take, placed.registered, &mut job_ids);
        Ok(AudioRecordStopOutput {
            recorded: true,
            media: Some(imported.media_id),
            item: placed.item,
            track: placed.track,
            created_tracks: placed.created_tracks,
            at: placed.at,
            duration: stopped.duration,
            source_in: stopped.source_in,
            anchored: stopped.anchored,
            path: placed.path,
            name: placed.name,
            dropped: dropped_count(stopped.dropped),
            interrupted: stopped.interrupted,
            job_ids,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::Mutex;

    use cutweave_model::{
        Extra, FrameRate, MediaAsset, ProbeInfo, SampleRate, SequenceFormat, StreamInfo,
        StreamKind, Track,
    };
    use serde_json::json;

    use super::*;

    const SEQ: u128 = 7;
    const AUDIO: u128 = 1;
    const VIDEO: u128 = 2;
    const LOCKED: u128 = 3;

    /// A project with one 30 fps sequence: a video track, an audio track and a locked one.
    fn doc() -> Project {
        let mut project = Project::new("Voiceover");
        let format = SequenceFormat::new(1280, 720, FrameRate::FPS_30, SampleRate::HZ_48_000);
        let mut seq = Sequence::new(SequenceId::from_u128(SEQ), "Main", format);
        seq.insert_track(
            0,
            Track::new(TrackId::from_u128(VIDEO), TrackKind::Video, "V1"),
        );
        seq.insert_track(
            1,
            Track::new(TrackId::from_u128(AUDIO), TrackKind::Audio, "A1"),
        );
        let mut locked = Track::new(TrackId::from_u128(LOCKED), TrackKind::Audio, "A2");
        locked.locked = true;
        seq.insert_track(2, locked);
        project.sequences.insert(seq.id, seq);
        project
    }

    /// A project whose sequence has no audio track at all.
    fn doc_without_audio() -> Project {
        let mut project = Project::new("Voiceover");
        let format = SequenceFormat::new(1280, 720, FrameRate::FPS_30, SampleRate::HZ_48_000);
        let mut seq = Sequence::new(SequenceId::from_u128(SEQ), "Main", format);
        seq.insert_track(
            0,
            Track::new(TrackId::from_u128(VIDEO), TrackKind::Video, "V1"),
        );
        project.sequences.insert(seq.id, seq);
        project
    }

    fn params(v: serde_json::Value) -> AudioRecordStart {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn the_defaults_are_the_playhead_no_count_in_and_a_track_of_its_own() {
        let doc = doc();
        let request = params(json!({})).request(&doc).unwrap();
        assert_eq!(request.at, None, "the engine fills in the playhead");
        assert_eq!(request.count_in, Duration::ZERO);
        assert_eq!(request.latency, None, "the devices decide");
        assert_eq!(request.placement.track, None);
        assert_eq!(request.placement.mode, PlacementMode::NewTrack);
        assert_eq!(
            request.placement.name, "Voiceover",
            "the playhead's timecode is the engine's to know"
        );
        assert_eq!(request.placement.sequence, SequenceId::from_u128(SEQ));
    }

    #[test]
    fn what_the_caller_may_choose_is_checked() {
        let doc = doc();
        let request = params(json!({
            "device": "Yeti",
            "track": TrackId::from_u128(AUDIO).to_string(),
            "at": "2s",
            "count_in": "3s",
            "latency_ms": 12.5,
            "channels": 2,
            "mode": "overwrite",
            "name": "Take 2",
        }))
        .request(&doc)
        .unwrap();
        assert_eq!(request.device.as_deref(), Some("Yeti"));
        assert_eq!(request.at, Some(Time::from_secs(2).unwrap()));
        assert_eq!(request.count_in, Duration::from_secs(3).unwrap());
        assert_eq!(request.latency, Some(flicks_of_ms(12.5)));
        assert_eq!(request.channels, Some(2));
        assert_eq!(request.placement.mode, PlacementMode::Overwrite);
        assert_eq!(request.placement.name, "Take 2");
        for bad in [
            json!({"sequence": SequenceId::from_u128(99).to_string()}),
            json!({"track": TrackId::from_u128(VIDEO).to_string()}),
            json!({"track": TrackId::from_u128(LOCKED).to_string()}),
            json!({"track": TrackId::from_u128(42).to_string()}),
            json!({"at": "-1s"}),
            json!({"count_in": "11s"}),
            json!({"latency_ms": -1.0}),
            json!({"latency_ms": 2000.0}),
            json!({"channels": 3}),
            json!({"channels": 0}),
            json!({"name": "   "}),
        ] {
            assert!(params(bad.clone()).request(&doc).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_take_is_named_after_the_time_it_starts_at() {
        let doc = doc();
        assert_eq!(
            params(json!({"at": "2s"}))
                .request(&doc)
                .unwrap()
                .placement
                .name,
            "Voiceover 00:00:02:00"
        );
        assert_eq!(
            recording_name(Time::from_secs(2).unwrap(), FrameRate::FPS_30),
            "Voiceover 00:00:02:00"
        );
        assert_eq!(
            recording_name(Time::ZERO, FrameRate::FPS_25),
            "Voiceover 00:00:00:00"
        );
    }

    /// A recorder that keeps what it was asked for and answers with what it was given.
    struct FakeRecorder {
        start: Mutex<Option<RecordRequest>>,
        stopped: Mutex<Option<RecordingStopped>>,
        discarded: Mutex<Vec<String>>,
    }

    impl FakeRecorder {
        fn new(stopped: Option<RecordingStopped>) -> Arc<FakeRecorder> {
            Arc::new(FakeRecorder {
                start: Mutex::new(None),
                stopped: Mutex::new(stopped),
                discarded: Mutex::new(Vec::new()),
            })
        }
    }

    impl Recorder for FakeRecorder {
        fn devices(&self) -> Result<Vec<AudioInputDevice>, CmdError> {
            Ok(vec![AudioInputDevice {
                id: "mic-1".to_owned(),
                name: "Built-in Microphone".to_owned(),
                default: true,
                rate: Some(48_000),
                channels: Some(1),
            }])
        }

        fn start(&self, request: RecordRequest) -> Result<RecordingStarted, CmdError> {
            let at = request.at.unwrap_or(Time::ZERO);
            let count_in = request.count_in;
            *self.start.lock().unwrap() = Some(request);
            Ok(RecordingStarted {
                device: "Built-in Microphone".to_owned(),
                rate: 48_000,
                channels: 1,
                at,
                count_in,
                latency: flicks_of_ms(20.0),
            })
        }

        fn stop(&self, _cancel: bool) -> Result<RecordingStopped, CmdError> {
            self.stopped.lock().unwrap().clone().ok_or_else(|| {
                CmdError::conflict(
                    cutweave_commands::ConflictReason::ItemInGesture,
                    "nothing is being recorded",
                )
            })
        }

        fn discard(&self, path: &str) {
            self.discarded.lock().unwrap().push(path.to_owned());
        }
    }

    fn ctx(recorder: Option<Arc<dyn Recorder>>, doc: Option<Project>) -> RecordCtx {
        RecordCtx {
            recorder,
            snapshot: doc.map(|doc| {
                Arc::new(DocSnapshot {
                    rev: cutweave_commands::Rev::ZERO,
                    committed_rev: cutweave_commands::Rev::ZERO,
                    doc,
                })
            }),
        }
    }

    #[test]
    fn without_audio_or_without_a_project_recording_says_why() {
        let mut no_audio = ctx(None, Some(doc()));
        assert_eq!(
            params(json!({})).run(&mut no_audio).unwrap_err().code(),
            "unsupported"
        );
        assert_eq!(
            AudioListDevices {}.run(&mut no_audio).unwrap_err().code(),
            "unsupported"
        );
        let recorder = FakeRecorder::new(None);
        let mut no_doc = ctx(Some(recorder as Arc<dyn Recorder>), None);
        assert_eq!(
            params(json!({})).run(&mut no_doc).unwrap_err().code(),
            "invalid"
        );
        // The inputs are listed all the same: the settings page asks before a project is open.
        assert_eq!(
            AudioListDevices {}.run(&mut no_doc).unwrap().devices.len(),
            1
        );
    }

    #[test]
    fn a_started_take_reports_the_device_the_count_in_and_the_latency() {
        let recorder = FakeRecorder::new(None);
        let mut ctx = ctx(
            Some(Arc::clone(&recorder) as Arc<dyn Recorder>),
            Some(doc()),
        );
        let out = params(json!({"count_in": "3s", "at": "1s"}))
            .run(&mut ctx)
            .unwrap();
        assert_eq!(out.state, RecordingState::CountIn);
        assert_eq!(out.device, "Built-in Microphone");
        assert_eq!((out.rate, out.channels), (48_000, 1));
        assert_eq!(out.at, Time::from_secs(1).unwrap());
        assert_eq!(out.count_in, Duration::from_secs(3).unwrap());
        assert_eq!(out.latency, flicks_of_ms(20.0));
        assert_eq!(
            recorder
                .start
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .placement
                .mode,
            PlacementMode::NewTrack
        );
        let out = params(json!({})).run(&mut ctx).unwrap();
        assert_eq!(out.state, RecordingState::Recording, "no count-in");
    }

    /// The steps of the transaction, recorded in order, over a document that really changes.
    struct FakeSteps {
        doc: Project,
        log: Vec<String>,
        next_id: u128,
        created: bool,
    }

    impl FakeSteps {
        fn new(doc: Project, created: bool) -> FakeSteps {
            FakeSteps {
                doc,
                log: Vec::new(),
                next_id: 100,
                created,
            }
        }

        fn id(&mut self) -> u128 {
            self.next_id += 1;
            self.next_id
        }
    }

    impl RecordSteps for FakeSteps {
        fn doc(&self) -> Project {
            self.doc.clone()
        }

        fn register(&mut self, register: &MediaRegister) -> Result<MediaRegistered, CmdError> {
            self.log.push(format!("register {}", register.path));
            let media_id = register.media_id.unwrap_or(MediaId::from_u128(1));
            self.doc.media.insert(
                media_id,
                MediaAsset::file(media_id, MediaKind::Audio, register.path.clone(), probe()),
            );
            Ok(MediaRegistered {
                media_id,
                kind: MediaKind::Audio,
                created: self.created,
            })
        }

        fn rename(&mut self, rename: &MediaRename) -> Result<(), CmdError> {
            self.log
                .push(format!("rename {}", rename.name.as_deref().unwrap_or("")));
            if let Some(asset) = self.doc.media.get_mut(&rename.media) {
                asset.name = rename.name.clone();
            }
            Ok(())
        }

        fn add_track(&mut self, add: &TrackAdd) -> Result<TrackAddOutput, CmdError> {
            self.log.push(format!("add_track {}", add.kind));
            let id = TrackId::from_u128(self.id());
            let sequence = self
                .doc
                .sequences
                .get_mut(&add.sequence)
                .ok_or_else(|| CmdError::not_found(EntityKind::Sequence, add.sequence))?;
            let index = sequence.track_order.len();
            sequence.insert_track(index, Track::new(id, add.kind, "A9"));
            Ok(TrackAddOutput {
                track: id,
                index: u32::try_from(index).unwrap_or(0),
                track_count: u32::try_from(sequence.tracks.len()).unwrap_or(0),
                warnings: Vec::new(),
            })
        }

        fn insert(&mut self, insert: &TimelineInsert) -> Result<TimelineInsertOutput, CmdError> {
            let at = insert.at.resolve(None).unwrap_or(Time::ZERO);
            self.log.push(format!(
                "insert on {} at {} mode {:?}",
                insert.track,
                at.flicks(),
                insert.mode
            ));
            Ok(TimelineInsertOutput {
                at,
                duration: Duration::from_secs(1).unwrap(),
                clips: vec![ItemId::from_u128(self.id())],
                linked_group: None,
                created_tracks: Vec::new(),
                report: crate::report::EditReport::default(),
            })
        }
    }

    /// The probe of a one-second mono WAV, as the prober reads a finished take back.
    fn probe() -> ProbeInfo {
        ProbeInfo {
            streams: vec![StreamInfo {
                index: 0,
                kind: StreamKind::Audio,
                codec: Some("pcm_f32le".to_owned()),
                profile: None,
                width: None,
                height: None,
                pixel_format: None,
                sample_rate: Some(SampleRate::HZ_48_000),
                channels: Some(1),
                language: None,
                extra: Extra::new(),
            }],
            duration: Duration::from_secs(1).ok(),
            ..ProbeInfo::default()
        }
    }

    fn batch(track: Option<TrackId>, at: Time) -> RecordingBatch {
        RecordingBatch {
            take: MediaRegister {
                media_id: Some(MediaId::from_u128(55)),
                path: "/p/generated/recordings/take.wav".to_owned(),
                probe: probe(),
                content_hash: "abc123".to_owned(),
                folder: None,
                image_sequence: None,
            },
            placement: RecordPlacement {
                sequence: SequenceId::from_u128(SEQ),
                track,
                mode: PlacementMode::NewTrack,
                name: "Voiceover 00:00:01:00".to_owned(),
            },
            at,
            source_in: Duration::ZERO,
            duration: Duration::from_secs(1).unwrap(),
        }
    }

    #[test]
    fn a_take_is_registered_named_and_placed_in_that_order() {
        let mut steps = FakeSteps::new(doc(), true);
        let at = Time::from_secs(1).unwrap();
        let placed = place_recording(&mut steps, &batch(None, at)).unwrap();
        assert_eq!(
            steps.log,
            vec![
                "register /p/generated/recordings/take.wav".to_owned(),
                "rename Voiceover 00:00:01:00".to_owned(),
                format!(
                    "insert on {} at {} mode Some(NewTrack)",
                    TrackId::from_u128(AUDIO),
                    at.flicks()
                ),
            ],
            "the first unlocked audio track is used, and no track is added"
        );
        assert_eq!(placed.at, at);
        assert_eq!(placed.track, Some(TrackId::from_u128(AUDIO)));
        assert_eq!(placed.created_tracks, Vec::new());
        assert!(placed.item.is_some());
        assert_eq!(placed.name.as_deref(), Some("Voiceover 00:00:01:00"));
        assert_eq!(
            placed.path.as_deref(),
            Some("/p/generated/recordings/take.wav")
        );
    }

    #[test]
    fn a_sequence_without_an_audio_track_gets_one() {
        let mut steps = FakeSteps::new(doc_without_audio(), true);
        let placed = place_recording(&mut steps, &batch(None, Time::ZERO)).unwrap();
        assert!(
            steps.log.iter().any(|s| s == "add_track audio"),
            "{:?}",
            steps.log
        );
        assert_eq!(placed.created_tracks.len(), 1);
        assert_eq!(placed.track, Some(placed.created_tracks[0]));
    }

    #[test]
    fn a_track_that_went_away_during_the_take_does_not_cost_the_recording() {
        // The take was started for the locked track; by the time it stops that track cannot be
        // written to, so the take goes to the other audio track instead of failing.
        let mut steps = FakeSteps::new(doc(), true);
        let placed = place_recording(
            &mut steps,
            &batch(Some(TrackId::from_u128(LOCKED)), Time::ZERO),
        )
        .unwrap();
        assert_eq!(placed.track, Some(TrackId::from_u128(AUDIO)));
        // And a track that is gone altogether falls back the same way.
        let mut steps = FakeSteps::new(doc(), true);
        let placed = place_recording(
            &mut steps,
            &batch(Some(TrackId::from_u128(404)), Time::ZERO),
        )
        .unwrap();
        assert_eq!(placed.track, Some(TrackId::from_u128(AUDIO)));
    }

    #[test]
    fn a_sequence_that_went_away_leaves_the_take_in_the_bin() {
        let mut steps = FakeSteps::new(Project::new("Empty"), true);
        let placed = place_recording(&mut steps, &batch(None, Time::ZERO)).unwrap();
        assert_eq!(placed.item, None, "there is nowhere to place it");
        assert_eq!(placed.track, None);
        assert!(placed.registered.created, "but the asset is kept");
        assert_eq!(placed.name.as_deref(), Some("Voiceover 00:00:01:00"));
        assert!(
            !steps.log.iter().any(|s| s.starts_with("insert")),
            "{:?}",
            steps.log
        );
    }

    #[test]
    fn a_take_whose_audio_is_already_in_the_project_keeps_the_name_it_had() {
        let mut steps = FakeSteps::new(doc(), false);
        let placed = place_recording(&mut steps, &batch(None, Time::ZERO)).unwrap();
        assert!(
            !steps.log.iter().any(|s| s.starts_with("rename")),
            "an existing asset is not renamed: {:?}",
            steps.log
        );
        assert!(!placed.registered.created);
        assert_eq!(placed.path, None, "the asset that was there keeps its file");
        assert_eq!(placed.name, None);
    }
}
