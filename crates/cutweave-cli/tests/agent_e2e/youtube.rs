// SPDX-License-Identifier: GPL-3.0-or-later
//! Script (a): a YouTube edit. A rough cut of the Sintel trailer with a B-roll insert, the mix
//! normalized to the social loudness target, and a 1080p export, from corpus media, over MCP only.
//!
//! Listed tools used: `media_import`, `job_wait`, `timeline_insert`, `clip_split`, `item_delete`,
//! `clip_trim`, `track_add`, `item_set_props`, `edit_checkpoint`, `edit_restore`, `timeline_get`,
//! `render_frame`, `export_start`. Reached through the generic tools (they are not listed
//! tools): `cutweave_execute` for `project.new`, `audio.normalize` and `project.save_as`;
//! `cutweave_query` for `job.wait_all` (the import's analysis, ADR-0056), `render.contact_sheet`,
//! `audio.get_levels`, `item.get` and `edit.history`.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use crate::agent::{Agent, SEC};
use crate::{Env, Outcome, frame_signature, normalize_ids};

pub const PROJECT: &str = "YouTube edit";
pub const A_ROLL: &str = "sintel_trailer_480p.mp4";
pub const B_ROLL: [&str; 2] = ["h264_1080p60.mp4", "no_audio_stream.mp4"];
/// The finished length of the cut, in seconds.
pub const LENGTH_SECS: f64 = 24.0;
/// The tool-call budget (the efficiency guard of the issue).
pub const MAX_CALLS: usize = 40;
/// The social loudness target of `audio.normalize`, in LUFS.
pub const TARGET_LUFS: f64 = -14.0;

/// `[(start, length)]` of the items of the track called `name`, in seconds, ordered by start.
pub fn layout(timeline: &Value, name: &str) -> Vec<(f64, f64)> {
    let track = timeline["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| crate::text(&t["name"]) == name)
        .unwrap_or_else(|| panic!("no track {name}: {timeline}"));
    let mut spans: Vec<(i64, i64)> = track["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["start"].as_i64().unwrap(),
                i["duration"].as_i64().unwrap(),
            )
        })
        .collect();
    spans.sort_unstable();
    spans
        .into_iter()
        .map(|(s, d)| (s as f64 / SEC as f64, d as f64 / SEC as f64))
        .collect()
}

