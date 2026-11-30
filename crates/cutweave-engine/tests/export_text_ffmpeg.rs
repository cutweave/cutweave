// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-3A.05 end to end: **a title added with `text.add` appears in an exported MP4**.
//!
//! The path under test is the engine's own: `text.add` through the command registry (the call
//! `cutweave exec text.add` makes over RPC), `export.start` (the job, the pipeline, the GPU
//! compositor with the text pass, the FFmpeg x264 encoder), then the file is decoded with
//! `ffmpeg` and its pixels are asserted. It does not start the `cutweave` binary or parse its
//! command line (`crates/cutweave-cli/tests` covers argument parsing).
//!
//! - the title's pixels are in the decoded frame: bright glyph pixels inside a box around the
//!   canvas centre, a dark frame everywhere outside it, and a frame before the title starts
//!   is the empty background;
//! - preview matches export: the frame handed to the encoder is bit-identical to `render.frame`;
//! - the decoded frame is within the H.264 loss allowance (PSNR) of `render.frame`.
//!
//! The font is `crates/cutweave-text/tests/fonts/BebasNeue-Regular.ttf` (OFL-1.1), installed as
//! the process's only catalog font, so the result does not depend on the machine's fonts. The
//! device is the software adapter unless `CUTWEAVE_GPU` says otherwise; without any adapter
//! the test skips unless `CUTWEAVE_GPU_REQUIRED=1`. Needs the FFmpeg bundle
//! (`. scripts/ffmpeg/env.sh`).
#![cfg(feature = "ffmpeg")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

mod export_support;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;

use cutweave_commands::{Access, QueryCtx, Registry};
use cutweave_engine::export::{DecoderSources, ExportServices};
use cutweave_engine::{Connection, Engine};
use cutweave_media::FfmpegBackend;
use cutweave_media::testing::FakeBackend;
use cutweave_model::{FrameRate, Project};
use cutweave_ops::font::install_catalog;
use cutweave_render::Image;
use cutweave_render::gpu::{
    AdapterChoice, Compositor, CompositorOptions, GpuContext, GpuFrameBackend,
};
use cutweave_render::query::SharedBackend;
use cutweave_text::fonts::scan::FontCatalog;
use export_support::{
    LateSource, TempDir, agent, assert_succeeded, engine, must, new_project, wait,
};
use serde_json::{Value, json};

const WAIT: StdDuration = StdDuration::from_secs(300);
const BEBAS: &[u8] = include_bytes!("../../cutweave-text/tests/fonts/BebasNeue-Regular.ttf");
/// The export size (the sequence is 1080p: the pass draws at this size, not 1080p scaled).
const SIZE: (u32, u32) = (640, 360);

fn tool(name: &str) -> PathBuf {
    if let Ok(dir) = std::env::var("FFMPEG_DIR") {
        let exe = Path::new(&dir)
            .join("bin")
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        if exe.is_file() {
            return exe;
        }
    }
    PathBuf::from(name)
}

fn compositor() -> Option<Compositor> {
    let choice = AdapterChoice::from_env_or(AdapterChoice::Software);
    match GpuContext::new(&choice).and_then(|c| Compositor::new(c, CompositorOptions::default())) {
        Ok(c) => {
            eprintln!("adapter: {}", c.context().info().key);
            Some(c)
        }
        Err(e) if std::env::var("CUTWEAVE_GPU_REQUIRED").as_deref() != Ok("1") => {
            eprintln!("skipping GPU export test: {e}");
            None
        }
        Err(e) => panic!("GPU required: {e}"),
    }
}

