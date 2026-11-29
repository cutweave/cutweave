// SPDX-License-Identifier: GPL-3.0-or-later
//! Recorder tests (WP-2E.04). Everything here runs without a microphone: the synthetic device
//! ([`FakeInput`]) takes the cpal backend's place, so the WAV, the checkpoints, the frame count,
//! the level meter and all three stop paths (finish, cancel, device loss) are covered on a
//! machine with no audio hardware at all. Only the cpal backend needs a real device; the
//! manual checklist in the module docs covers it.
#![allow(clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::time::Duration as StdDuration;

use cutweave_model::{FLICKS_PER_SECOND, SampleRate};

use super::*;
use crate::clock::ManualClock;

/// A folder of this test's own, removed at the end.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir = std::env::temp_dir().join(format!(
            "cutweave-record-{}-{name}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }

    fn take(&self) -> PathBuf {
        self.0.join("take.wav")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The samples of a WAV this crate wrote, interleaved.
fn samples_of(path: &Path) -> Vec<f32> {
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes.len() >= wav::HEADER_LEN, "not a WAV");
    bytes[wav::HEADER_LEN..]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| f32::from_le_bytes(*b))
        .collect()
}

#[test]
fn a_take_is_written_with_every_frame_the_device_handed_in() {
    let dir = Temp::new("frames");
    let frames = 48_000;
    let fake = FakeInput::of(Signal::Sine {
        hz: 1_000.0,
        amplitude: 0.5,
    })
    .fast(frames);
    let input = AudioInput::start(InputConfig::default().with_fake(fake), &dir.take()).unwrap();
    assert_eq!(input.info().rate, SampleRate::HZ_48_000);
    assert_eq!(input.info().channels, 1);
    assert!(input.wait_for_frames(frames, StdDuration::from_secs(30)));
    let capture = input.finish().unwrap();
    assert_eq!(capture.frames, frames, "no frame may be lost");
    assert_eq!(capture.dropped, 0);
    assert_eq!(capture.interrupted, None);
    assert_eq!(capture.duration(), StdDuration::from_secs(1));
    assert_eq!(samples_of(&capture.path).len() as u64, frames);
    // The file the recorder left needs no repair.
    let found = wav::repair(&capture.path).unwrap();
    assert_eq!(
        found,
        wav::Repaired {
            frames,
            rate: 48_000,
            channels: 1,
            repaired: false
        }
    );
}

#[test]
fn five_minutes_of_audio_drops_nothing() {
    // The WBS asks for a 5-minute take with no dropped sample: at `Pace::Fast` the synthetic
    // device hands it in as fast as the writer takes it, so this is seconds of wall clock.
    let dir = Temp::new("long");
    let frames = 48_000 * 60 * 5;
    let fake = FakeInput::of(Signal::Silence).fast(frames);
    let input = AudioInput::start(InputConfig::default().with_fake(fake), &dir.take()).unwrap();
    assert!(
        input.wait_for_frames(frames, StdDuration::from_secs(120)),
        "the synthetic device did not finish handing 5 minutes in"
    );
    let capture = input.finish().unwrap();
    assert_eq!(capture.frames, frames);
    assert_eq!(capture.dropped, 0);
    assert_eq!(capture.duration(), StdDuration::from_secs(300));
}

#[test]
fn clicks_land_on_the_frames_they_were_captured_at() {
    // What the ±10 ms alignment criterion rests on: the file holds exactly what the device
    // handed in, in order, with nothing inserted or lost, so a click at frame n is at sample n.
    let dir = Temp::new("clicks");
    let frames = 48_000;
    let fake = FakeInput::of(Signal::Clicks {
        every_frames: 4_800,
        amplitude: 1.0,
    })
    .fast(frames);
    let input = AudioInput::start(InputConfig::default().with_fake(fake), &dir.take()).unwrap();
    assert!(input.wait_for_frames(frames, StdDuration::from_secs(30)));
    let capture = input.finish().unwrap();
    let samples = samples_of(&capture.path);
    let clicks: Vec<usize> = samples
        .iter()
        .enumerate()
        .filter(|(_, s)| **s > 0.5)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(clicks, (0..10).map(|i| i * 4_800).collect::<Vec<_>>());
}

