// SPDX-License-Identifier: GPL-3.0-or-later
//! Issue #429: a title is drawn on a GUI engine's paused frame and in `render.frame` from an
//! attached agent, and not only while playing.
//!
//! The causes, all on the way from the font catalog to a still frame:
//!
//! - The system font scan runs in the background, and a build without the bundled set (fonts
//!   never fetched, a binary copied on its own) has **no font at all** until it publishes. A
//!   title laid out before then was culled and listed as offscreen.
//! - `render.frame` did not wait for the scan, so an agent attached right after a title was
//!   added saw the frame without it.
//! - The preview was never told when the scan published, so the paused frame on screen kept
//!   the picture without the title until something else drew it again.
//! - A paused frame was drawn in the atlas's `Preview` mode, which draws a glyph a frame after
//!   it is asked for: playback's next frame has it, but no frame follows a still.
//!
//! The test drives a real `Gui` engine (the software adapter, `FakeBackend` pictures) through
//! the same commands the app and an agent send, with the process's font catalog held in the
//! state of a build without the bundled set during its first moments: empty, its scan running.
//! The engine's preview ring cannot be read from here, so a test-only [`Tap`] keeps a copy of
//! the last frame the preview delivered to it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration as StdDuration, Instant};

use cutweave_api::{Credential, Token};
use cutweave_media::testing::{FakeBackend, FakeMedia, FakeVideo};
use cutweave_model::{Duration, FrameRate};
use cutweave_playback::shm::{FrameLayout, PreviewConfig};
use cutweave_playback::transport::{FrameInfo, FrameSink, SinkError};
use cutweave_render::Scale;
use cutweave_text::fonts::FontSource;
use cutweave_text::fonts::scan::{FontCatalog, ScanReport};
use serde_json::{Value, json};

use crate::{
    AudioConfig, AudioMode, Call, Connection, Engine, EngineConfig, EngineMode, FullConfig,
    FullSubsystems, GpuConfig, LogConfig,
};

/// The last frame the preview delivered: what it was and its pixels, RGBA8, rows packed.
#[derive(Clone)]
pub(crate) struct Tapped {
    pub(crate) info: FrameInfo,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

/// A sink that hands every frame on and keeps a copy of the last one (tests only).
pub(crate) struct Tap<S> {
    sink: S,
    last: Arc<Mutex<Option<Tapped>>>,
}

impl<S> Tap<S> {
    pub(crate) fn new(sink: S, last: Arc<Mutex<Option<Tapped>>>) -> Tap<S> {
        Tap { sink, last }
    }
}

impl<S: FrameSink> FrameSink for Tap<S> {
    fn preview(&self) -> PreviewConfig {
        self.sink.preview()
    }

    fn layout(&self, scale: Scale) -> Result<FrameLayout, SinkError> {
        self.sink.layout(scale)
    }

    fn deliver(
        &mut self,
        info: &FrameInfo,
        layout: &FrameLayout,
        pixels: &[u8],
    ) -> Result<u64, SinkError> {
        let (w, h) = (layout.width(), layout.height());
        let plane = layout.planes()[0];
        let row = w as usize * 4;
        let mut rgba = Vec::with_capacity(row * h as usize);
        for y in 0..h as usize {
            let start = plane.offset + y * plane.stride as usize;
            rgba.extend_from_slice(&pixels[start..start + row]);
        }
        *super::lock(&self.last) = Some(Tapped {
            info: *info,
            width: w,
            height: h,
            rgba,
        });
        self.sink.deliver(info, layout, pixels)
    }

    fn add_dropped(&mut self, frames: u64) {
        self.sink.add_dropped(frames);
    }

    fn heartbeat(&mut self) {
        self.sink.heartbeat();
    }

