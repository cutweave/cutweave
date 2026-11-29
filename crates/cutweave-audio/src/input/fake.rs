// SPDX-License-Identifier: GPL-3.0-or-later
//! The input without a device: the silent input (`CUTWEAVE_AUDIO_INPUT=null`) and the synthetic
//! devices of the recorder's tests. A thread hands a period of a known signal in every period on
//! a wall-clock schedule, exactly as a device would, so everything above the backend seam runs
//! without a microphone.
//!
//! [`Pace::Fast`] drops the schedule and hands a fixed number of frames in as fast as the machine
//! can: a test that has to prove nothing is dropped over five minutes of audio takes
//! milliseconds.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration as StdDuration, Instant};

use super::{
    CaptureSink, FakeInput, InputBackend, InputError, InputErrors, InputInfo, InputRequest,
    LiveInput, Pace, Signal,
};

/// One synthetic stream: a thread filling the sink every period.
pub(crate) struct FakeStream {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    info: InputInfo,
}

/// The sample of `signal` at frame `n`.
// A generated sample: the phase is exact (the frame within a second), and the result is an f32
// sample like every other one in the mixer.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn sample_at(signal: Signal, rate: u32, n: u64) -> f32 {
    match signal {
        Signal::Silence => 0.0,
        Signal::Sine { hz, amplitude } => {
            let rate = rate.max(1);
            let t = f64::from(u32::try_from(n % u64::from(rate)).unwrap_or(0)) / f64::from(rate);
            amplitude * (std::f64::consts::TAU * hz * t).sin() as f32
        }
        Signal::Clicks {
            every_frames,
            amplitude,
        } => {
            if every_frames > 0 && n.is_multiple_of(u64::from(every_frames)) {
                amplitude
            } else {
                0.0
            }
        }
    }
}

impl FakeStream {
    fn spawn(
        mut sink: CaptureSink,
        fake: FakeInput,
        info: InputInfo,
        errors: InputErrors,
    ) -> Result<FakeStream, InputError> {
        let rate = info.rate.hz();
        let channels = usize::from(info.channels.max(1));
        let period_frames = usize::try_from(fake.period_frames.clamp(1, 8192)).unwrap_or(480);
        let latency_ns = u64::try_from(fake.latency.as_nanos()).unwrap_or(u64::MAX);
        let period = StdDuration::from_nanos(
            (period_frames as u64).saturating_mul(1_000_000_000) / u64::from(rate.max(1)),
        );
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("cutweave-audio-fake-input".into())
            .spawn(move || {
                let mut buf = vec![0.0f32; period_frames * channels];
                let mut frame: u64 = 0;
                let mut deadline = Instant::now();
                let mut reported = false;
                let limit = match fake.pace {
                    Pace::Fast { frames } => Some(frames),
                    Pace::Realtime => None,
                };
                while !thread_stop.load(Ordering::Acquire) {
                    if fake.fails_after.is_some_and(|after| frame >= after) {
                        // The device was unplugged: it says so once and goes quiet, as a real
                        // one does, and the recorder ends the take.
                        if !reported {
                            reported = true;
                            errors.report(super::InputFault::Fatal(
                                "the input device was removed".into(),
                            ));
                        }
                        std::thread::sleep(super::DRAIN_POLL);
                        continue;
                    }
                    let room = limit.map_or(period_frames as u64, |limit| {
                        limit.saturating_sub(frame).min(period_frames as u64)
                    });
                    if room == 0 {
                        // Everything a `Fast` device had to give is in: it goes quiet, and the
                        // recording ends when the caller stops it.
                        std::thread::sleep(super::DRAIN_POLL);
                        continue;
                    }
                    let samples = usize::try_from(room).unwrap_or(0) * channels;
                    // A device of its own pace waits for the writer instead of overrunning it,
                    // so a `Fast` take is faster than real time and still loses nothing.
                    if limit.is_some() && sink.room() < samples {
                        std::thread::sleep(StdDuration::from_millis(1));
                        continue;
                    }
                    for (i, slot) in buf[..samples].iter_mut().enumerate() {
                        *slot = sample_at(fake.signal, rate, frame + (i / channels) as u64);
                    }
                    sink.capture(&buf[..samples], channels, latency_ns);
                    frame += room;
                    if limit.is_none() {
                        deadline += period;
                        let now = Instant::now();
                        if let Some(wait) = deadline.checked_duration_since(now) {
                            std::thread::sleep(wait);
                        } else if now.duration_since(deadline) > StdDuration::from_millis(200) {
                            // Suspended or starved: restart the schedule instead of bursting.
                            deadline = now;
                        }
                    }
                }
                drop(sink);
            })
            .map_err(|e| InputError::Thread(e.to_string()))?;
        Ok(FakeStream {
            stop,
            thread: Some(thread),
            info,
        })
    }
}

impl LiveInput for FakeStream {
    fn info(&self) -> InputInfo {
        self.info.clone()
    }
}

impl Drop for FakeStream {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take()
            && t.join().is_err()
        {
            tracing::error!("the synthetic audio input thread panicked");
        }
    }
}

/// The input without a device: it always opens, and hands in what it was configured with.
pub(crate) struct FakeBackend {
    fake: FakeInput,
}

impl FakeBackend {
    pub(crate) fn new(fake: FakeInput) -> FakeBackend {
        FakeBackend { fake }
    }
}

impl InputBackend for FakeBackend {
    fn open(
        &mut self,
        request: &InputRequest,
        sink: CaptureSink,
        errors: InputErrors,
    ) -> Result<Box<dyn LiveInput>, InputError> {
        let channels = self.fake.channels.clamp(1, request.channels.max(1));
        let info = InputInfo {
            host: "fake".into(),
            device: "synthetic input".into(),
            rate: self.fake.rate,
            channels,
            sample_format: "F32".into(),
            period_frames: Some(self.fake.period_frames),
        };
        Ok(Box::new(FakeStream::spawn(sink, self.fake, info, errors)?))
    }
}