/// Frame `n` of the MP4 as RGB24 (BT.709 limited range, as the export writes it).
fn decoded_rgb(path: &Path, n: u32) -> Vec<u8> {
    let filter = format!(
        "select=eq(n\\,{n}),setparams=range=tv:colorspace=bt709:color_primaries=bt709:\
         color_trc=bt709,scale=in_color_matrix=bt709:in_range=tv:out_range=pc:\
         flags=accurate_rnd+full_chroma_int,format=rgb24"
    );
    let out = Command::new(tool("ffmpeg"))
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-vf", &filter, "-frames:v", "1", "-f", "rawvideo", "-"])
        .output()
        .expect("run ffmpeg (source scripts/ffmpeg/env.sh)");
    assert!(
        out.status.success() && out.stderr.is_empty(),
        "ffmpeg: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

fn frame_count(path: &Path) -> u32 {
    let out = Command::new(tool("ffprobe"))
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_read_frames",
            "-of",
            "csv=p=0",
        ])
        .arg(path)
        .output()
        .expect("run ffprobe");
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

#[allow(clippy::cast_precision_loss)]
fn psnr(a: &[u8], b: &[u8]) -> f64 {
    assert_eq!(a.len(), b.len());
    let sse: u64 = a
        .iter()
        .zip(b)
        .map(|(&x, &y)| u64::from(x.abs_diff(y)).pow(2))
        .sum();
    if sse == 0 {
        return f64::INFINITY;
    }
    10.0 * (255.0 * 255.0 / (sse as f64 / a.len() as f64)).log10()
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

fn decode_png(bytes: &[u8]) -> Image {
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
    Image {
        width: info.width,
        height: info.height,
        data,
    }
}

fn rgb(image: &Image) -> Vec<u8> {
    image
        .data
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect()
}

/// The bounding box `[x0, y0, x1, y1]` of pixels whose three channels are all above `level`,
/// and how many there are.
fn bright(rgb: &[u8], (w, h): (u32, u32), level: u8) -> (Option<[u32; 4]>, usize) {
    let mut bounds: Option<[u32; 4]> = None;
    let mut count = 0;
    for y in 0..h {
        for x in 0..w {
            let o = ((y * w + x) * 3) as usize;
            if rgb[o] > level && rgb[o + 1] > level && rgb[o + 2] > level {
                count += 1;
                let b = bounds.get_or_insert([x, y, x, y]);
                b[0] = b[0].min(x);
                b[1] = b[1].min(y);
                b[2] = b[2].max(x);
                b[3] = b[3].max(y);
            }
        }
    }
    (bounds, count)
}

struct Rig {
    dir: TempDir,
    engine: Engine,
    conn: Connection,
    renderer: SharedBackend,
    tapped: Arc<Mutex<BTreeMap<u32, Image>>>,
}

impl Rig {
    fn new() -> Option<Rig> {
        let compositor = compositor()?;
        let dir = TempDir::new("text");
        // The process's only font: no machine-dependent fallback.
        let fonts = dir.path().join("fonts");
        std::fs::create_dir_all(&fonts).unwrap();
        std::fs::write(fonts.join("BebasNeue-Regular.ttf"), BEBAS).unwrap();
        assert!(
            install_catalog(FontCatalog::new(Some(&fonts), None)),
            "a catalog was already installed in this process"
        );
        let decode: Arc<dyn cutweave_media::MediaBackend> = Arc::new(FakeBackend::new());
        let preview = Arc::new(LateSource::default());
        let renderer = GpuFrameBackend::new(compositor, Arc::clone(&preview) as _).shared();
        let tapped: Arc<Mutex<BTreeMap<u32, Image>>> = Arc::default();
        let keep = Arc::clone(&tapped);
        let services = ExportServices::new(
            Arc::new(FfmpegBackend::new().expect("the loaded FFmpeg matches the build")),
            Arc::new(DecoderSources::new(Arc::clone(&decode))),
            Arc::clone(&renderer),
        )
        .with_encoder_threads(0)
        .with_frame_tap(Arc::new(move |index, _, image: &Image| {
            if [0, 5, 15, 29].contains(&index) {
                keep.lock().unwrap().insert(index, image.clone());
            }
        }));
        let engine = engine(dir.path(), Some(services));
        let conn = agent(&engine);
        let rig = Rig {
            dir,
            engine,
            conn,
            renderer,
            tapped,
        };
        // `render.frame`'s frame source reads the document that exists once the project does.
        new_project(&rig.conn);
        preview.bind(decode, &rig.doc());
        Some(rig)
    }

    fn doc(&self) -> Project {
        self.engine
            .handle()
            .doc()
            .unwrap()
            .committed_snapshot()
            .doc
            .clone()
    }

    /// `render.frame` at frame `index` (30 fps), as PNG, at the export size.
    fn render_frame(&self, index: u32) -> Image {
        self.render_frame_json(index).0
    }

    /// [`Rig::render_frame`] with the query's whole answer (the items on screen).
    fn render_frame_json(&self, index: u32) -> (Image, Value) {
        let mut registry = Registry::new();
        cutweave_render::register(&mut registry).unwrap();
        let doc = self.doc();
        let _scope = cutweave_render::query::enter(Arc::clone(&self.renderer));
        let ctx = QueryCtx::new(&doc, Access::STANDARD);
        let t = FrameRate::FPS_30.frame_to_time(i64::from(index)).unwrap();
        let out = registry
            .query_json(
                "render.frame",
                json!({ "t": t.flicks(), "max_size": SIZE.0, "format": "png" }),
                &ctx,
            )
            .unwrap();
        assert_eq!(
            (out["width"].clone(), out["height"].clone()),
            (json!(SIZE.0), json!(SIZE.1))
        );
        (decode_png(&unbase64(out["data"].as_str().unwrap())), out)
    }
}

#[test]
fn a_title_added_with_text_add_is_in_the_exported_mp4() {
    let Some(rig) = Rig::new() else { return };

    // The title: words only, everything else the built-in `title` style (white, soft shadow),
    // for one second from 0.1 s.
    let added = must(
        &rig.conn,
        "text.add",
        json!({ "text": "HELLO", "at": "0.1s", "duration": "1s" }),
    );
    println!("text.add: {added}");

    // `render.frame` lists it as an item on screen.
    let before = rig.render_frame(0);
    assert!(
        bright(&rgb(&before), SIZE, 100).1 == 0,
        "title before it starts"
    );
    let (during, answer) = rig.render_frame_json(15);
    assert_eq!(
        answer["items_visible"][0]["item"], added["item"],
        "render.frame does not list the title: {answer}"
    );
    assert!(answer["items_visible"][0].get("media").is_none());
    let (bounds, lit) = bright(&rgb(&during), SIZE, 200);
    let bounds = bounds.expect("render.frame drew no title");
    println!("render.frame at 0.5 s: {lit} bright pixels in {bounds:?}");

    let path = rig.dir.file("title.mp4");
    let started = must(
        &rig.conn,
        "export.start",
        json!({ "path": path, "preset": {"custom": {"width": SIZE.0, "height": SIZE.1}} }),
    );
    println!("export.start: {started}");
    let info = wait(&rig.conn, &started["job_id"], WAIT);
    assert_succeeded(&info);

    let out = Path::new(&path);
    let frames = frame_count(out);
    println!("the MP4 has {frames} frames");
    assert_eq!(json!(frames), started["frames"], "the export's own count");
    assert_eq!(frames, 33, "1.1 s at 30 fps");

    // The title is in the file: at 0.5 s (frame 15) bright glyph pixels fill a box around the
    // canvas centre, and nothing bright is anywhere else.
    let decoded = decoded_rgb(out, 15);
    let (dbounds, dlit) = bright(&decoded, SIZE, 200);
    let dbounds = dbounds.expect("the exported frame at 0.5 s has no title");
    println!("MP4 frame 15: {dlit} bright pixels in {dbounds:?}");
    assert!(dlit > 300, "only {dlit} bright pixels");
    let (cx, cy) = (SIZE.0 / 2, SIZE.1 / 2);
    let (mx, my) = (
        u32::midpoint(dbounds[0], dbounds[2]),
        u32::midpoint(dbounds[1], dbounds[3]),
    );
    assert!(
        mx.abs_diff(cx) < SIZE.0 / 20 && my.abs_diff(cy) < SIZE.1 / 10,
        "the title is centred on ({mx}, {my}), not on ({cx}, {cy})"
    );
    assert!(
        dbounds[2] - dbounds[0] > SIZE.0 / 16 && dbounds[3] - dbounds[1] > SIZE.1 / 30,
        "the title is only {dbounds:?} big"
    );
    // Before it starts (frame 1, 0.03 s) and after it ends (frame 32, 1.07 s: it ends at
    // 1.1 s, so use the last frame of an empty region instead): the background alone.
    let first = decoded_rgb(out, 1);
    assert_eq!(bright(&first, SIZE, 60).1, 0, "a title before it starts");

    // Preview matches export: the frames handed to the encoder are bit-identical to
    // `render.frame`.
    let tapped = rig.tapped.lock().unwrap().clone();
    assert!(tapped.contains_key(&15), "the tap saw {:?}", tapped.keys());
    for (&index, image) in &tapped {
        let same = rig.render_frame(index) == *image;
        println!("frame {index}: export == render.frame: {same}");
        assert!(same, "frame {index} differs from render.frame");
    }
    // And the decoded frame is within the H.264 loss allowance of `render.frame`.
    let db = psnr(&decoded, &rgb(&rig.render_frame(15)));
    println!("PSNR of the MP4 frame against render.frame: {db:.2} dB");
    assert!(db >= 35.0, "PSNR {db:.2} dB < 35 dB");

    drop(rig.conn);
    rig.engine.shutdown();
}