    fn configure(&mut self, preview: PreviewConfig) -> Result<(), SinkError> {
        self.sink.configure(preview)
    }
}

const BEBAS: &[u8] = include_bytes!("../../../cutweave-text/tests/fonts/BebasNeue-Regular.ttf");
const WAIT: StdDuration = StdDuration::from_secs(60);

fn call(conn: &Connection, name: &str, params: Value) -> Value {
    conn.call(Call::new(name, params))
        .map_or_else(|e| panic!("{name}: {e:?}"), |r| r.output)
}

fn eventually<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(v) = f() {
            return v;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(StdDuration::from_millis(5));
    }
}

/// Pixels of two same-sized RGBA images that differ by more than 24 in some channel.
fn differing(a: &[u8], b: &[u8]) -> usize {
    assert_eq!(a.len(), b.len());
    a.as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(p, q)| (0..3).any(|i| p[i].abs_diff(q[i]) > 24))
        .count()
}

fn unbase64(s: &str) -> Vec<u8> {
    let val = |c: u8| -> u32 {
        match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a') + 26,
            b'0'..=b'9' => u32::from(c - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => panic!("not base64: {c}"),
        }
    };
    let mut out = Vec::new();
    for chunk in s.as_bytes().chunks(4) {
        let pad = chunk.iter().rev().take_while(|&&c| c == b'=').count();
        let mut n = 0u32;
        for &c in &chunk[..4 - pad] {
            n = (n << 6) | val(c);
        }
        n <<= 6 * u32::try_from(pad).unwrap();
        out.extend_from_slice(&n.to_be_bytes()[1..4 - pad]);
    }
    out
}

/// `render.frame`'s PNG as RGBA8.
fn png_rgba(frame: &Value) -> (u32, u32, Vec<u8>) {
    let bytes = unbase64(frame["data"].as_str().unwrap());
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes))
        .read_info()
        .unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut buf).unwrap();
    let data = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        png::ColorType::Rgb => buf[..info.buffer_size()]
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        other => panic!("unexpected PNG colour type {other:?}"),
    };
    (info.width, info.height, data)
}

