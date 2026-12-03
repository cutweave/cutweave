// SPDX-License-Identifier: GPL-3.0-or-later
//! What the playback benchmarks drive: the full engine in this process (media, GPU, audio and
//! playback, as the app starts it but with the null audio clock and no window) and the media
//! and projects they play.
//!
//! The engine runs in this process rather than as a child so the benchmark can read the
//! transport's counters (`FullHandle::playback_stats`) at a rate far above the 30 Hz of the
//! `playback.state` event, which is what a drop count and a scrub latency need. Everything else
//! goes through the same commands a client sends, over an in-process connection.
//!
//! The media are made on this machine with the FFmpeg bundle and kept under
//! `target/tmp/bench-scratch/playback/` (never committed). In smoke mode (`--smoke`, and the
//! tests) there is no FFmpeg and no GPU requirement: `FakeBackend` serves small synthetic
//! pictures and the engine renders on the software adapter or, without one, the CPU reference,
//! so the machinery is exercised but the numbers mean nothing.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cutweave_api::{Credential, Token};
use cutweave_engine::{
    AudioConfig, AudioMode, Call, Connection, Engine, EngineConfig, EngineMode, FullConfig,
    FullHandle, FullSubsystems, GpuConfig, LogConfig,
};
use cutweave_media::FakeBackend;
use cutweave_media::testing::{FakeAudio, FakeMedia, FakeVideo};
use cutweave_model::{Duration as ModelDuration, FrameRate, SampleRate};
use serde_json::{Value, json};

use crate::BenchError;
use crate::media::ffmpeg;

/// Flicks per second.
pub const SEC: i64 = 705_600_000;

/// How a run is set up.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Setup {
    /// Tiny synthetic media, the software renderer, seconds instead of minutes.
    pub smoke: bool,
    /// Play through the system's audio output device instead of the null output
    /// (`--audio device`).
    pub device_audio: bool,
}

/// A source file a benchmark plays.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    /// What it is for, part of the file name.
    pub tag: &'static str,
    /// Picture size.
    pub width: u32,
    /// Picture size.
    pub height: u32,
    /// Frames per second.
    pub fps: u32,
    /// Length in seconds.
    pub secs: u32,
    /// Keyframe distance in frames (1: every frame is a keyframe, an intra codec).
    pub gop: u32,
    /// A hue turn in degrees, so layers differ.
    pub hue: u32,
    /// What the file holds.
    pub kind: ClipKind,
}

/// What a [`Clip`] shows and plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipKind {
    /// The moving test pattern, with a steady tone when `tone`.
    Pattern {
        /// Whether the file has a sound track.
        tone: bool,
    },
    /// Black with a white flash on the first frame of every second and a 1 kHz click at the
    /// same instant, the sound as uncompressed PCM so no encoder delay moves it (see
    /// [`verify_sync_clip`]).
    Sync,
}

impl Clip {
    /// The file name, from everything that changes the file.
    #[must_use]
    pub fn file_name(&self) -> String {
        let ext = if self.kind == ClipKind::Sync {
            "mov"
        } else {
            "mp4"
        };
        format!(
            "{}-{}x{}-{}fps-{}s-g{}-h{}.{ext}",
            self.tag, self.width, self.height, self.fps, self.secs, self.gop, self.hue
        )
    }

    fn has_audio(&self) -> bool {
        matches!(self.kind, ClipKind::Pattern { tone: true } | ClipKind::Sync)
    }
}