#[test]
fn the_level_meter_follows_the_signal_and_a_reading_clears_it() {
    let dir = Temp::new("level");
    let fake = FakeInput::of(Signal::Sine {
        hz: 500.0,
        amplitude: 0.5,
    });
    let input = AudioInput::start(InputConfig::default().with_fake(fake), &dir.take()).unwrap();
    assert!(input.wait_for_frames(4_800, StdDuration::from_secs(10)));
    // A tenth of a second of a 500 Hz sine reaches its peak several times over.
    let mut peak = [0.0f32; 2];
    for _ in 0..50 {
        let level = input.level();
        peak = [peak[0].max(level[0]), peak[1].max(level[1])];
        if peak[0] > 0.4 {
            break;
        }
        std::thread::sleep(StdDuration::from_millis(20));
    }
    assert!(peak[0] > 0.4 && peak[0] <= 0.5 + 1e-6, "peak was {peak:?}");
    assert_eq!(peak[0], peak[1], "a mono take drives both meter channels");
    // Reading cleared it: a reading taken at once is below the signal's peak.
    let _ = input.level();
    assert!(input.level()[0] < 0.5);
    input.cancel();
}

#[test]
fn a_cancelled_take_takes_its_file_with_it() {
    let dir = Temp::new("cancel");
    let path = dir.take();
    let input = AudioInput::start(
        InputConfig::default().with_fake(FakeInput::of(Signal::Silence)),
        &path,
    )
    .unwrap();
    assert!(path.exists());
    assert!(input.wait_for_frames(480, StdDuration::from_secs(10)));
    input.cancel();
    assert!(!path.exists(), "a cancelled take must leave no file");
}

#[test]
fn a_recorder_nobody_finished_stops_and_leaves_no_file() {
    // What a project close and a shutdown do: the recorder is dropped, which is cancel.
    let dir = Temp::new("drop");
    let path = dir.take();
    {
        let input = AudioInput::start(
            InputConfig::default().with_fake(FakeInput::of(Signal::Silence)),
            &path,
        )
        .unwrap();
        assert!(input.wait_for_frames(480, StdDuration::from_secs(10)));
    }
    assert!(!path.exists(), "a dropped recorder must leave no file");
}

#[test]
fn a_device_that_goes_away_ends_the_take_and_keeps_what_was_captured() {
    let dir = Temp::new("lost");
    let fake = FakeInput::of(Signal::Sine {
        hz: 440.0,
        amplitude: 0.25,
    })
    .unplugged_after(2_400);
    let input = AudioInput::start(InputConfig::default().with_fake(fake), &dir.take()).unwrap();
    let mut waited = StdDuration::ZERO;
    while input.stats().state != RecordState::Interrupted && waited < StdDuration::from_secs(10) {
        std::thread::sleep(StdDuration::from_millis(10));
        waited += StdDuration::from_millis(10);
    }
    assert_eq!(input.stats().state, RecordState::Interrupted);
    let reason = input.interrupted().expect("the loss must be reported");
    assert!(reason.contains("removed"), "{reason}");
    let capture = input.finish().unwrap();
    assert_eq!(capture.frames, 2_400, "everything captured is kept");
    assert!(capture.interrupted.is_some());
    assert!(!wav::repair(&capture.path).unwrap().repaired);
}

/// A backend that refuses to open, as a microphone the operating system forbids does.
struct Refusing(InputError);

impl InputBackend for Refusing {
    fn open(
        &mut self,
        _request: &InputRequest,
        sink: CaptureSink,
        _errors: InputErrors,
    ) -> Result<Box<dyn LiveInput>, InputError> {
        drop(sink);
        Err(self.0.clone())
    }
}

#[test]
fn a_refused_microphone_fails_before_any_file_is_made() {
    let dir = Temp::new("denied");
    let path = dir.take();
    let error = AudioInput::start_with(
        InputConfig::default(),
        &path,
        Box::new(|| {
            Box::new(Refusing(InputError::PermissionDenied(
                "the microphone is off for this app".into(),
            ))) as Box<dyn InputBackend>
        }),
        None,
    )
    .unwrap_err();
    assert!(
        matches!(error, InputError::PermissionDenied(_)),
        "{error:?}"
    );
    assert!(
        !path.exists(),
        "a start that failed must leave nothing behind"
    );
}

#[test]
fn a_take_cannot_be_recorded_over_another() {
    let dir = Temp::new("twice");
    let path = dir.take();
    std::fs::write(&path, b"an earlier take").unwrap();
    let error = AudioInput::start(
        InputConfig::default().with_fake(FakeInput::of(Signal::Silence)),
        &path,
    )
    .unwrap_err();
    assert!(matches!(error, InputError::Io(_)), "{error:?}");
    assert_eq!(std::fs::read(&path).unwrap(), b"an earlier take");
}

