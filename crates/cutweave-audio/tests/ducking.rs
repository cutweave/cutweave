// SPDX-License-Identifier: GPL-3.0-or-later
//! Auto-ducking (WP-2E.06): a 1 kHz music tone at -20 dBFS under a voice burst at -18 dBFS from
//! 2 s to 4 s, with the default settings, measured on the mix and compared with what the
//! settings say it must do.
//!
//! Every expected value is computed here from the signal and the settings (the threshold, the
//! attack and release slopes, the follower's time constant, the lookahead); the engine is never
//! asked what it expects. The gain is measured sample by sample as the ratio of the music in
//! the ducked mix (the mix less the voice rendered alone) to the music rendered alone, at the
//! samples where the music is far from zero.
#![allow(
    clippy::unwrap_used,
    clippy::float_cmp,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

mod common;

use std::sync::Arc;
use std::time::Duration as StdDuration;

use common::{RATE, Seg, factory, max_diff, render_ready, secs, segments, sine};
use cutweave_audio::rt_alloc::{CountingAlloc, RtSection};
use cutweave_audio::{
    BusGraph, DuckParams, LimiterConfig, Mixer, MixerConfig, SourceFactory, ToneSpec, duck_curve,
    mixdown_with,
};
use cutweave_model::{Time, TrackId};
use cutweave_render::AudioSegment;

#[global_allocator]
static ALLOC: CountingAlloc = CountingAlloc;

/// A change to a ducker's settings.
type Change = Box<dyn Fn(&mut DuckParams)>;

const MUSIC: u128 = 1;
const VOICE: u128 = 2;

fn track(n: u128) -> TrackId {
    TrackId::from_u128(n)
}