pub async fn run(env: &Env, work: &Path, seed: u32) -> Outcome {
    let media_dir = work.join("media");
    let cache = work.join("cache");
    std::fs::create_dir_all(&media_dir).unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    let paths: Vec<String> = [A_ROLL, B_ROLL[0], B_ROLL[1]]
        .iter()
        .map(|n| env.stage(n, &media_dir).to_string_lossy().into_owned())
        .collect();

    let agent = Agent::start(seed, work, &cache).await;
    let mut frames = Vec::new();
    let mut jpegs = Vec::new();

    // 1. A project (the one command that is not a listed tool and that an agent needs first),
    //    the three files, and their analysis.
    let created = agent
        .execute(&[(
            "project.new",
            json!({ "name": PROJECT, "main_magnetic": true }),
        )])
        .await;
    let (sequence, v1) = (
        created[0]["sequence"].clone(),
        created[0]["video_track"].clone(),
    );
    let imported = agent.call("media_import", json!({ "paths": paths })).await;
    let media = imported["media_ids"].as_array().unwrap().clone();
    assert_eq!(media.len(), 3, "{imported}");
    let analysed = agent
        .wait_all(&imported["job_ids"], Duration::from_mins(5))
        .await;
    assert_eq!(
        analysed["succeeded"], analysed["total"],
        "analysis: {analysed}"
    );

    // 2. The rough cut: the trailer on V1, the span 12-20 s taken out (the main track closes
    //    up), the end trimmed to 24 s.
    let placed = agent
        .call(
            "timeline_insert",
            json!({ "sequence": sequence, "track": v1, "media": media[0], "at": 0 }),
        )
        .await;
    let first = agent
        .call(
            "clip_split",
            json!({ "item": placed["clips"][0], "at": "12s" }),
        )
        .await;
    let second = agent
        .call("clip_split", json!({ "item": first["right"], "at": "20s" }))
        .await;
    agent
        .call("item_delete", json!({ "items": [second["left"]] }))
        .await;
    agent
        .call(
            "clip_trim",
            json!({ "item": second["right"], "edge": "end", "to": "24s" }),
        )
        .await;

    // 3. B-roll on a new track above V1: the 1080p60 clip (its sound off) over 6-10 s, the
    //    silent 720p clip over 16-19 s.
    let v2 = agent
        .call(
            "track_add",
            json!({ "sequence": sequence, "kind": "video" }),
        )
        .await["track"]
        .clone();
    let b1 = agent
        .call(
            "timeline_insert",
            json!({ "sequence": sequence, "track": v2, "media": media[1], "at": "6s",
                    "duration": "4s", "link": false }),
        )
        .await["clips"][0]
        .clone();
    let b2 = agent
        .call(
            "timeline_insert",
            json!({ "sequence": sequence, "track": v2, "media": media[2], "at": "16s",
                    "duration": "3s" }),
        )
        .await["clips"][0]
        .clone();
    agent
        .call(
            "item_set_props",
            json!({ "items": [b1, b2], "props": { "name": "B-roll" } }),
        )
        .await;
    let named = agent
        .query("item.get", json!({ "item": b1 }))
        .await
        .structured;
    assert_eq!(crate::text(&named["name"]), "B-roll", "{named}");

    // 4. Checkpoint, then a mistake (the first half of the cut deleted), then restore: the
    //    timeline is exactly what it was, ids included.
    let read = || json!({ "sequence": sequence, "depth": 2 });
    let good = agent.call("timeline_get", read()).await;
    agent
        .call("edit_checkpoint", json!({ "name": "broll-in" }))
        .await;
    let first_clip = good["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| crate::text(&t["name"]) == "V1")
        .unwrap()["items"][0]["id"]
        .clone();
    agent
        .call("item_delete", json!({ "items": [first_clip] }))
        .await;
    let broken = agent.call("timeline_get", read()).await;
    assert_ne!(broken, good);
    assert_eq!(
        broken["duration"],
        19 * SEC,
        "V1 closes up to 12 s; the B-roll ends at 19 s: {broken}"
    );
    agent
        .call("edit_restore", json!({ "checkpoint": "broll-in" }))
        .await;
    let timeline = agent.call("timeline_get", read()).await;
    assert_eq!(timeline, good, "edit_restore must bring the timeline back");

    // 5. Loudness: normalize the mix to the social target, then measure it again.
    let normalized = agent
        .execute(&[(
            "audio.normalize",
            json!({ "mode": "master_gain", "preset": "social" }),
        )])
        .await;
    assert_eq!(normalized[0]["target_lufs"], TARGET_LUFS, "{normalized:?}");
    assert_eq!(normalized[0]["limited"], false, "{normalized:?}");
    let levels = agent
        .query("audio.get_levels", json!({ "sequence": sequence }))
        .await
        .structured;
    let lufs = levels["master"]["integrated_lufs"]
        .as_f64()
        .unwrap_or_else(|| panic!("no integrated loudness: {levels}"));
    assert!(
        (lufs - TARGET_LUFS).abs() <= 0.5,
        "the mix is {lufs} LUFS, the target {TARGET_LUFS}: {levels}"
    );

    // 6. Look: a contact sheet (one image, a sane size, B-roll where it was placed) and two
    //    frames against the goldens.
    let sheet = agent
        .query("render.contact_sheet", json!({ "count": 6 }))
        .await;
    assert_eq!(sheet.images.len(), 1);
    let meta = &sheet.structured;
    assert_eq!(
        meta["bytes"].as_u64().unwrap() as usize,
        sheet.images[0].len()
    );
    assert!(
        (10_000..=400_000).contains(&sheet.images[0].len()),
        "contact sheet of {} bytes",
        sheet.images[0].len()
    );
    let cells = meta["frames"].as_array().unwrap();
    assert_eq!(cells.len(), 6, "{meta}");
    assert_eq!(
        cells[2]["items_visible"][0]["item"], b1,
        "8 s shows the B-roll"
    );
    assert_eq!(
        cells[4]["items_visible"][0]["item"], b2,
        "16 s shows the B-roll"
    );
    for (label, t, shows) in [("a-roll-2s", "2s", None), ("b-roll-8s", "8s", Some(&b1))] {
        let frame = agent
            .call_full("render_frame", json!({ "t": t, "max_size": 256 }))
            .await;
        if let Some(clip) = shows {
            assert_eq!(frame.structured["items_visible"][0]["item"], *clip);
        }
        frames.push((label.to_owned(), frame_signature(&frame.images[0])));
        jpegs.push((label.to_owned(), frame.images[0].clone()));
    }

    // 7. Attribution: every edit is the agent's.
    let history = agent.query("edit.history", json!({})).await.structured;
    assert!(
        history["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["actor"] == "agent:mcp"),
        "{history}"
    );

    // 8. Save and export the 1080p YouTube preset (software encoder).
    let project_dir = work.join(PROJECT);
    agent
        .execute(&[("project.save_as", json!({ "path": project_dir }))])
        .await;
    let export = project_dir.join(format!("{PROJECT}.mp4"));
    let started = agent
        .call(
            "export_start",
            json!({ "path": export, "preset": "youtube-1080p", "hw": "off" }),
        )
        .await;
    assert_eq!(
        (&started["width"], &started["height"]),
        (&json!(1920), &json!(1080))
    );
    assert_eq!(started["frames"], 24 * 30, "{started}");
    let done = agent
        .wait_job(&started["job_id"], Duration::from_mins(15))
        .await;
    assert_eq!(done["state"], "succeeded", "export: {done}");

    // 9. The final state, for the fixture (loudness and export change the mix and the file, not
    //    what `timeline_get` shows).
    let normalized_timeline = normalize_ids(&timeline, &mut std::collections::HashMap::new());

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
        parity: json!({ "timeline": timeline, "items": [named] }),
        raw_timeline: timeline,
        timeline: normalized_timeline,
        frames,
        jpegs,
        adapter,
        export,
        probe,
    }
}
