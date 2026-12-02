// SPDX-License-Identifier: GPL-3.0-or-later
//! Script (b): a 9:16 short. A new vertical sequence, a manual reframe of a 16:9 clip (a static
//! scale and an animated pan), music with fades, and the YouTube Shorts export, from corpus media,
//! over MCP only.
//!
//! Listed tools used: `sequence_create`, `media_import`, `job_wait`, `timeline_insert`,
//! `item_set_props`, `keyframe_set`, `audio_set`, `edit_checkpoint`, `edit_restore`,
//! `timeline_get`, `render_frame`, `export_start`. Reached through the generic tools:
//! `cutweave_execute` for `project.new` and `project.save_as`; `cutweave_query` for `job.wait_all`
//! (the import's analysis, ADR-0056), `item.get`, `keyframe.eval`, `render.contact_sheet` and
//! `edit.history`.

use std::path::Path;
use std::time::Duration;

use serde_json::json;

use crate::agent::{Agent, SEC};
use crate::{Env, Outcome, frame_signature, normalize_ids};

pub const PROJECT: &str = "Short";
/// The picture (1080p60, 16:9, with sound) and the music (a 48 kHz WAV), corpus file names.
pub const FILES: [&str; 2] = ["h264_1080p60.mp4", "audio_48000.wav"];
/// The finished length of the short, in seconds.
pub const LENGTH_SECS: f64 = 5.0;
/// The tool-call budget (the efficiency guard of the issue).
pub const MAX_CALLS: usize = 30;
/// The scale that fills a 1080x1920 canvas with a 1920x1080 picture: `1.0` is aspect-fit
/// (1080 wide, 607.5 high), so the height needs 1920 / 607.5.
pub const FILL_SCALE: f64 = 1920.0 / 607.5;
/// The pan, in canvas units (1.0 is a canvas width): the picture is 3.16 canvas widths wide, so
/// its centre can sit 1.08 from the canvas centre before an edge shows; it starts this far right
/// of centre (we see its left side) and ends as far left.
pub const PAN: f64 = 0.9;
/// The last frame of the 5 s clip (the end of an item is outside it).
const LAST_FRAME: &str = "f:149";