/// A folder of this test's own, removed afterwards.
struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_gui_engines_paused_frame_and_render_frame_draw_a_title_added_before_the_fonts_are_scanned() {
    // The process's font catalog as a build without the bundled set has it in its first
    // moments: no font yet, the system scan running. It publishes when the test lets it.
    let catalog = FontCatalog::new(None, None);
    let (release, held) = mpsc::channel::<()>();
    let _scan = catalog.scan_with(move |db| {
        let _ = held.recv();
        db.add_data(BEBAS.to_vec(), FontSource::System)
            .expect("the test font");
        ScanReport::default()
    });
    assert!(
        cutweave_ops::font::install_catalog(Arc::clone(&catalog)),
        "the process's font catalog was made before this test: run it in a process of its own \
         (cargo nextest does)"
    );

    let dir = Dir(std::env::temp_dir().join(format!("cw-text-paused-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    let clip = dir.0.join("clip.mp4");
    std::fs::write(&clip, b"fake media").unwrap();
    let media = FakeMedia {
        video: Some(FakeVideo::lasting(
            320,
            180,
            FrameRate::FPS_30,
            Duration::from_secs(8).unwrap(),
        )),
        audio: None,
    };
    let full = FullSubsystems::new(
        FullConfig {
            cache_dir: Some(dir.0.join("cache")),
            audio: AudioMode::FromEngine,
            ..FullConfig::default()
        }
        .with_media(Arc::new(FakeBackend::new().with_media(&clip, media))),
    );
    let handle = full.handle();
    let mut config = EngineConfig::new(EngineMode::Gui);
    config.log = LogConfig::disabled();
    config.allowed_roots = vec![dir.0.clone()];
    config.gpu = GpuConfig::Software;
    config.audio = AudioConfig::Null;
    config.subsystems = Some(Box::new(full));
    config.port = Some(0);
    config.api.run_dir = Some(dir.0.join("run"));
    config.ui_token = Some(Token::parse(&"u".repeat(48)).unwrap());
    let engine = Engine::start(config).unwrap();
    let ui = engine.handle().connect(&Credential::Ui).unwrap();
    let agent = engine
        .handle()
        .connect(&Credential::Agent("mcp".into()))
        .unwrap();
    eventually("the GPU", || handle.gpu_settled().then_some(()));
    call(
        &ui,
        "view.set_preview_size",
        json!({ "width": 640, "height": 360 }),
    );

    // The person's clip, and the agent's title over it (as the site recording made them).
    let project = call(&agent, "project.new", json!({ "name": "Titles" }));
    let imported = call(
        &agent,
        "media.import",
        json!({ "paths": [clip.to_string_lossy()] }),
    );
    call(
        &agent,
        "timeline.insert",
        json!({
            "sequence": project["sequence"], "track": project["video_track"],
            "media": imported["media_ids"][0], "at": 0,
        }),
    );
    let title = call(
        &agent,
        "text.add",
        json!({ "text": "EDITED LIVE", "at": "0.5s", "duration": "6s", "style_name": "title" }),
    );
    // Paused at 2.5 s (frame 75 of 30 fps), under the title.
    call(&ui, "view.seek", json!({ "t": "2.5s" }));
    let rev = engine.handle().snapshot().unwrap().rev.0;
    let still = |what: &str| {
        eventually(what, || {
            handle.last_preview().filter(|f| {
                f.info.frame == 75 && f.info.rev >= rev && f.info.quality.scale == Scale::Full
            })
        })
    };
    let without = still("the paused frame while the fonts are scanned");
    assert_eq!((without.width, without.height), (640, 360));

    // An attached agent's frame waits for the scan instead of leaving the title out.
    let (sent, answer) = mpsc::channel();
    let asking = std::thread::spawn(move || {
        let frame = call(
            &agent,
            "render.frame",
            json!({ "t": "2.5s", "max_size": 640, "format": "png" }),
        );
        let _ = sent.send(frame);
        agent
    });
    assert!(
        answer.recv_timeout(StdDuration::from_millis(500)).is_err(),
        "render.frame answered before the font scan published"
    );
    release.send(()).unwrap();
    let frame = answer.recv_timeout(WAIT).expect("render.frame");
    let agent = asking.join().unwrap();
    assert!(
        frame["items_visible"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["item"] == title["item"]),
        "the title is not listed as visible: {frame}"
    );
    let (w, h, pixels) = png_rgba(&frame);
    assert_eq!((w, h), (640, 360));
    let drawn = differing(&pixels, &without.rgba);
    assert!(
        drawn > 1_000,
        "render.frame differs from the frame without the title in {drawn} pixels"
    );

    // The paused frame is drawn again once the scan publishes, with the title, every glyph of
    // it: a still waits for its glyphs.
    let with = eventually("the paused frame with the title", || {
        handle
            .last_preview()
            .filter(|f| f.info.frame == 75 && differing(&f.rgba, &without.rgba) > 1_000)
    });
    assert_eq!(
        differing(&with.rgba, &pixels),
        0,
        "the paused frame is not render.frame's picture"
    );

    // A second title added while paused, in glyphs the atlas has never drawn, is on the very
    // next paused frame.
    call(
        &agent,
        "text.add",
        json!({ "text": "QJXZ 2026", "at": "2s", "duration": "2s", "style_name": "subtitle",
                "position": { "x": 0.0, "y": 0.35 } }),
    );
    let rev = engine.handle().snapshot().unwrap().rev.0;
    let second = eventually("the paused frame after the second title", || {
        handle
            .last_preview()
            .filter(|f| f.info.frame == 75 && f.info.rev >= rev)
    });
    let lower = |rgba: &[u8]| rgba[rgba.len() * 3 / 4..].to_vec();
    let added = differing(&lower(&second.rgba), &lower(&with.rgba));
    assert!(
        added > 300,
        "the second title changed {added} pixels of the paused frame's lower quarter"
    );

    drop((ui, agent));
    engine.shutdown();
}