fn amplitude(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

/// Music (media 1, 1 kHz at -20 dBFS) on track 1 for 8 s; the voice (media 2, 300 Hz at -18 dBFS)
/// on track 2 from 2 s to 4 s; media 3 is silence for the quiet-sidechain test.
fn project() -> (Arc<dyn SourceFactory>, Vec<Seg>, Vec<Seg>) {
    let specs: [ToneSpec; 2] = [
        sine(1000.0, amplitude(-20.0), 0.0, RATE, 2),
        sine(300.0, amplitude(-18.0), 0.0, RATE, 2),
    ];
    let music = vec![Seg::new(MUSIC, 10, 1, secs(0.0), secs(8.0))];
    let voice = vec![Seg::new(VOICE, 20, 2, secs(2.0), secs(4.0))];
    (factory(&specs), music, voice)
}

fn ducked(extra: impl FnOnce(&mut DuckParams)) -> BusGraph {
    let mut params = DuckParams::new(track(MUSIC), vec![track(VOICE)]);
    extra(&mut params);
    BusGraph::new().with_ducking(params)
}

fn mix(sources: &Arc<dyn SourceFactory>, segs: &[AudioSegment], graph: &BusGraph) -> Vec<f32> {
    let mut out = Vec::new();
    for chunk in mixdown_with(
        sources,
        segs,
        graph,
        Time::ZERO..secs(8.0),
        RATE,
        LimiterConfig::default(),
    )
    .unwrap()
    {
        out.extend_from_slice(&chunk.samples);
    }
    out
}

/// What the mix of the project is made of: the ducked mix, the voice alone and the music alone.
struct Renders {
    ducked: Vec<f32>,
    voice: Vec<f32>,
    music: Vec<f32>,
}

impl Renders {
    fn of(graph: &BusGraph) -> Renders {
        let (sources, music, voice) = project();
        let both = segments(&[music.clone(), voice.clone()].concat());
        let plain = BusGraph::from_segments(&both);
        Renders {
            ducked: mix(&sources, &both, &merge(&plain, graph)),
            voice: mix(&sources, &segments(&voice), &plain),
            music: mix(&sources, &segments(&music), &plain),
        }
    }

    /// The gain the music has at frame `at`, in dB: from the first frame at or after it where the
    /// music alone is at least a quarter of its peak (away from the zero crossings).
    fn gain_db(&self, at: usize) -> f64 {
        let i = (at..at + 48)
            .find(|&i| self.music[i * 2].abs() > 0.025)
            .unwrap();
        let heard = f64::from(self.ducked[i * 2] - self.voice[i * 2]);
        20.0 * (heard / f64::from(self.music[i * 2])).log10()
    }
}

fn merge(plain: &BusGraph, with: &BusGraph) -> BusGraph {
    let mut graph = plain.clone();
    for d in with.ducking() {
        graph.set_ducking(d.clone());
    }
    graph
}

fn frame(seconds: f64) -> usize {
    (seconds * 48_000.0).round() as usize
}

/// The gain reduction, in dB, the settings and the signal call for `t` seconds into the project:
/// computed from the voice's level, not from the engine. The follower is a one-pole average of
/// the signal's power with a 10 ms time constant, so a burst of power `P` crosses a threshold of
/// power `T` after `-tau ln(1 - T/P)` and falls back under it after `tau ln(P/T)`; the gain
/// ramps in dB (`reduction / attack` per second down, `reduction / release` up) and is applied
/// `lookahead` early.
fn expected_db(p: &DuckParams, t: f64) -> f64 {
    let tau = 0.010;
    let voice_power = f64::from(amplitude(-18.0)).powi(2) / 2.0;
    let threshold_power = 10f64.powf(p.threshold_db / 10.0);
    let reduction = p.reduction_db.abs();
    let (onset, end) = (2.0, 4.0);
    let crossing = -tau * (1.0 - threshold_power / voice_power).ln();
    let fall = tau * (voice_power / threshold_power).ln();
    let look = p.lookahead_ms / 1000.0;
    let down_from = onset + crossing - look;
    let up_from = end + fall + p.hold_ms / 1000.0 - look;
    let down = (reduction * (t - down_from) / (p.attack_ms / 1000.0)).clamp(0.0, reduction);
    // The release starts from wherever the attack left off: the burst is long enough for it to
    // have finished.
    let up = (reduction * (t - up_from) / (p.release_ms / 1000.0)).clamp(0.0, reduction);
    if t < end {
        -down
    } else {
        -(reduction - up).max(0.0)
    }
}

/// WBS 2E.06 acceptance: with the defaults the music is down 12 +- 0.5 dB within 150 ms of the
/// voice onset and back within 0.5 dB at most 800 ms after the voice ends; the whole trajectory
/// follows the slopes the settings give.
#[test]
fn the_music_ducks_12_db_under_the_voice_and_returns() {
    let graph = ducked(|_| {});
    let params = graph.ducking()[0].clone();
    let r = Renders::of(&graph);

    let at = |t: f64| r.gain_db(frame(t));
    let attack_end = at(2.150);
    let back = at(4.800);
    eprintln!(
        "gain at onset+150 ms {attack_end:.3} dB, at end+800 ms {back:.3} dB (settings: {} dB, {} ms \
         attack, {} ms release, {} ms hold, {} ms lookahead)",
        params.reduction_db,
        params.attack_ms,
        params.release_ms,
        params.hold_ms,
        params.lookahead_ms
    );
    assert!((attack_end + 12.0).abs() <= 0.5, "{attack_end}");
    assert!((-0.5..=0.01).contains(&back), "{back}");

    // The first frame the music is within 0.5 dB of fully down, and of fully back.
    let mut down = None;
    let mut up = None;
    for i in (frame(1.9)..frame(5.5)).step_by(24) {
        let g = r.gain_db(i);
        if down.is_none() && g <= -11.5 {
            down = Some(i);
        }
        if i > frame(4.0) && up.is_none() && g >= -0.5 {
            up = Some(i);
        }
    }
    let down = (down.unwrap() as f64 / 48.0) - 2000.0;
    let up = (up.unwrap() as f64 / 48.0) - 4000.0;
    eprintln!(
        "within 0.5 dB of -12 dB {down:.1} ms after the onset; within 0.5 dB of 0 dB {up:.1} ms after the end"
    );
    assert!(down <= 150.0 && up <= 800.0);

    // And every 5 ms of the whole run is where the maths says, to half a dB.
    let mut worst: f64 = 0.0;
    for i in (frame(1.5)..frame(6.0)).step_by(240) {
        let t = i as f64 / 48_000.0;
        let err = (r.gain_db(i) - expected_db(&params, t)).abs();
        worst = worst.max(err);
        assert!(
            err <= 0.5,
            "t = {t:.3} s: {} dB, expected {}",
            r.gain_db(i),
            expected_db(&params, t)
        );
    }
    eprintln!("largest distance from the computed trajectory: {worst:.3} dB");
    // The music is not touched before the burst or long after it.
    assert_eq!(r.gain_db(frame(1.0)), 0.0);
    assert!(r.gain_db(frame(7.0)).abs() < 1e-4);
}

/// The lookahead is real: with 10 ms the music is already on its way down when the voice starts
/// (at the onset the gain is about 0.24 dB/ms x 10 ms = 2.4 dB down), with none it is not.
#[test]
fn the_lookahead_starts_the_reduction_before_the_voice() {
    let with = Renders::of(&ducked(|_| {}));
    let without = Renders::of(&ducked(|p| p.lookahead_ms = 0.0));
    let (a, b) = (with.gain_db(frame(2.0)), without.gain_db(frame(2.0)));
    eprintln!("gain at the onset: {a:.2} dB with 10 ms lookahead, {b:.2} dB without");
    // 12 dB per 50 ms, started 10 ms before the follower crossed (0.4 to 0.6 ms in).
    assert!((a + 0.24 * 10.0).abs() <= 0.5, "{a}");
    assert!(b >= -0.25, "{b}");
}

/// WBS: with the sidechain silent (or under the threshold) every sample passes as it would
/// with no ducker at all, bit for bit.
#[test]
fn a_quiet_sidechain_changes_no_sample() {
    let (sources, music, voice) = project();
    let both = segments(&[music.clone(), voice.clone()].concat());
    let plain = BusGraph::from_segments(&both);
    let reference = mix(&sources, &both, &plain);

    // Sources that play nothing (no clips), a ducker that is off, and a voice 40 dB under the
    // threshold, all leave the audio untouched.
    let silent = mix(
        &sources,
        &both,
        &merge(&plain, &ducked(|p| p.sources = vec![track(9)])),
    );
    let off = mix(
        &sources,
        &both,
        &merge(&plain, &ducked(|p| p.enabled = false)),
    );
    let faint = {
        let quiet = segments(&[music.clone(), voice.clone()].concat())
            .into_iter()
            .map(|mut s| {
                if s.track == track(VOICE) {
                    s.track_gain_db = -60.0;
                }
                s
            })
            .collect::<Vec<_>>();
        let g = BusGraph::from_segments(&quiet);
        let reference = mix(&sources, &quiet, &g);
        (
            mix(&sources, &quiet, &merge(&g, &ducked(|_| {}))),
            reference,
        )
    };
    for (what, got) in [
        ("no sources", &silent),
        ("disabled", &off),
        ("quiet voice", &faint.0),
    ] {
        let want = if what == "quiet voice" {
            &faint.1
        } else {
            &reference
        };
        assert!(got == want, "{what}: the ducker changed a sample");
    }
    let (diff, _) = max_diff(&silent, &reference);
    eprintln!("silent sidechain: largest difference {diff} (bit-exact)");
}

/// Preview equals export: the same project renders the same samples every time, and the real-time
/// mixer, in callbacks of several sizes, produces the offline mix.
#[test]
fn the_same_project_renders_the_same_samples_in_every_mix() {
    let (sources, music, voice) = project();
    let both = segments(&[music, voice].concat());
    let graph = merge(&BusGraph::from_segments(&both), &ducked(|_| {}));
    let first = mix(&sources, &both, &graph);
    let second = mix(&sources, &both, &graph);
    assert!(first == second, "two offline renders differ");
    assert!(
        first.iter().any(|&s| s != 0.0) && first.len() == 8 * 48_000 * 2,
        "an empty render proves nothing"
    );

    let frames = 6 * 48_000;
    for buffer in [256usize, 480, 1000] {
        let (mut mixer, handle) = Mixer::new(MixerConfig::new(RATE), sources.clone()).unwrap();
        handle.set_mix(&both, &graph).unwrap();
        handle.seek(Time::ZERO);
        let got = render_ready(&mut mixer, frames, buffer);
        let (diff, at) = max_diff(&got[..frames * 2], &first[..frames * 2]);
        eprintln!(
            "real time at {buffer} frames vs offline: largest difference {diff} at sample {at}"
        );
        assert!(diff <= 1e-6, "buffer {buffer}: {diff} at {at}");
        assert_eq!(handle.stats().underrun_frames, 0);
    }
}

/// WBS: `audio.get_duck_curve` agrees with the gain the mix applies within 0.2 dB, everywhere
/// (the breakpoints are within 0.05 dB of the applied gain).
#[test]
fn the_curve_agrees_with_the_rendered_gain() {
    let graph = ducked(|_| {});
    let r = Renders::of(&graph);
    let (sources, music, voice) = project();
    let both = segments(&[music, voice].concat());
    let curve = duck_curve(
        &sources,
        &both,
        &merge(&BusGraph::from_segments(&both), &graph),
        track(MUSIC),
        Time::ZERO..secs(8.0),
        RATE,
    )
    .unwrap();
    eprintln!(
        "curve: {} breakpoints {:?}",
        curve.points.len(),
        curve.points
    );
    let mut worst: f64 = 0.0;
    for i in (0..frame(8.0) - 48).step_by(97) {
        let err = (r.gain_db(i) - curve.gr_db_at(i as i64)).abs();
        worst = worst.max(err);
    }
    eprintln!("largest distance between the curve and the rendered gain: {worst:.4} dB");
    assert!(worst <= 0.2, "{worst}");
    assert!(curve.points.len() <= 12, "a burst needs few breakpoints");
    // A track with no ducker has a flat curve.
    let flat = duck_curve(
        &sources,
        &both,
        &BusGraph::from_segments(&both),
        track(MUSIC),
        Time::ZERO..secs(1.0),
        RATE,
    )
    .unwrap();
    assert!(flat.points.iter().all(|p| p.gr_db == 0.0));
}

/// Changing the ducking while the mixer plays: no heap operation in the callback (plan
/// application included), no underrun, and the gain never moves faster than the attack slope
/// plus the lookahead glide, so no step.
#[test]
fn changing_the_settings_during_playback_is_silent_and_smooth() {
    let (sources, music, voice) = project();
    // A voice that runs the whole time, so the ducker is working when the settings change.
    let _ = voice;
    let both = segments(&[music, vec![Seg::new(VOICE, 20, 2, secs(0.0), secs(8.0))]].concat());
    let plain = BusGraph::from_segments(&both);
    let (mut mixer, handle) = Mixer::new(MixerConfig::new(RATE), sources.clone()).unwrap();
    handle
        .set_mix(&both, &merge(&plain, &ducked(|_| {})))
        .unwrap();
    handle.seek(Time::ZERO);

    let mut heard: Vec<f32> = Vec::new();
    let mut heap = 0;
    let mut buf = vec![0.0f32; 512];
    let stages: [(usize, Change); 6] = [
        (40, Box::new(|p| p.reduction_db = -6.0)),
        (80, Box::new(|p| p.threshold_db = -60.0)),
        (120, Box::new(|p| p.lookahead_ms = 2.0)),
        (160, Box::new(|p| p.enabled = false)),
        (200, Box::new(|p| p.enabled = true)),
        (240, Box::new(|p| p.sources = vec![track(9)])),
    ];
    let mut params = DuckParams::new(track(MUSIC), vec![track(VOICE)]);
    for round in 0..300usize {
        for (at, change) in &stages {
            if round == *at {
                change(&mut params);
                handle
                    .set_buses(&merge(
                        &plain,
                        &BusGraph::new().with_ducking(params.clone()),
                    ))
                    .unwrap();
            }
        }
        loop {
            let s = RtSection::enter();
            let ready = mixer.ready(4800);
            heap += s.exit();
            if ready {
                break;
            }
            std::thread::sleep(StdDuration::from_micros(200));
        }
        let s = RtSection::enter();
        let info = mixer.render(&mut buf);
        heap += s.exit();
        if info.position.is_some() {
            heard.extend_from_slice(&buf);
        }
    }
    assert_eq!(heap, 0, "the callback touched the heap");
    assert_eq!(handle.stats().underrun_frames, 0);

    // The music's gain: the mix less the analytic voice, over the analytic music, at the samples
    // where the music is large.
    let voice_at = |n: usize| {
        f64::from(amplitude(-18.0)) * (std::f64::consts::TAU * 300.0 * n as f64 / 48_000.0).sin()
    };
    let music_at = |n: usize| {
        f64::from(amplitude(-20.0)) * (std::f64::consts::TAU * 1000.0 * n as f64 / 48_000.0).sin()
    };
    let mut last: Option<(usize, f64)> = None;
    let mut steepest: f64 = 0.0;
    let mut deepest: f64 = 0.0;
    for n in 0..heard.len() / 2 {
        let m = music_at(n);
        if m.abs() < 0.05 {
            continue;
        }
        let g = 20.0 * ((f64::from(heard[n * 2]) - voice_at(n)) / m).log10();
        deepest = deepest.min(g);
        if let Some((n0, g0)) = last {
            steepest = steepest.max((g - g0).abs() / (n - n0) as f64);
        }
        last = Some((n, g));
    }
    eprintln!(
        "settings changed 6 times: steepest {steepest:.5} dB per sample (attack slope 0.005), deepest {deepest:.2} dB, {heap} heap operations"
    );
    assert!(deepest < -11.9, "the ducker never worked: {deepest}");
    assert!(
        steepest <= 0.005 + 1e-4,
        "a step of {steepest} dB per sample"
    );
}

/// The ducking delay exists only while ducking is in use: with none, `latency()` is the limiter's
/// alone (and the mixdown's the same); with a ducker it is 20 ms more, in both. Switching ducking
/// on and off while playing glides the delay and does not step the audio.
#[test]
fn the_delay_is_there_only_while_ducking_is_in_use() {
    let (sources, music, voice) = project();
    let both = segments(&[music, voice].concat());
    let plain = BusGraph::from_segments(&both);
    let with = merge(&plain, &ducked(|_| {}));
    let limiter = cutweave_audio::Limiter::new(LimiterConfig::default(), RATE)
        .unwrap()
        .latency();

    let offline_latency = |g: &BusGraph| {
        mixdown_with(
            &sources,
            &both,
            g,
            Time::ZERO..secs(1.0),
            RATE,
            LimiterConfig::default(),
        )
        .unwrap()
        .latency()
    };
    assert_eq!(offline_latency(&plain), limiter);
    assert_eq!(offline_latency(&with), limiter + 960);
    assert_eq!(
        offline_latency(&merge(&plain, &ducked(|p| p.enabled = false))),
        limiter
    );

    let (mut mixer, handle) = Mixer::new(MixerConfig::new(RATE), sources.clone()).unwrap();
    handle.set_mix(&both, &plain).unwrap();
    handle.seek(Time::ZERO);
    let mut heard = render_ready(&mut mixer, frame(0.5), 256);
    assert_eq!(mixer.latency(), limiter, "no ducking, no delay");
    handle.set_buses(&with).unwrap();
    heard.extend(render_ready(&mut mixer, frame(2.0), 256));
    assert_eq!(mixer.latency(), limiter + 960, "ducking in use");
    // Clearing the ducker releases it (the voice has ended by then) and the delay glides away.
    handle.set_buses(&plain).unwrap();
    heard.extend(render_ready(&mut mixer, frame(3.0), 256));
    assert_eq!(mixer.latency(), limiter, "ducking cleared");

    // No step anywhere in the three states: the loudest sample-to-sample move of the sum of a
    // 1 kHz tone at 0.1 and a 300 Hz tone at 0.126 is 2 pi (1000 x 0.1 + 300 x 0.126) / 48000.
    let bound = (std::f64::consts::TAU * (1000.0 * 0.1 + 300.0 * 0.126) / 48_000.0) as f32 * 1.1;
    let left: Vec<f32> = heard.iter().step_by(2).copied().collect();
    let worst = left
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0, f32::max);
    eprintln!("switching ducking on and off: largest step {worst:.4} (bound {bound:.4})");
    assert!(worst <= bound, "{worst} > {bound}");
    assert_eq!(handle.stats().underrun_frames, 0);
}