pub async fn run(env: &Env, work: &Path, seed: u32) -> Outcome {
    let media_dir = work.join("media");
    let cache = work.join("cache");
    std::fs::create_dir_all(&media_dir).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    let paths: Vec<String> = FILES
        .iter()
        .map(|n| env.stage(n, &media_dir).to_string_lossy().into_owned())
        .collect();

    let agent = Agent::start(seed, work, &cache).await;
    let mut frames: Vec<(String, crate::golden::Signature)> = Vec::new();
    let mut jpegs = Vec::new();

    // 1. A project, a new 9:16 sequence for the short, the two files and their analysis.
    agent
        .execute(&[("project.new", json!({ "name": PROJECT }))])
        .await;
    let short = agent
        .call(
            "sequence_create",
            json!({ "name": "Short", "preset": "9:16", "main_magnetic": true }),
        )
        .await;
    let sequence = short["sequence"].clone();
    let imported = agent.call("media_import", json!({ "paths": paths })).await;
    let media = imported["media_ids"].as_array().unwrap().clone();
    assert_eq!(media.len(), 2, "{imported}");
    let analysed = agent
        .wait_all(&imported["job_ids"], Duration::from_mins(5))
        .await;
    assert_eq!(
        analysed["succeeded"], analysed["total"],
        "analysis: {analysed}"
    );
    // 2. The picture on V1 (the tracks come with the new sequence) (its own sound left out), the music on A1, both 5 s.
    let video = agent
        .call(
            "timeline_insert",
            json!({ "sequence": sequence, "track": short["video_track"], "media": media[0],
                    "at": 0, "duration": "5s", "link": false }),
        )
        .await["clips"][0]
        .clone();
    let music = agent
        .call(
            "timeline_insert",
            json!({ "sequence": sequence, "track": short["audio_track"], "media": media[1],
                    "at": 0, "duration": "5s" }),
        )
        .await["clips"][0]
        .clone();

    // 3. Checkpoint; a bad reframe (scaled to a speck); restore: the clip is as it was.
    agent
        .call("edit_checkpoint", json!({ "name": "before-reframe" }))
        .await;
    agent
        .call(
            "item_set_props",
            json!({ "item": video, "props": { "transform": { "scale": { "x": 0.1, "y": 0.1 } } } }),
        )
        .await;
    let bad = agent
        .query("item.get", json!({ "item": video }))
        .await
        .structured;
    assert_eq!(bad["visual"]["transform"]["scale"]["x"], 0.1, "{bad}");
    agent
        .call("edit_restore", json!({ "checkpoint": "before-reframe" }))
        .await;
    let restored = agent
        .query("item.get", json!({ "item": video }))
        .await
        .structured;
    assert_eq!(
        restored["visual"]["transform"]["scale"]["x"], 1.0,
        "edit_restore must bring the clip back: {restored}"
    );

    // 4. The manual reframe: fill the height, then pan across the picture (position is in
    //    canvas units: 1.0 is a canvas width).
    agent
        .call(
            "item_set_props",
            json!({ "item": video, "props": { "transform": { "scale": { "x": FILL_SCALE, "y": FILL_SCALE } } } }),
        )
        .await;
    agent
        .call(
            "keyframe_set",
            json!({ "item": video, "prop": "transform.position", "keys": [
                { "at": "0s", "value": { "x": PAN, "y": 0 }, "easing": "linear" },
                { "at": LAST_FRAME, "value": { "x": -PAN, "y": 0 } } ] }),
        )
        .await;
    let sampled = agent
        .query(
            "keyframe.eval",
            json!({ "item": video, "prop": "transform.position", "from": "0s", "to": LAST_FRAME, "samples": 3 }),
        )
        .await
        .structured;
    let xs: Vec<f64> = sampled["samples"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["value"]["x"].as_f64().unwrap())
        .collect();
    assert_eq!(xs.len(), 3, "{sampled}");
    assert!(
        (xs[0] - PAN).abs() < 1e-9 && (xs[2] + PAN).abs() < 1e-9,
        "{xs:?}"
    );
    assert!(
        xs[1].abs() < 1e-6,
        "the pan crosses the middle halfway: {xs:?}"
    );
    let reframed = agent
        .query("item.get", json!({ "item": video }))
        .await
        .structured;
    assert_eq!(
        reframed["visual"]["transform"]["scale"]["y"]
            .as_f64()
            .unwrap(),
        FILL_SCALE,
        "{reframed}"
    );

    // 5. Music: fades and level.
    let faded = agent
        .call(
            "audio_set",
            json!({ "item": music, "set": { "kind": "fade", "in": "0.5s", "out": "1s" } }),
        )
        .await;
    assert_eq!(faded["fade_in"]["duration"], SEC / 2, "{faded}");
    assert_eq!(faded["fade_out"]["duration"], SEC, "{faded}");
    agent
        .call(
            "audio_set",
            json!({ "item": music, "set": { "kind": "volume", "db": -6 } }),
        )
        .await;
    let heard = agent
        .query("item.get", json!({ "item": music }))
        .await
        .structured;
    assert_eq!(heard["audio"]["gain"], -6.0, "{heard}");
    assert_eq!(heard["audio"]["fade_in"]["duration"], SEC / 2, "{heard}");

    // 6. Look: the contact sheet (one image, a size that tracks 9:16, three cells with the
    //    picture in them) and three frames against the goldens.
    let sheet = agent
        .query(
            "render.contact_sheet",
            json!({ "sequence": sequence, "count": 4 }),
        )
        .await;
    assert_eq!(sheet.images.len(), 1);
    assert_eq!(
        sheet.structured["bytes"].as_u64().unwrap() as usize,
        sheet.images[0].len()
    );
    assert!(
        (5_000..=400_000).contains(&sheet.images[0].len()),
        "contact sheet of {} bytes",
        sheet.images[0].len()
    );
    for cell in sheet.structured["frames"].as_array().unwrap() {
        assert_eq!(cell["items_visible"][0]["item"], video, "{cell}");
    }
    for (label, t) in [("start", "0s"), ("middle", "2.5s"), ("end", LAST_FRAME)] {
        let frame = agent
            .call_full(
                "render_frame",
                json!({ "sequence": sequence, "t": t, "max_size": 192 }),
            )
            .await;
        assert_eq!(frame.structured["items_visible"][0]["item"], video, "{t}");
        frames.push((label.to_owned(), frame_signature(&frame.images[0])));
        jpegs.push((label.to_owned(), frame.images[0].clone()));
    }
    assert_ne!(frames[0].1, frames[2].1, "the pan must move the picture");

    // 7. The final state, then save and export the YouTube Shorts preset.
    let timeline = agent
        .call("timeline_get", json!({ "sequence": sequence, "depth": 2 }))
        .await;
    let project_dir = work.join(PROJECT);
    agent
        .execute(&[("project.save_as", json!({ "path": project_dir }))])
        .await;
    let export = project_dir.join(format!("{PROJECT}.mp4"));
    let started = agent
        .call(
            "export_start",
            json!({ "path": export, "sequence": sequence, "preset": "youtube-shorts", "hw": "off" }),
        )
        .await;
    assert_eq!(
        (&started["width"], &started["height"]),
        (&json!(1080), &json!(1920))
    );
    assert_eq!(started["frames"], 5 * 30, "{started}");
    let done = agent
        .wait_job(&started["job_id"], Duration::from_mins(15))
        .await;
    assert_eq!(done["state"], "succeeded", "export: {done}");

    let adapter = crate::plain(&agent.observe("media.capabilities", json!({})).await["gpu"]);
    let calls = agent.calls();
    let (tools_list_bytes, tools_listed) = (agent.tools_list_bytes, agent.tools_listed.clone());
    let (code, stderr) = agent.close().await;
    assert_eq!(code, Some(0), "{stderr}");
    let probe = env.probe(&export);
    Outcome {
        calls,
        tools_list_bytes,
        tools_listed,
        timeline: normalize_ids(&timeline, &mut std::collections::HashMap::new()),
        parity: json!({ "timeline": timeline, "items": [reframed, heard] }),
        raw_timeline: timeline,
        frames,
        jpegs,
        adapter,
        export,
        probe,
    }
}