#[test]
fn a_take_is_anchored_at_the_first_frame_the_clock_ran_for() {
    // The anchor is what puts the clip on the right frame: the timeline position of the take's
    // audio, read in the capture callback, with the device's own capture latency taken off.
    // `ManualClock` gives an exact truth to compare against, so this measures the arithmetic
    // (which must add no error of its own), not a device.
    let dir = Temp::new("anchor");
    let clock = ManualClock::new(SampleRate::HZ_48_000);
    clock.seek(Time::from_secs(5).unwrap());
    let fake = FakeInput {
        latency: StdDuration::from_millis(10),
        period_frames: 480,
        ..FakeInput::of(Signal::Silence)
    };
    let input = AudioInput::start_against(
        InputConfig::default().with_fake(fake),
        &dir.take(),
        clock.clock(),
    )
    .unwrap();
    // While the transport has not played, the take has no timeline to line up with: the frames
    // captured meanwhile are pre-roll.
    assert!(input.wait_for_frames(960, StdDuration::from_secs(10)));
    assert_eq!(input.anchor(), None, "a clock that holds anchors nothing");
    let before = input.stats().captured;
    clock.play();
    let mut waited = StdDuration::ZERO;
    while input.anchor().is_none() && waited < StdDuration::from_secs(10) {
        std::thread::sleep(StdDuration::from_millis(5));
        waited += StdDuration::from_millis(5);
    }
    let anchor = input.anchor().expect("a running clock anchors the take");
    // The position: 5 s, less the 10 ms the device says its samples are old. The manual clock
    // advances only when the test moves it, so the figure is exact.
    assert_eq!(
        anchor.at,
        Time::from_flicks(Time::from_secs(5).unwrap().flicks() - FLICKS_PER_SECOND / 100).unwrap(),
        "the anchor is the clock's position less the capture latency, to the flick"
    );
    assert_eq!(anchor.generation, clock.clock().generation());
    // The frame it belongs to is a frame the take really holds, at or after the pre-roll.
    assert!(anchor.frame >= before, "{} < {before}", anchor.frame);
    let capture = input.finish().unwrap();
    assert!(capture.frames > anchor.frame);
    // A seek during the take shows up as another generation: the take no longer lines up.
    let generation = anchor.generation;
    clock.seek(Time::ZERO);
    assert_ne!(clock.clock().generation(), generation);
}

#[test]
fn a_take_without_an_output_has_no_anchor() {
    let dir = Temp::new("no-clock");
    let input = AudioInput::start(
        InputConfig::default().with_fake(FakeInput::of(Signal::Silence)),
        &dir.take(),
    )
    .unwrap();
    assert!(input.wait_for_frames(480, StdDuration::from_secs(10)));
    assert_eq!(input.anchor(), None);
    input.cancel();
}

#[test]
fn the_environment_variable_picks_the_input() {
    assert_eq!(InputDevice::parse(""), InputDevice::Default);
    assert_eq!(InputDevice::parse(" default "), InputDevice::Default);
    assert_eq!(InputDevice::parse("NULL"), InputDevice::Null);
    assert_eq!(InputDevice::parse("off"), InputDevice::Null);
    assert_eq!(
        InputDevice::parse("Yeti"),
        InputDevice::Named("Yeti".to_owned())
    );
    // The null input is silent, and needs no device.
    let config = InputConfig::new(InputDevice::Null);
    assert_eq!(config.fake.map(|f| f.signal), Some(Signal::Silence));
}

#[test]
fn a_stereo_device_writes_a_stereo_file() {
    let dir = Temp::new("stereo");
    let fake = FakeInput {
        channels: 2,
        ..FakeInput::of(Signal::Sine {
            hz: 1_000.0,
            amplitude: 1.0,
        })
    }
    .fast(1_000);
    let input = AudioInput::start(InputConfig::default().with_fake(fake), &dir.take()).unwrap();
    assert!(input.wait_for_frames(1_000, StdDuration::from_secs(10)));
    let capture = input.finish().unwrap();
    assert_eq!((capture.channels, capture.frames), (2, 1_000));
    assert_eq!(samples_of(&capture.path).len(), 2_000);
    // A recorder told to keep one channel records one, whatever the device has.
    let mono = InputConfig {
        channels: 1,
        ..InputConfig::default()
    }
    .with_fake(FakeInput {
        channels: 2,
        ..FakeInput::of(Signal::Silence)
    });
    let path = dir.0.join("mono.wav");
    let input = AudioInput::start(mono, &path).unwrap();
    assert_eq!(input.info().channels, 1);
    input.cancel();
}