/// Where the clock says the audio is, while ducking is switched on and the delay glides: a click
/// every 4800 frames sits at a known timeline sample, so the position the mixer reports (what the
/// output clock publishes, and what a voiceover take anchors to) can be checked against where the
/// click is actually heard. Steady, before and after the glide, it is exact; within a 256-frame
/// buffer of the glide the position is of the buffer's first frame while the audio moves 1/32 of a
/// frame less per frame, so a click at the end of a buffer is up to 8 frames (0.17 ms) from where
/// the buffer-start position puts it.
#[test]
fn the_clock_tells_the_truth_while_ducking_is_switched_on() {
    use cutweave_audio::{PcmFormat, Tone, ToneSpec};
    let clicks = ToneSpec::new(
        Tone::Impulse {
            amplitude: 0.5,
            period: 4800,
        },
        PcmFormat::new(RATE, 2),
    );
    let voice = sine(300.0, 0.1, 0.0, RATE, 2);
    let sources = factory(&[clicks, voice]);
    let both = segments(&[
        Seg::new(MUSIC, 10, 1, secs(0.0), secs(8.0)),
        Seg::new(VOICE, 20, 2, secs(6.0), secs(7.0)),
    ]);
    let plain = BusGraph::from_segments(&both);
    let with = merge(&plain, &ducked(|_| {}));
    let (mut mixer, handle) = Mixer::new(MixerConfig::new(RATE), sources.clone()).unwrap();
    handle.set_mix(&both, &plain).unwrap();
    handle.seek(Time::ZERO);

    let buffer = 256;
    let mut buf = vec![0.0f32; buffer * 2];
    let (mut steady, mut gliding): (i64, i64) = (0, 0);
    let mut clicks_seen = 0;
    for round in 0..560 {
        if round == 50 {
            handle.set_buses(&with).unwrap();
        }
        let mut spins = 0;
        while !mixer.ready(frame(0.1)) {
            spins += 1;
            assert!(spins < 20_000, "lanes never filled");
            std::thread::sleep(StdDuration::from_micros(200));
        }
        let info = mixer.render(&mut buf);
        let Some(position) = info.position else {
            continue;
        };
        let latency = mixer.latency();
        for i in 0..buffer {
            // A click, or the larger half of one that interpolation shared between two frames.
            if buf[i * 2].abs() > 0.2
                && buf[i * 2].abs() >= buf.get(i * 2 + 2).map_or(0.0, |v| v.abs())
            {
                let heard = position + i as i64;
                let off = (heard + 4800 / 2).rem_euclid(4800) - 4800 / 2;
                clicks_seen += 1;
                // The glide is over once the delay has reached its 960 frames: 30720 frames after
                // the switch at buffer 50, plus the ramp and the lanes' hand-off.
                if !(52..=50 + 130).contains(&round) {
                    steady = steady.max(off.abs());
                } else {
                    gliding = gliding.max(off.abs());
                }
            }
        }
        let _ = latency;
    }
    eprintln!(
        "{clicks_seen} clicks: largest distance from the position the mixer reports {steady} frames steady, {gliding} frames while the delay glides"
    );
    assert!(clicks_seen > 20, "{clicks_seen}");
    assert_eq!(
        steady, 0,
        "before and after the glide the position is exact"
    );
    assert!(gliding <= 9, "{gliding} frames");
    assert_eq!(handle.stats().underrun_frames, 0);
}