/// Makes `clip` in `dir` with FFmpeg (a file that is already there is kept); `Ok(None)` when
/// there is no FFmpeg.
pub fn make_clip(dir: &Path, clip: &Clip) -> Result<Option<PathBuf>, BenchError> {
    let out = dir.join(clip.file_name());
    if out.is_file() {
        return Ok(Some(out));
    }
    let Some(tool) = ffmpeg() else {
        return Ok(None);
    };
    std::fs::create_dir_all(dir).map_err(|e| BenchError::io("create", dir, e))?;
    // Written under another name and renamed, so an interrupted run leaves no half file that
    // the next run would take for a finished one.
    let partial = dir.join(format!("{}.partial", clip.file_name()));
    let secs = clip.secs.to_string();
    let size = format!("{}x{}", clip.width, clip.height);
    let mut cmd = Command::new(tool);
    cmd.args(["-v", "error", "-y", "-threads", "4"]);
    match clip.kind {
        ClipKind::Pattern { tone } => {
            cmd.args(["-f", "lavfi", "-i"]).arg(format!(
                "testsrc2=size={size}:rate={},hue=h={}",
                clip.fps, clip.hue
            ));
            if tone {
                cmd.args(["-f", "lavfi", "-i", "sine=frequency=330:sample_rate=48000"]);
            }
            cmd.args(["-t", &secs, "-c:v", "libx264", "-preset", "veryfast"]);
            cmd.args([
                "-crf",
                "30",
                "-g",
                &clip.gop.to_string(),
                "-pix_fmt",
                "yuv420p",
            ]);
            if tone {
                cmd.args(["-ac", "2", "-c:a", "aac", "-b:a", "96k"]);
            }
            cmd.args(["-f", "mp4"]);
        }
        ClipKind::Sync => {
            // The flash is the first frame of each second (`mod(t, 1)` is below one frame),
            // the click the first 4 ms of it; both are exact multiples of the sample and frame
            // grids, which `verify_sync_clip` then checks in the file.
            cmd.args(["-f", "lavfi", "-i"]).arg(format!(
                "color=c=black:s={size}:r={},drawbox=x=0:y=0:w=iw:h=ih:color=white:t=fill:\
                 enable='lt(mod(t,1),{:.6})'",
                clip.fps,
                0.5 / f64::from(clip.fps)
            ));
            cmd.args(["-f", "lavfi", "-i"])
                .arg("aevalsrc='if(lt(mod(t,1),0.004),0.8*sin(2*PI*1000*t),0)':s=48000:c=mono");
            cmd.args(["-t", &secs, "-c:v", "libx264", "-preset", "veryfast"]);
            cmd.args([
                "-crf",
                "28",
                "-g",
                &clip.gop.to_string(),
                "-pix_fmt",
                "yuv420p",
            ]);
            cmd.args(["-c:a", "pcm_s16le", "-f", "mov"]);
        }
    }
    let status = cmd
        .arg(&partial)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| BenchError::io("run ffmpeg for", &partial, e))?;
    if !status.success() {
        let _ = std::fs::remove_file(&partial);
        return Err(BenchError::Other(format!(
            "ffmpeg could not make {} ({status})",
            out.display()
        )));
    }
    std::fs::rename(&partial, &out).map_err(|e| BenchError::io("rename", &partial, e))?;
    Ok(Some(out))
}

/// What [`verify_sync_clip`] found in the file: where the flashes and the clicks are, read back
/// by FFmpeg from the file itself and not from the engine.
#[derive(Clone, Debug, PartialEq)]
pub struct SyncReference {
    /// Frame indices of the white frames.
    pub flash_frames: Vec<i64>,
    /// Sample indices (48 kHz) at which each click starts.
    pub click_samples: Vec<i64>,
}

impl SyncReference {
    /// The largest distance between a flash and its click, in milliseconds: the file's own A/V
    /// offset, which is the reference's error and has to be far below what is measured.
    #[must_use]
    pub fn worst_skew_ms(&self, fps: u32) -> f64 {
        self.flash_frames
            .iter()
            .zip(&self.click_samples)
            .map(|(f, c)| {
                #[allow(clippy::cast_precision_loss)]
                let flash = *f as f64 / f64::from(fps);
                #[allow(clippy::cast_precision_loss)]
                let click = *c as f64 / 48_000.0;
                (flash - click).abs() * 1000.0
            })
            .fold(0.0, f64::max)
    }
}

/// Decodes the sync clip with FFmpeg, outside the engine, and finds its flashes (luma of a
/// 16x9 reduction above 128) and clicks (the first sample above 0.3 after silence).
///
/// This is what makes the reference trustworthy: the engine is judged against the file's own
/// content, read by a different program, and a file whose flash and click are not where the
/// generating expression put them is refused before anything is measured.
pub fn verify_sync_clip(path: &Path, fps: u32) -> Result<SyncReference, BenchError> {
    let tool = ffmpeg().ok_or_else(|| BenchError::Other("no ffmpeg to verify the clip".into()))?;
    let run = |args: &[&str]| -> Result<Vec<u8>, BenchError> {
        let out = Command::new(&tool)
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| BenchError::io("run ffmpeg on", path, e))?;
        if out.status.success() {
            Ok(out.stdout)
        } else {
            Err(BenchError::Other(format!(
                "ffmpeg could not read {}: {}",
                path.display(),
                String::from_utf8_lossy(&out.stderr)
            )))
        }
    };
    // 16x9 gray bytes per frame: the mean of a frame tells black from white.
    let video = run(&[
        "-an",
        "-vf",
        "scale=16:9,format=gray",
        "-f",
        "rawvideo",
        "-",
    ])?;
    let flash_frames = video
        .as_chunks::<144>()
        .0
        .iter()
        .enumerate()
        .filter(|(_, f)| f.iter().map(|b| u32::from(*b)).sum::<u32>() / 144 > 128)
        .map(|(i, _)| i64::try_from(i).unwrap_or(i64::MAX))
        .collect::<Vec<_>>();
    let audio = run(&["-vn", "-f", "f32le", "-ac", "1", "-ar", "48000", "-"])?;
    let mut click_samples = Vec::new();
    let mut quiet_since = -100_000_i64;
    for (i, s) in audio.as_chunks::<4>().0.iter().enumerate() {
        let v = f32::from_le_bytes([s[0], s[1], s[2], s[3]]).abs();
        let i = i64::try_from(i).unwrap_or(i64::MAX);
        if v > 0.3 {
            // A click starts after at least 100 ms of silence (it is 4 ms long once a second).
            if i - quiet_since > 4_800 {
                click_samples.push(i);
            }
            quiet_since = i;
        }
    }
    let reference = SyncReference {
        flash_frames,
        click_samples,
    };
    if reference.flash_frames.is_empty()
        || reference.flash_frames.len() != reference.click_samples.len()
    {
        return Err(BenchError::Other(format!(
            "{}: found {} flashes and {} clicks; the sync clip is not what it should be",
            path.display(),
            reference.flash_frames.len(),
            reference.click_samples.len()
        )));
    }
    // The generating expression puts both on whole seconds. The click is found at its first
    // loud sample, which the sine (zero at t = 0) reaches a few samples after the second: 0.3
    // of full scale at 1 kHz is under 0.1 ms, far below the 1 ms the check allows.
    let skew = reference.worst_skew_ms(fps);
    if skew > 1.0 {
        return Err(BenchError::Other(format!(
            "{}: the flash and the click are up to {skew:.2} ms apart in the file itself",
            path.display()
        )));
    }
    Ok(reference)
}

/// The engine of a run: the full subsystems, a connection and the handle that reads the
/// transport.
pub struct Rig {
    engine: Option<Engine>,
    /// An in-process connection with the UI's access.
    pub conn: Connection,
    /// The transport's counters and state.
    pub handle: FullHandle,
    /// The setup it was started with.
    pub setup: Setup,
    /// Where it keeps its caches.
    pub scratch: PathBuf,
}

/// Registers `clip`'s file with the fake backend (smoke runs): a picture and a tone of its size
/// and length.
fn fake_media(fake: FakeBackend, path: &Path, clip: &Clip) -> Result<FakeBackend, BenchError> {
    std::fs::write(path, format!("fake media {}", clip.file_name()))
        .map_err(|e| BenchError::io("write", path, e))?;
    let d = ModelDuration::from_secs(i64::from(clip.secs))
        .map_err(|e| BenchError::Other(format!("clip length: {e}")))?;
    let rate =
        FrameRate::new(clip.fps, 1).map_err(|e| BenchError::Other(format!("clip rate: {e}")))?;
    Ok(fake.with_media(
        path,
        FakeMedia {
            video: Some(FakeVideo::lasting(clip.width, clip.height, rate, d)),
            audio: clip
                .has_audio()
                .then(|| FakeAudio::tone(SampleRate::HZ_48_000, 2, d)),
        },
    ))
}

/// The files of `clips` in `dir`: made with FFmpeg, or in smoke mode registered with `fake`.
/// `Ok(None)` when a real run has no FFmpeg.
pub fn prepare_clips(
    dir: &Path,
    clips: &[Clip],
    setup: Setup,
    fake: &mut FakeBackend,
) -> Result<Option<Vec<PathBuf>>, BenchError> {
    let mut paths = Vec::new();
    for clip in clips {
        if setup.smoke {
            std::fs::create_dir_all(dir).map_err(|e| BenchError::io("create", dir, e))?;
            let path = dir.join(clip.file_name());
            *fake = fake_media(fake.clone(), &path, clip)?;
            paths.push(path);
        } else {
            match make_clip(dir, clip)? {
                Some(path) => paths.push(path),
                None => return Ok(None),
            }
        }
    }
    Ok(Some(paths))
}