/// The take a voiceover records is anchored to the output clock when its first frame is captured
/// (WP-2E.04). This plays on the null output in real time, switches ducking on and off while a take
/// records, and starts another take in the middle of the glide, and asks for each take where it
/// lands on the timeline. The clock is bracketed by readings taken before and after the anchor
/// (it never reads backwards within a generation), so the take must land between them whatever the
/// machine's timing; and no seek happens, so the generation the take was anchored to is still the
/// clock's at the end.
#[test]
fn a_take_recorded_while_ducking_is_switched_on_lands_where_the_clock_was() {
    use cutweave_audio::{AudioInput, AudioOutput, FakeInput, InputConfig, OutputConfig, Signal};
    let (sources, music, voice) = project();
    let both = segments(&[music, voice].concat());
    let plain = BusGraph::from_segments(&both);
    let with = merge(&plain, &ducked(|_| {}));
    let (mixer, handle) = Mixer::new(MixerConfig::new(RATE), sources.clone()).unwrap();
    handle.set_master_gain(f64::NEG_INFINITY);
    let output = AudioOutput::start(mixer, OutputConfig::null())
        .map_err(|e| e.error)
        .unwrap();
    let clock = output.clock();
    handle.set_mix(&both, &plain).unwrap();
    handle.seek(Time::ZERO);
    let t0 = std::time::Instant::now();
    while !handle.stats().settled() || clock.generation() == 0 {
        assert!(
            t0.elapsed() < StdDuration::from_secs(5),
            "the seek never applied"
        );
        std::thread::sleep(StdDuration::from_millis(1));
    }
    output.play();
    while !clock.is_running() {
        assert!(
            t0.elapsed() < StdDuration::from_secs(10),
            "the clock never ran"
        );
        std::thread::sleep(StdDuration::from_millis(1));
    }
    let generation = clock.generation();
    let dir = std::env::temp_dir().join(format!("cutweave-duck-take-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake = || FakeInput {
        latency: StdDuration::ZERO,
        ..FakeInput::of(Signal::Silence)
    };
    let start_take = |name: &str| {
        let before = clock.position();
        let input = AudioInput::start_against(
            InputConfig::default().with_fake(fake()),
            &dir.join(name),
            clock.clone(),
        )
        .unwrap();
        let waited = std::time::Instant::now();
        let anchor = loop {
            if let Some(a) = input.anchor() {
                break a;
            }
            assert!(
                waited.elapsed() < StdDuration::from_secs(10),
                "the take never anchored"
            );
            std::thread::sleep(StdDuration::from_millis(1));
        };
        (input, anchor, before, clock.position())
    };
    let lands = |what: &str,
                 anchor: cutweave_audio::input::ClockAnchor,
                 before: Time,
                 after: Time| {
        let ms = |t: Time| t.flicks() as f64 * 1000.0 / cutweave_model::FLICKS_PER_SECOND as f64;
        eprintln!(
            "{what}: the take lands at {:.3} ms; the clock read {:.3} ms before and {:.3} ms after",
            ms(anchor.at),
            ms(before),
            ms(after)
        );
        assert!(
            before <= anchor.at && anchor.at <= after,
            "{what}: outside the clock's readings"
        );
        assert_eq!(anchor.generation, generation);
    };

    // A take that starts with ducking off, and ducking is switched on while it records.
    std::thread::sleep(StdDuration::from_millis(300));
    let (first, a1, b1, c1) = start_take("first.wav");
    lands("ducking off at the start", a1, b1, c1);
    handle.set_buses(&with).unwrap();
    // A second take starts in the middle of the 0.64 s glide.
    std::thread::sleep(StdDuration::from_millis(250));
    let (second, a2, b2, c2) = start_take("second.wav");
    lands("in the middle of the glide", a2, b2, c2);
    assert!(a2.at > a1.at, "the second take is later on the timeline");
    // Ducking is switched off again while both record.
    std::thread::sleep(StdDuration::from_millis(900));
    handle.set_buses(&plain).unwrap();
    std::thread::sleep(StdDuration::from_millis(900));
    let d_clock = clock.position();
    assert_eq!(clock.generation(), generation, "nothing seeked");
    // The first take's anchor did not move when the delay did.
    assert_eq!(first.anchor(), Some(a1));
    assert_eq!(second.anchor(), Some(a2));
    // The clock kept advancing through both glides, never backwards.
    assert!(d_clock > c2);
    let one = first.finish().unwrap();
    let two = second.finish().unwrap();
    assert!(one.frames > two.frames && two.frames > 0);
    drop(output.stop().expect("the mixer comes back"));
    let _ = std::fs::remove_dir_all(&dir);
}