impl Rig {
    /// Starts the engine with previews of `preview` pixels. `fake`: the media backend of a
    /// smoke run (`None`: FFmpeg).
    pub fn start(
        scratch: &Path,
        roots: &[PathBuf],
        preview: (u32, u32),
        setup: Setup,
        fake: Option<FakeBackend>,
    ) -> Result<Rig, BenchError> {
        let cache = scratch.join("cache");
        let mut config = if let Some(fake) = fake {
            FullConfig {
                cache_dir: Some(cache),
                audio: AudioMode::FromEngine,
                ..FullConfig::default()
            }
            .with_media(Arc::new(fake))
        } else {
            FullConfig::native().with_cache_dir(cache)
        };
        config.headless_preview = preview;
        // The preview ring, as the app has it: frames are copied into shared memory at the
        // canvas size, which a headless engine (a null sink) would leave out of the figures.
        config.ring_size = preview;
        let full = FullSubsystems::new(config);
        let handle = full.handle();
        // The engine is started the way the app starts it (`Gui` mode) because the transport
        // commands that choose the preview's quality are the UI's alone. The credential is a
        // fresh token that never leaves this process.
        let ui = Token::generate().map_err(|e| BenchError::Other(format!("make a token: {e}")))?;
        let mut engine_config = EngineConfig::new(EngineMode::Gui);
        engine_config.ui_token = Some(ui);
        // The engine's log is left off so it costs nothing while something is timed;
        // `CUTWEAVE_BENCH_LOG=1` writes it to `<scratch>/logs` for finding out why a run
        // behaved as it did.
        engine_config.log = if std::env::var_os("CUTWEAVE_BENCH_LOG").is_some() {
            LogConfig::in_dir(scratch.join("logs"))
        } else {
            LogConfig::disabled()
        };
        engine_config.allowed_roots = roots.to_vec();
        engine_config.gpu = if setup.smoke {
            GpuConfig::Software
        } else {
            GpuConfig::Auto
        };
        // The null clock: no sound card, no dependence on what else is playing on the machine;
        // the device only when a probe times what the device adds (`--audio device`).
        engine_config.audio = if setup.device_audio {
            AudioConfig::Default
        } else {
            AudioConfig::Null
        };
        engine_config.subsystems = Some(Box::new(full));
        engine_config.port = Some(0);
        engine_config.api.run_dir = Some(scratch.join("run"));
        let engine = Engine::start(engine_config)
            .map_err(|e| BenchError::Other(format!("start the engine: {e}")))?;
        let conn = engine
            .handle()
            .connect(&Credential::Ui)
            .map_err(|e| BenchError::Other(format!("connect: {e}")))?;
        Ok(Rig {
            engine: Some(engine),
            conn,
            handle,
            setup,
            scratch: scratch.to_path_buf(),
        })
    }

    /// Calls `name` and returns its output.
    pub fn call(&self, name: &str, params: Value) -> Result<Value, BenchError> {
        self.conn
            .call(Call::new(name, params))
            .map(|r| r.output)
            .map_err(|e| BenchError::command(name, &e))
    }

    /// Waits for the GPU device to be open (it opens on its own thread and costs seconds, which
    /// no figure of a run should contain), then renders one small frame to warm the path up. A
    /// project has to be open for the frame; before that the wait alone is what happens.
    pub fn wait_for_device(&self) -> Result<(), BenchError> {
        let deadline = Instant::now() + Duration::from_secs(180);
        while !self.handle.gpu_settled() {
            if Instant::now() > deadline {
                return Err(BenchError::Other("the GPU never settled".into()));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // An engine without a project answers with an error, which is not a failure here.
        let _ = self.call("render.frame", json!({"t": 0, "max_size": 16}));
        Ok(())
    }

    /// The adapter and the hardware H.264 encoders, as `media.capabilities` reports them.
    #[must_use]
    pub fn machine_note(&self) -> String {
        // The adapter is known once the device has settled.
        let _ = self.wait_for_device();
        let Ok(caps) = self.call("media.capabilities", json!({})) else {
            return "capabilities unavailable".into();
        };
        let gpu = &caps["gpu"];
        let hw: Vec<&str> = caps["hw_encode"].as_array().map_or_else(Vec::new, |a| {
            a.iter()
                .filter_map(|e| e["implementation"].as_str())
                .collect()
        });
        let degraded = self.handle.degraded();
        let adapters: Vec<String> = cutweave_render::gpu::list_adapters()
            .iter()
            .map(|a| format!("{} [{}, {}]", a.name, a.backend, a.device_type))
            .collect();
        format!(
            "adapters present: {}; adapter {} ({}, {}), renders on {}{}; hardware encoders: {}",
            adapters.join("; "),
            gpu["name"].as_str().unwrap_or("none"),
            gpu["backend"].as_str().unwrap_or("-"),
            gpu["device_type"].as_str().unwrap_or("-"),
            if self.handle.has_gpu() {
                "the GPU"
            } else {
                "the CPU reference renderer (no GPU device)"
            },
            if degraded.is_empty() {
                String::new()
            } else {
                format!(" (engine.degraded: {degraded:?})")
            },
            if hw.is_empty() {
                "none".to_owned()
            } else {
                hw.join(", ")
            }
        )
    }

    /// What this run's engine actually ran on, for the result's `details.gpu` (WP-2J.04): the
    /// adapter `media.capabilities` reports once the device has settled (`null` when the engine
    /// renders on the CPU), what `CUTWEAVE_GPU` asked for, every adapter present, and whether the
    /// engine degraded. The label in `CUTWEAVE_BENCH_MACHINE` is only a label; this is the
    /// evidence `tools/bench-compare` checks it against.
    #[must_use]
    pub fn machine_record(&self) -> Value {
        let _ = self.wait_for_device();
        let caps = self
            .call("media.capabilities", json!({}))
            .unwrap_or(Value::Null);
        let hw: Vec<Value> = caps["hw_encode"].as_array().map_or_else(Vec::new, |a| {
            a.iter().map(|e| e["implementation"].clone()).collect()
        });
        let present: Vec<Value> = cutweave_render::gpu::list_adapters()
            .iter()
            .map(|a| {
                json!({
                    "name": a.name,
                    "backend": a.backend,
                    "device_type": a.device_type,
                    "driver": a.driver,
                })
            })
            .collect();
        let degraded: Vec<String> = self
            .handle
            .degraded()
            .iter()
            .map(|(subsystem, reason)| format!("{subsystem}: {reason}"))
            .collect();
        json!({
            "requested": std::env::var("CUTWEAVE_GPU").ok(),
            "adapter": caps["gpu"].clone(),
            "renders_on": if self.handle.has_gpu() { "gpu" } else { "cpu" },
            "degraded": degraded,
            "adapters_present": present,
            "hw_encoders": hw,
        })
    }

    /// Imports `paths` and waits for the analysis jobs (index, thumbnails, waveform), so none
    /// of that work runs while something is measured. Returns the media ids in order.
    pub fn import(&self, paths: &[PathBuf]) -> Result<Vec<Value>, BenchError> {
        let mut ids = Vec::new();
        for path in paths {
            let out = self.call("media.import", json!({"paths": [path.to_string_lossy()]}))?;
            if out["failed"] != json!([]) {
                return Err(BenchError::Other(format!(
                    "{} could not be imported: {}",
                    path.display(),
                    out["failed"]
                )));
            }
            for job in out["job_ids"].as_array().cloned().unwrap_or_default() {
                self.call("job.wait", json!({"job_id": job, "timeout_ms": 120_000}))?;
            }
            ids.push(out["media_ids"][0].clone());
        }
        Ok(ids)
    }

    /// Stops the engine.
    pub fn shutdown(mut self) {
        if let Some(engine) = self.engine.take() {
            engine.shutdown();
        }
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        if let Some(engine) = self.engine.take() {
            engine.shutdown();
        }
    }
}

/// A sequence and what a probe needs to address it.
#[derive(Clone, Debug)]
pub struct Built {
    /// The sequence id.
    pub sequence: Value,
    /// Items on the timeline, bottom layer first.
    pub items: Vec<Value>,
    /// Frames per second of the sequence.
    pub fps: u32,
    /// Sequence length in seconds.
    pub secs: u32,
}

/// Two keys on a property `secs` apart, back and forth, `n` times: the animation of a layer.
fn sweep(secs: u32, step: u32, a: &Value, b: &Value) -> Vec<Value> {
    let mut keys = Vec::new();
    let mut t = 0;
    let mut flip = false;
    while t <= secs {
        keys.push(json!({
            "t": i64::from(t) * SEC,
            "value": if flip { b } else { a },
            "easing": "ease_in_out",
        }));
        flip = !flip;
        t += step;
    }
    keys
}

/// How far video layer `n` of the playback scene swings from the canvas centre, in canvas
/// units (x of the width, y of the height): a 24th and a 30th of the canvas per layer.
#[must_use]
pub fn layer_swing(n: u32) -> (f64, f64) {
    let k = f64::from(n + 1);
    (k / 24.0, k / 30.0)
}

/// How far the caption swings sideways from the centre, in canvas widths.
pub const CAPTION_SWING: f64 = 1.0 / 8.0;
/// The caption's offset below the centre, in canvas heights.
pub const CAPTION_Y: f64 = 1.0 / 3.0;
// On the canvas: within half a canvas of the centre (issue #311).
const _: () = assert!(CAPTION_SWING > 0.0 && CAPTION_SWING < 0.5);
const _: () = assert!(CAPTION_Y > 0.0 && CAPTION_Y < 0.5);

/// The playback benchmark's project: three video layers of `secs` seconds with transform
/// animation, the top two blended with Screen and Multiply (the stand-ins for two effects until
/// the effects of P4 exist), and an animated caption on top. Layer 0 carries the sound.
pub fn build_layers(
    rig: &Rig,
    files: &[PathBuf],
    (width, height): (u32, u32),
    fps: u32,
    secs: u32,
) -> Result<Built, BenchError> {
    let new = rig.call(
        "project.new",
        json!({"name": "Playback",
               "format": {"width": width, "height": height,
                          "frame_rate": {"num": fps, "den": 1}}}),
    )?;
    let sequence = new["sequence"].clone();
    let media = rig.import(files)?;
    let tracks = [
        new["video_track"].clone(),
        rig.call("track.add", json!({"sequence": sequence, "kind": "video"}))?["track"].clone(),
        rig.call("track.add", json!({"sequence": sequence, "kind": "video"}))?["track"].clone(),
    ];
    let length = format!("{secs}s");
    let mut items = Vec::new();
    for (n, (track, media)) in tracks.iter().zip(&media).enumerate() {
        let command = if n == 0 {
            "timeline.insert"
        } else {
            "timeline.overwrite"
        };
        let out = rig.call(
            command,
            json!({"sequence": sequence, "track": track, "media": media, "at": 0,
                   "duration": length, "link": n == 0}),
        )?;
        items.push(out["clips"][0].clone());
    }
    // Layers 1 and 2 are the "effects": a blend mode each, at a opacity that keeps both visible.
    for (item, mode) in items[1..].iter().zip(["screen", "multiply"]) {
        rig.call(
            "item.set_props",
            json!({"item": item, "props": {"blend_mode": mode, "opacity": 0.8}, "auto_key": false}),
        )?;
    }
    // Every layer moves, scales and turns for the whole length, so the compositor has a new
    // transform to build on every frame. Positions are in canvas units (1.0 = the canvas width
    // or height, arch §4.2), so every layer stays on the canvas and is composited (#311: they
    // were given in pixels, which put them hundreds of canvases away, so the compositor culled
    // all three and only decoded them).
    for (n, item) in (0_u32..).zip(items.iter()) {
        let (swing, ys) = layer_swing(n);
        let keys = |prop: &str, a: Value, b: Value| {
            rig.call(
                "keyframe.set",
                json!({"item": item, "prop": prop, "keys": sweep(secs, 4 + n, &a, &b)}),
            )
        };
        keys(
            "transform.position",
            json!({"x": -swing, "y": -ys}),
            json!({"x": swing, "y": ys}),
        )?;
        keys(
            "transform.scale",
            json!({"x": 1.0, "y": 1.0}),
            json!({"x": 1.15, "y": 1.15}),
        )?;
        keys("transform.rotation", json!(-2.0), json!(2.0))?;
    }
    // The animated caption (the budget row says "animated captions").
    let text = rig.call(
        "text.add",
        json!({"text": "Cutweave playback benchmark", "at": 0, "duration": length,
               "style_name": "title"}),
    )?;
    let caption = text["item"].clone();
    rig.call(
        "keyframe.set",
        json!({"item": caption, "prop": "opacity",
               "keys": sweep(secs, 2, &json!(0.4), &json!(1.0))}),
    )?;
    rig.call(
        "keyframe.set",
        json!({"item": caption, "prop": "transform.position",
               "keys": sweep(secs, 3, &json!({"x": -CAPTION_SWING, "y": CAPTION_Y}),
                             &json!({"x": CAPTION_SWING, "y": CAPTION_Y}))}),
    )?;
    items.push(caption);
    Ok(Built {
        sequence,
        items,
        fps,
        secs,
    })
}

/// The 3-level nest of WP-2B.04's criterion (issue #299): a compound clip of a compound clip of
/// a compound clip, `secs` long. The innermost sequence holds two layers; each of the next two
/// levels packs the level below and one more layer, so the outer timeline plays one clip whose
/// pictures are rendered through three nested canvases. `files` are four sources.
pub fn build_nested(
    rig: &Rig,
    files: &[PathBuf],
    (width, height): (u32, u32),
    fps: u32,
    secs: u32,
) -> Result<Built, BenchError> {
    let new = rig.call(
        "project.new",
        json!({"name": "Nested",
               "format": {"width": width, "height": height,
                          "frame_rate": {"num": fps, "den": 1}}}),
    )?;
    let sequence = new["sequence"].clone();
    let media = rig.import(files)?;
    let main = new["video_track"].clone();
    let upper =
        rig.call("track.add", json!({"sequence": sequence, "kind": "video"}))?["track"].clone();
    let length = format!("{secs}s");
    let place = |track: &Value, media: &Value, command: &str| -> Result<Value, BenchError> {
        let out = rig.call(
            command,
            json!({"sequence": sequence, "track": track, "media": media, "at": 0,
                   "duration": length, "link": false}),
        )?;
        Ok(out["clips"][0].clone())
    };
    let a = place(&main, &media[0], "timeline.insert")?;
    let b = place(&upper, &media[1], "timeline.overwrite")?;
    let mut nest = rig.call(
        "compound.create",
        json!({"items": [a, b], "name": "Level 1"}),
    )?;
    let mut items = vec![nest["clips"][0].clone()];
    for (level, media) in [(2, &media[2]), (3, &media[3])] {
        // A compound clip lands on the topmost track it took clips from, so the next layer goes
        // on the lower one, which the compounding has just emptied.
        let layer = place(&main, media, "timeline.overwrite")?;
        nest = rig.call(
            "compound.create",
            json!({"items": [items[items.len() - 1], layer], "name": format!("Level {level}")}),
        )?;
        items.push(nest["clips"][0].clone());
    }
    Ok(Built {
        sequence,
        items,
        fps,
        secs,
    })
}

/// A sequence of one clip with its sound, `secs` long, the canvas of `size`: the scrub, sync
/// and export timelines.
pub fn build_single(
    rig: &Rig,
    file: &Path,
    (width, height): (u32, u32),
    fps: u32,
    secs: u32,
) -> Result<Built, BenchError> {
    let new = rig.call(
        "project.new",
        json!({"name": "Bench",
               "format": {"width": width, "height": height,
                          "frame_rate": {"num": fps, "den": 1}}}),
    )?;
    let media = rig.import(&[file.to_path_buf()])?;
    let out = rig.call(
        "timeline.insert",
        json!({"sequence": new["sequence"], "track": new["video_track"], "media": media[0],
               "at": 0, "duration": format!("{secs}s")}),
    )?;
    Ok(Built {
        sequence: new["sequence"].clone(),
        items: vec![out["clips"][0].clone()],
        fps,
        secs,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue #311: positions are in canvas units, so the scene's layers and caption must stay
    /// within half a canvas of the centre to be on screen (layers scale by at most 1.15).
    #[test]
    fn the_playback_scene_stays_on_the_canvas() {
        for n in 0..3 {
            let (x, y) = layer_swing(n);
            assert!(
                x > 0.0 && x <= 0.5 && y > 0.0 && y <= 0.5,
                "layer {n}: {x}, {y}"
            );
        }
        // The caption's offsets are checked where they are declared (`const` assertions).
    }
}
