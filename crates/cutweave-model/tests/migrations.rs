// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-1A.03, WP-2A.02, WP-2F.07, WP-2F.05c and WP-3D.01 acceptance: golden fixtures per schema
//! version, the v0 → v1, v1 → v2, v2 → v3 and v3 → v4 migrations, read-only newer documents
//! and lossless round trips.
//!
//! The current-version (v4) fixtures are exactly what `to_document_string` writes for the
//! projects built below. The v1 and v2 fixtures are the frozen files of the same projects; they
//! must migrate to them (the migration of legacy shapes is covered by `v1/legacy-needs-fixes`).
//! `folders` holds what v1 cannot express (nested media folders and renamed assets,
//! ADR-0020), and `animated` keyed values, crop, flip, blend mode and pan (WP-2C.03,
//! ADR-0024); neither has a v1 counterpart. `v3/image-sequence` holds what v2 cannot express
//! (ADR-0035) and has no older counterpart, and `v4/transcripts` what v3 cannot express
//! (ADR-0061). The v3 files are frozen like the older ones: they must migrate to the v4 ones.
//! After an intended format change, regenerate the current fixtures with
//! `CUTWEAVE_BLESS_FIXTURES=1 cargo nextest run -p cutweave-model -E 'binary(migrations)'`.
//! Fixtures of older versions are frozen: they must keep loading (through migrations) as the
//! same projects forever.

// `allow-unwrap-in-tests` covers `#[test]` bodies only, not the helpers below.
#![allow(clippy::unwrap_used)]

use std::{
    fs,
    path::{Path, PathBuf},
};

use cutweave_model::{
    AudioInfo, CURRENT_SCHEMA_VERSION, Clip, Color, ColorPrimaries, ColorRange, ColorTags,
    Duration, FolderId, FrameRate, IdGen, ImageSequence, MIGRATIONS, MatrixCoefficients,
    MediaAsset, MediaFolder, MediaKind, MigrationError, Migrator, OLDEST_SCHEMA_VERSION,
    OpenOutcome, ProbeInfo, Project, SampleRate, SeededGen, Sequence, SequenceFormat, StreamInfo,
    StreamKind, TextItem, Time, Track, TrackKind, TransferCharacteristics, Vec2,
    canonical_json_pretty, migrate_to_current, migrate_value, open, open_str, schema_version_of,
    to_document_string,
};
use serde_json::{Value, json};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

fn secs(s: i64) -> Time {
    Time::from_secs(s).unwrap()
}

fn span_secs(s: i64) -> Duration {
    Duration::from_secs(s).unwrap()
}

fn video_probe(seconds: i64) -> ProbeInfo {
    ProbeInfo {
        streams: vec![
            StreamInfo {
                index: 0,
                kind: StreamKind::Video,
                codec: Some("h264".into()),
                profile: Some("High".into()),
                width: Some(1920),
                height: Some(1080),
                pixel_format: Some("yuv420p".into()),
                sample_rate: None,
                channels: None,
                language: None,
                extra: cutweave_model::Extra::new(),
            },
            StreamInfo {
                index: 1,
                kind: StreamKind::Audio,
                codec: Some("aac".into()),
                profile: Some("LC".into()),
                width: None,
                height: None,
                pixel_format: None,
                sample_rate: Some(SampleRate::HZ_48_000),
                channels: Some(2),
                language: Some("eng".into()),
                extra: cutweave_model::Extra::new(),
            },
        ],
        duration: Some(span_secs(seconds)),
        fps: Some(FrameRate::FPS_30),
        vfr: false,
        rotation: 0,
        color: ColorTags {
            primaries: Some(ColorPrimaries::Bt709),
            transfer: Some(TransferCharacteristics::Bt709),
            matrix: Some(MatrixCoefficients::Bt709),
            range: Some(ColorRange::Limited),
        },
        audio: Some(AudioInfo {
            rate: SampleRate::HZ_48_000,
            channels: 2,
        }),
        extra: cutweave_model::Extra::new(),
    }
}

fn audio_probe(seconds: i64) -> ProbeInfo {
    ProbeInfo {
        duration: Some(span_secs(seconds)),
        audio: Some(AudioInfo {
            rate: SampleRate::HZ_44_100,
            channels: 2,
        }),
        ..ProbeInfo::default()
    }
}

fn stamp(project: &mut Project) {
    project.meta.created = Some("2026-11-22T09:30:00Z".into());
    project.meta.app_version = Some("0.1.0".into());
}

/// `v2/empty.cutweave` (and the frozen `v1/empty.cutweave`): a fresh project.
fn expected_empty() -> Project {
    let mut project = Project::new("Empty");
    stamp(&mut project);
    project
}

/// `v2/three-clips.cutweave`: the M1 shape, two videos and music on one sequence.
fn expected_three_clips() -> Project {
    let mut ids = SeededGen::new(1);
    let mut project = Project::new("Three clips");
    stamp(&mut project);
    let mut a = MediaAsset::file(
        ids.mint(),
        MediaKind::Video,
        "/media/a.mp4",
        video_probe(10),
    );
    a.path_rel = Some("../media/a.mp4".into());
    a.content_hash = Some("xxh3:5f1d7a9c3b2e4d60".into());
    let b = MediaAsset::file(ids.mint(), MediaKind::Video, "/media/b.mp4", video_probe(8));
    let music = MediaAsset::file(
        ids.mint(),
        MediaKind::Audio,
        "/media/m.wav",
        audio_probe(60),
    );
    let mut sequence = Sequence::new(ids.mint(), "Main", SequenceFormat::default());
    let mut v1 = Track::new(ids.mint(), TrackKind::Video, "V1");
    let mut a1 = Track::new(ids.mint(), TrackKind::Audio, "A1");
    v1.items
        .insert(Clip::new(ids.mint(), a.id, Time::ZERO, span_secs(2)).into());
    let mut second = Clip::new(ids.mint(), b.id, secs(2), span_secs(3));
    second.source_in = secs(1);
    v1.items.insert(second.into());
    let mut bed = Clip::new(ids.mint(), music.id, Time::ZERO, span_secs(5));
    bed.audio.gain.set(-6.0);
    a1.items.insert(bed.into());
    sequence.insert_track(0, v1);
    sequence.insert_track(1, a1);
    for media in [a, b, music] {
        project.media.insert(media.id, media);
    }
    project.sequences.insert(sequence.id, sequence);
    project
}

/// `v2/edge-cases.cutweave`: NTSC rates, Unicode, adjacent and far-away clips, every media kind,
/// a compound clip, linked items, every track flag, plugin data and unknown fields.
#[allow(clippy::too_many_lines)]
fn expected_edge_cases() -> Project {
    let mut ids = SeededGen::new(2);
    let mut project = Project::new("Café ☕ — 日本語 \"quotes\"");
    stamp(&mut project);
    project.settings.default_format =
        SequenceFormat::new(3840, 2160, FrameRate::FPS_23_976, SampleRate::HZ_96_000);
    project
        .custom
        .insert(
            "com.example.notes",
            json!({"pinned": true, "tags": ["b", "a"]}),
        )
        .unwrap();
    project
        .extra
        .insert("x_future_root", json!({"z": [1, {"b": 2, "a": 1}]}));

    let mut phone = MediaAsset::file(
        ids.mint(),
        MediaKind::Video,
        "C:\\Users\\Ana\\Vídeos\\phone.mov",
        ProbeInfo {
            fps: Some(FrameRate::FPS_29_97),
            vfr: true,
            rotation: 90,
            color: ColorTags {
                primaries: Some(ColorPrimaries::Bt2020),
                transfer: Some(TransferCharacteristics::Hlg),
                matrix: Some(MatrixCoefficients::Other("future-matrix".into())),
                range: Some(ColorRange::Full),
            },
            ..video_probe(120)
        },
    );
    phone.probe.extra.insert("x_future_probe", json!(1));
    let still = MediaAsset::file(
        ids.mint(),
        MediaKind::Image,
        "/stills/logo.png",
        ProbeInfo::default(),
    );
    let voice = MediaAsset::file(
        ids.mint(),
        MediaKind::Audio,
        "/audio/voice.flac",
        audio_probe(30),
    );

    let nested_format =
        SequenceFormat::new(1080, 1920, FrameRate::FPS_29_97, SampleRate::HZ_48_000);
    let mut nested = Sequence::new(ids.mint(), "Nested 9:16", nested_format);
    let mut nested_v = Track::new(ids.mint(), TrackKind::Video, "V1");
    // 119 frames at 29.97 fps: the v1 file has 4 s, which the v2 migration floors to the grid.
    let nested_frame = FrameRate::FPS_29_97.flicks_per_frame().unwrap();
    nested_v.items.insert(
        Clip::new(
            ids.mint(),
            still.id,
            Time::ZERO,
            Duration::from_flicks(119 * nested_frame).unwrap(),
        )
        .into(),
    );
    nested.insert_track(0, nested_v);
    let compound = MediaAsset::sequence_ref(ids.mint(), nested.id);

    let mut format = SequenceFormat::new(1920, 1080, FrameRate::FPS_59_94, SampleRate::HZ_44_100);
    format.background = Color {
        r: 0x12,
        g: 0x34,
        b: 0x56,
        a: 0x80,
    };
    format.extra.insert("x_future_format", json!("hdr10"));
    let mut main = Sequence::new(ids.mint(), "Main 59.94", format);
    main.custom
        .insert("org.cutweave.markers", json!([]))
        .unwrap();

    let frame = FrameRate::FPS_59_94.flicks_per_frame().unwrap();
    let at = |frames: i64| Time::from_flicks(frames * frame).unwrap();
    let len = |frames: i64| Duration::from_flicks(frames * frame).unwrap();

    let mut top = Track::new(ids.mint(), TrackKind::Video, "Overlay ✨");
    top.hidden = true;
    top.locked = true;
    let mut overlay = Clip::new(ids.mint(), still.id, at(10), len(1));
    overlay.name = Some("Logo".into());
    overlay.enabled = false;
    overlay.visual.opacity.set(0.0);
    overlay
        .visual
        .transform
        .position
        .set(Vec2::new(-0.25, 0.375));
    overlay.visual.transform.scale.set(Vec2::new(0.5, 0.5));
    overlay.visual.transform.rotation.set(-12.5);
    overlay.visual.transform.anchor.set(Vec2::new(0.0, 1.0));
    overlay.visual.extra.insert("x_blend_mode", json!("screen"));
    top.items.insert(overlay.into());
    // A clip near the end of the representable range (about 100 days in).
    top.items
        .insert(Clip::new(ids.mint(), still.id, secs(8_640_000), len(1)).into());

    let mut main_v = Track::new(ids.mint(), TrackKind::Video, "Main");
    main_v.magnetic = true;
    let group = ids.mint();
    let mut first = Clip::new(ids.mint(), phone.id, Time::ZERO, len(300));
    first.linked_group = Some(group);
    first
        .custom
        .insert("com.example.grade", json!({"lut": "teal-orange"}))
        .unwrap();
    first.extra.insert("x_future_clip", json!(null));
    let mut adjacent = Clip::new(ids.mint(), compound.id, at(300), len(240));
    adjacent.source_in = Time::ZERO;
    main_v.items.insert(first.into());
    main_v.items.insert(adjacent.into());

    let mut sound = Track::new(ids.mint(), TrackKind::Audio, "Dialog");
    sound.muted = true;
    sound.solo = true;
    sound.gain = cutweave_model::Animatable::Static(-3.5);
    sound.extra.insert("x_future_track", json!({"bus": 2}));
    let mut linked = Clip::new(ids.mint(), phone.id, Time::ZERO, len(300));
    linked.linked_group = Some(group);
    linked.audio.gain.set(4.25);
    linked.audio.extra.insert("x_pan", json!(-0.5));
    sound.items.insert(linked.into());
    let mut vo = Clip::new(ids.mint(), voice.id, at(300), len(600));
    vo.source_in = Time::from_flicks(705_600_000 / 3).unwrap();
    sound.items.insert(vo.into());

    let titles = Track::new(ids.mint(), TrackKind::Text, "Titles (v2)");
    let adjust = Track::new(ids.mint(), TrackKind::Adjustment, "");
    for (i, track) in [top, main_v, titles, adjust, sound].into_iter().enumerate() {
        main.insert_track(i, track);
    }
    for media in [phone, still, voice, compound] {
        project.media.insert(media.id, media);
    }
    project.sequences.insert(nested.id, nested);
    project.sequences.insert(main.id, main);
    project
}

/// `v2/folders.cutweave` (ADR-0020): nested folders (three levels, Unicode and an empty
/// folder), assets in folders and at the top level, display names, folder plugin data and an
/// unknown folder field; one clip uses a renamed asset in a folder.
fn expected_folders() -> Project {
    let mut ids = SeededGen::new(3);
    let mut project = Project::new("Folders");
    stamp(&mut project);
    let broll_id: FolderId = ids.mint();
    let mut broll = MediaFolder::new(broll_id, "B-roll", None);
    broll
        .custom
        .insert("com.example.bin", json!({"color": "teal"}))
        .unwrap();
    let drone = MediaFolder::new(ids.mint(), "Drone", Some(broll_id));
    let mut day = MediaFolder::new(ids.mint(), "Día 1 — 日本", Some(drone.id));
    day.extra.insert("x_future_folder", json!({"sort": "name"}));
    let empty = MediaFolder::new(ids.mint(), "Empty", None);
    let music_folder = MediaFolder::new(ids.mint(), "Music", None);

    let mut aerial = MediaAsset::file(
        ids.mint(),
        MediaKind::Video,
        "/media/DJI_0042.mp4",
        video_probe(30),
    );
    aerial.name = Some("Coastline aerial".into());
    aerial.folder = Some(day.id);
    let mut walk = MediaAsset::file(
        ids.mint(),
        MediaKind::Video,
        "/media/walk.mov",
        video_probe(12),
    );
    walk.folder = Some(broll_id);
    let mut song = MediaAsset::file(
        ids.mint(),
        MediaKind::Audio,
        "/media/song.wav",
        audio_probe(90),
    );
    song.folder = Some(music_folder.id);
    song.name = Some("Theme (final mix)".into());
    let mut logo = MediaAsset::file(
        ids.mint(),
        MediaKind::Image,
        "/stills/logo.png",
        ProbeInfo::default(),
    );
    logo.name = Some("Logo ✨".into());

    let mut sequence = Sequence::new(ids.mint(), "Main", SequenceFormat::default());
    let mut v1 = Track::new(ids.mint(), TrackKind::Video, "V1");
    v1.items
        .insert(Clip::new(ids.mint(), aerial.id, Time::ZERO, span_secs(4)).into());
    sequence.insert_track(0, v1);
    for folder in [broll, drone, day, empty, music_folder] {
        project.folders.insert(folder.id, folder);
    }
    for media in [aerial, walk, song, logo] {
        project.media.insert(media.id, media);
    }
    project.sequences.insert(sequence.id, sequence);
    project
}

/// `v2/animated.cutweave` (WP-2C.03, ADR-0024): keyed values of every type (scalar, vec2,
/// flip), every interpolation kind, a key outside the clip, crop, flip, blend mode and pan.
fn expected_animated() -> Project {
    let mut ids = SeededGen::new(4);
    let mut project = Project::new("Animated");
    stamp(&mut project);
    let media = MediaAsset::file(
        ids.mint(),
        MediaKind::Video,
        "/media/a.mp4",
        video_probe(10),
    );
    let mut sequence = Sequence::new(ids.mint(), "Main", SequenceFormat::default());
    let mut v1 = Track::new(ids.mint(), TrackKind::Video, "V1");
    let clip = Clip::new(ids.mint(), media.id, Time::ZERO, span_secs(4));
    let keyed = |value: Value| -> Value { json!({ "keyframes": value }) };
    let s = 705_600_000_i64;
    let mut doc = serde_json::to_value(&clip).unwrap();
    doc["visual"]["opacity"] = keyed(json!([
        {"t": 0, "value": 0.0, "interp": {"kind": "bezier", "x1": 0.42, "y1": 0.0, "x2": 0.58, "y2": 1.0, "preset": "ease_in_out"}},
        {"t": s, "value": 1.0, "interp": {"kind": "linear"}},
        {"t": 3 * s, "value": 0.5, "interp": {"kind": "hold"}},
        {"t": 5 * s, "value": 0.25, "interp": {"kind": "linear"}}
    ]));
    doc["visual"]["transform"]["position"] = keyed(json!([
        {"t": 0, "value": {"x": 0.0, "y": 0.0}, "interp": {"kind": "spring", "stiffness": 170.0, "damping": 26.0, "mass": 1.0, "bounce": false, "preset": "spring"}},
        {"t": 2 * s, "value": {"x": 0.25, "y": -0.125}, "interp": {"kind": "linear"}}
    ]));
    doc["visual"]["crop"] = json!({
        "left": keyed(json!([{"t": -s, "value": 0.5, "interp": {"kind": "linear"}}])),
        "top": 0.125, "right": 0.25, "bottom": 0.0
    });
    doc["visual"]["flip"]["horizontal"] = keyed(json!([
        {"t": 0, "value": false, "interp": {"kind": "hold"}},
        {"t": s, "value": true, "interp": {"kind": "hold"}}
    ]));
    doc["visual"]["blend_mode"] = json!("soft_light");
    doc["audio"]["pan"] = keyed(json!([
        {"t": 0, "value": -1.0, "interp": {"kind": "linear"}},
        {"t": 4 * s, "value": 1.0, "interp": {"kind": "linear"}}
    ]));
    let clip: Clip = serde_json::from_value(doc).unwrap();
    v1.items.insert(clip.into());
    sequence.insert_track(0, v1);
    project.media.insert(media.id, media);
    project.sequences.insert(sequence.id, sequence);
    project
}

/// `v3/image-sequence.cutweave` (ADR-0035): a 300-frame render with two gaps, cut into a
/// sequence, next to a plain still.
fn expected_image_sequence() -> Project {
    let mut ids = SeededGen::new(5);
    let mut project = Project::new("Image sequence");
    stamp(&mut project);
    let picture = StreamInfo {
        index: 0,
        kind: StreamKind::Video,
        codec: Some("png".into()),
        profile: None,
        width: Some(1920),
        height: Some(1080),
        pixel_format: Some("rgba".into()),
        sample_rate: None,
        channels: None,
        language: None,
        extra: cutweave_model::Extra::new(),
    };
    let probe = ProbeInfo {
        streams: vec![picture],
        ..ProbeInfo::default()
    };
    let mut render = MediaAsset::image_sequence(
        ids.mint(),
        "/renders/shot 50%_0098.png",
        ImageSequence {
            pattern: "shot 50%%_%04d.png".into(),
            first: 98,
            count: 300,
            fps: FrameRate::FPS_23_976,
            missing: vec![120, 121, 250],
            extra: cutweave_model::Extra::new(),
        },
        probe.clone(),
    );
    render.path_rel = Some("../renders/shot 50%_0098.png".into());
    render.content_hash = Some("xxh3:0a1b2c3d4e5f6071".into());
    let still = MediaAsset::file(ids.mint(), MediaKind::Image, "/renders/still.png", probe);
    let mut sequence = Sequence::new(
        ids.mint(),
        "Main",
        SequenceFormat::new(1920, 1080, FrameRate::FPS_23_976, SampleRate::HZ_48_000),
    );
    let mut video = Track::new(ids.mint(), TrackKind::Video, "V1");
    let frame = FrameRate::FPS_23_976;
    let at = |f: i64| frame.frame_to_time(f).unwrap();
    let mut clip = Clip::new(
        ids.mint(),
        render.id,
        at(0),
        Duration::from_flicks(at(240).flicks()).unwrap(),
    );
    clip.source_in = at(24);
    video.items.insert(clip.into());
    sequence.insert_track(0, video);
    project.media.insert(render.id, render);
    project.media.insert(still.id, still);
    project.sequences.insert(sequence.id, sequence);
    project
}

/// `v3/text.cutweave` (WP-3A.01, R37: text joined v3, no version bump): a title with a styled
/// run, an animated size and a box, a subtitle on a built-in style, next to a video clip.
#[allow(clippy::too_many_lines)] // one fixture, field by field
fn expected_text() -> Project {
    use cutweave_model::{
        Interp, Keyframe, Keyframes,
        text::{
            Background, BackgroundMode, Fill, FontAxis, Glow, GradientStop, RichText, Run,
            RunStyle, Shadow, Stroke, StrokeJoin, StrokeOrder, TextBox, TextStyle, TextStyleRef,
        },
    };
    let mut ids = SeededGen::new(6);
    let mut project = Project::new("Text");
    stamp(&mut project);
    let media = MediaAsset::file(
        ids.mint(),
        MediaKind::Video,
        "/media/a.mp4",
        video_probe(10),
    );
    let mut sequence = Sequence::new(
        ids.mint(),
        "Main",
        SequenceFormat::new(1920, 1080, FrameRate::FPS_30, SampleRate::HZ_48_000),
    );
    let mut video = Track::new(ids.mint(), TrackKind::Video, "V1");
    video
        .items
        .insert(Clip::new(ids.mint(), media.id, secs(0), span_secs(10)).into());
    let mut titles = Track::new(ids.mint(), TrackKind::Text, "T1");

    let mut title = TextItem::new(
        ids.mint(),
        secs(1),
        span_secs(4),
        RichText {
            runs: vec![
                Run::plain("Hello, "),
                Run {
                    text: "world".into(),
                    style: Some(RunStyle {
                        size: Some(120.0),
                        fill: Some(Fill::solid(Color::rgb(255, 212, 0))),
                        ..RunStyle::default()
                    }),
                },
                Run::plain(" \u{1F389}"),
            ],
        },
    );
    title.name = Some("Opening title".into());
    let mut style = TextStyle::default();
    style.font.family = "Playfair Display".into();
    style.font.axes = vec![FontAxis {
        tag: "wght".into(),
        value: 650.0,
    }];
    style.size = cutweave_model::Animatable::Keyframes(
        Keyframes::new(vec![
            Keyframe::new(Time::ZERO, 60.0, Interp::Linear),
            Keyframe::new(secs(1), 96.0, Interp::Hold),
        ])
        .unwrap(),
    );
    style.fill = Fill::Linear {
        angle: 90.0,
        stops: vec![
            GradientStop {
                at: 0.0,
                color: Color::rgb(255, 255, 255),
            },
            GradientStop {
                at: 1.0,
                color: Color::rgb(255, 160, 64),
            },
        ],
    };
    style.strokes = vec![Stroke {
        width: 4.0,
        join: StrokeJoin::Round,
        color: Color::BLACK,
        order: StrokeOrder::Behind,
    }];
    style.shadows = vec![Shadow {
        offset: Vec2::new(0.0, 6.0),
        blur: 12.0,
        color: Color {
            r: 0,
            g: 0,
            b: 0,
            a: 128,
        },
    }];
    style.glow = Some(Glow {
        radius: 20.0,
        color: Color::rgb(255, 200, 100),
        intensity: 1.5,
    });
    style.background = Some(Background {
        color: Color {
            r: 0,
            g: 0,
            b: 0,
            a: 160,
        },
        padding: 16.0,
        radius: 8.0,
        mode: BackgroundMode::PerLine,
    });
    title.style = TextStyleRef::Inline {
        style: Box::new(style),
    };
    title.text_box = TextBox {
        width: Some(0.8),
        height: None,
    };
    title.visual.transform.position.set(Vec2::new(0.0, -0.25));
    title.visual.opacity = cutweave_model::Animatable::Keyframes(
        Keyframes::new(vec![
            Keyframe::new(Time::ZERO, 0.0, Interp::Linear),
            Keyframe::new(secs(1), 1.0, Interp::Hold),
        ])
        .unwrap(),
    );
    titles.items.insert(title.into());

    let mut sub = TextItem::new(
        ids.mint(),
        secs(5),
        span_secs(3),
        RichText::plain("A subtitle\nof two lines"),
    );
    sub.style = TextStyleRef::Named {
        name: "subtitle".into(),
    };
    titles.items.insert(sub.into());

    sequence.insert_track(0, video);
    sequence.insert_track(0, titles);
    project.media.insert(media.id, media);
    project.sequences.insert(sequence.id, sequence);
    project
}

/// `v4/transcripts.cutweave` (WP-3D.01, ADR-0061): a recognised transcript of a video with two
/// speakers, every word kind and flag, segments and a transcribed range, and a synthetic one
/// imported from subtitles.
fn expected_transcripts() -> Project {
    use cutweave_model::{
        Provenance, ProvenanceOrigin, Segment, SourceRange, Speaker, SpeakerId, Transcript,
        TranscriptId, TranscriptSource, Word, WordFlag, WordId, WordKind,
    };
    let mut ids = SeededGen::new(7);
    let mut project = Project::new("Transcripts");
    stamp(&mut project);
    let media = MediaAsset::file(
        ids.mint(),
        MediaKind::Video,
        "/media/interview.mp4",
        video_probe(10),
    );
    let word_ids: Vec<WordId> = (0..8).map(|_| ids.mint()).collect();
    let speaker_ids: Vec<SpeakerId> = (0..2).map(|_| ids.mint()).collect();
    let at = |ms: i64| Time::from_flicks(ms * 705_600).unwrap();

    let mut spoken = Transcript::new(
        ids.mint::<TranscriptId>(),
        TranscriptSource::Media {
            media: media.id,
            stream: Some(1),
            range: Some(SourceRange {
                start: Time::ZERO,
                end: secs(8),
            }),
        },
    );
    spoken.name = Some("Interview".into());
    spoken.language = Some("en".into());
    spoken.provenance = Provenance {
        origin: ProvenanceOrigin::Ai,
        provider: Some("local.whisper".into()),
        model: Some("base".into()),
        ..Provenance::default()
    };
    spoken.speakers = vec![
        Speaker {
            id: speaker_ids[0],
            label: "Ana".into(),
            colour: Some("#e8a317".parse().unwrap()),
        },
        Speaker {
            id: speaker_ids[1],
            label: "Ben".into(),
            colour: None,
        },
    ];
    let mut words = vec![
        Word::new(word_ids[0], "Hello", at(120), at(480)),
        Word::new(word_ids[1], ",", at(480), at(480)),
        Word::new(word_ids[2], "um", at(700), at(900)),
        Word::new(word_ids[3], "world", at(900), at(1500)),
        Word::new(word_ids[4], "(laughter)", at(2000), at(2600)),
        Word::new(word_ids[5], "Caf\u{e9}", at(3000), at(3400)),
    ];
    words[0].conf = Some(0.98);
    words[0].speaker = Some(speaker_ids[0]);
    words[1].kind = WordKind::Punct;
    words[1].speaker = Some(speaker_ids[0]);
    words[2].flags = vec![WordFlag::Filler];
    words[3].conf = Some(0.41);
    words[3].flags = vec![WordFlag::Estimated, WordFlag::Edited];
    words[4].kind = WordKind::AudioEvent;
    words[5].speaker = Some(speaker_ids[1]);
    spoken.words = words;
    spoken.segments = vec![
        Segment {
            first: word_ids[0],
            last: word_ids[3],
        },
        Segment {
            first: word_ids[5],
            last: word_ids[5],
        },
    ];

    let mut typed = Transcript::new(ids.mint::<TranscriptId>(), TranscriptSource::Synthetic);
    typed.provenance.format = Some("srt".into());
    typed.words = vec![
        Word::new(word_ids[6], "Only", Time::ZERO, at(500)),
        Word::new(word_ids[7], "text", at(500), at(1000)),
    ];
    for w in &mut typed.words {
        w.flags = vec![WordFlag::Estimated];
    }

    project.media.insert(media.id, media);
    project.transcripts.insert(spoken.id, spoken);
    project.transcripts.insert(typed.id, typed);
    project
}

/// The current fixtures that are the migrated form of a frozen v1 file.
fn migrated_fixtures() -> [(&'static str, Project); 3] {
    [
        ("empty", expected_empty()),
        ("three-clips", expected_three_clips()),
        ("edge-cases", expected_edge_cases()),
    ]
}

fn current_fixtures() -> Vec<(&'static str, Project)> {
    let mut all: Vec<_> = migrated_fixtures().into();
    all.push(("folders", expected_folders()));
    all.push(("animated", expected_animated()));
    all.push(("image-sequence", expected_image_sequence()));
    all.push(("text", expected_text()));
    all.push(("transcripts", expected_transcripts()));
    all
}

/// The current fixtures that are the migrated form of a frozen v2 file.
fn migrated_from_v2() -> Vec<(&'static str, Project)> {
    let mut all: Vec<_> = migrated_fixtures().into();
    all.push(("folders", expected_folders()));
    all.push(("animated", expected_animated()));
    all
}

/// The current fixtures that are the migrated form of a frozen v3 file: all but the one that
/// holds what v3 cannot express.
fn migrated_from_v3() -> Vec<(&'static str, Project)> {
    let mut all = migrated_from_v2();
    all.push(("image-sequence", expected_image_sequence()));
    all.push(("text", expected_text()));
    all
}

fn editable(outcome: OpenOutcome) -> (Project, cutweave_model::MigrationReport) {
    match outcome {
        OpenOutcome::Editable { project, report } => (project, report),
        OpenOutcome::ReadOnly { reason, .. } => panic!("unexpected read-only: {reason}"),
    }
}

#[test]
fn the_expected_projects_are_valid() {
    for (name, project) in current_fixtures() {
        assert_eq!(project.violations(), vec![], "{name}");
    }
}

/// Each current fixture loads as the expected project and is byte-for-byte what the engine
/// writes for it.
#[test]
fn current_fixtures_load_as_the_expected_projects() {
    let dir = fixtures().join(format!("v{CURRENT_SCHEMA_VERSION}"));
    let bless = std::env::var_os("CUTWEAVE_BLESS_FIXTURES").is_some();
    for (name, expected) in current_fixtures() {
        let path = dir.join(format!("{name}.cutweave"));
        let written = to_document_string(&expected).unwrap();
        if bless {
            fs::create_dir_all(&dir).unwrap();
            fs::write(&path, &written).unwrap();
        }
        let text = read(&path);
        let (project, report) = editable(open_str(&text).unwrap());
        assert_eq!(project, expected, "{name}");
        assert!(!report.migrated(), "{name}");
        assert_eq!(
            text, written,
            "{name}: the saved form changed; see the module docs"
        );
    }
}

#[test]
fn every_schema_version_has_a_fixture_directory() {
    for version in OLDEST_SCHEMA_VERSION..=CURRENT_SCHEMA_VERSION {
        let dir = fixtures().join(format!("v{version}"));
        let files: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap_or_else(|e| {
                panic!(
                    "schema version {version} needs fixtures in {}: {e}",
                    dir.display()
                )
            })
            .map(|entry| entry.unwrap().path())
            .filter(|p| p.extension().is_some_and(|ext| ext == "cutweave"))
            .collect();
        assert!(
            !files.is_empty(),
            "{} has no .cutweave fixtures",
            dir.display()
        );
        for file in files {
            let doc: Value = serde_json::from_str(&read(&file)).unwrap();
            assert_eq!(schema_version_of(&doc), Ok(version), "{}", file.display());
        }
    }
}

/// Every fixture of every version opens as an editable, valid, current project.
#[test]
fn every_fixture_migrates_to_a_valid_current_project() {
    for version in OLDEST_SCHEMA_VERSION..=CURRENT_SCHEMA_VERSION {
        for entry in fs::read_dir(fixtures().join(format!("v{version}"))).unwrap() {
            let path = entry.unwrap().path();
            let (project, report) = editable(open_str(&read(&path)).unwrap());
            assert_eq!(report.from_version, version);
            assert_eq!(report.to_version, CURRENT_SCHEMA_VERSION);
            assert_eq!(
                report.steps.len(),
                usize::try_from(CURRENT_SCHEMA_VERSION - version).unwrap()
            );
            assert_eq!(project.meta.schema_version, CURRENT_SCHEMA_VERSION);
            assert_eq!(project.violations(), vec![], "{}", path.display());
        }
    }
}

#[test]
fn the_v0_fixture_migrates_to_the_current_three_clip_project() {
    let text = read(&fixtures().join("v0/three-clips.cutweave"));
    let (project, report) = editable(open_str(&text).unwrap());
    assert_eq!(project, expected_three_clips());
    assert_eq!((report.from_version, report.to_version), (0, 4));
    assert_eq!(report.steps.len(), 4);
    assert!(report.steps[0].description.contains("pre-release"));
    let (migrated, _) = migrate_value(serde_json::from_str(&text).unwrap()).unwrap();
    insta::assert_snapshot!("v0_three_clips_migrated", canonical_json_pretty(&migrated));
}

/// The frozen v1 files migrate to the same projects the current fixtures hold.
#[test]
fn the_v1_fixtures_migrate_to_the_current_projects() {
    for (name, expected) in migrated_fixtures() {
        let text = read(&fixtures().join(format!("v1/{name}.cutweave")));
        let (project, report) = editable(open_str(&text).unwrap());
        assert_eq!(project, expected, "{name}");
        assert_eq!((report.from_version, report.to_version), (1, 4), "{name}");
        assert_eq!(report.steps.len(), 3, "{name}");
        // The migrated document is what the engine saves: the v4 fixture, byte for byte.
        let v2 = read(&fixtures().join(format!("v{CURRENT_SCHEMA_VERSION}/{name}.cutweave")));
        assert_eq!(to_document_string(&project).unwrap(), v2, "{name}");
        // Saving the migrated document and migrating it again changes nothing (ADR-0020).
        let (again, again_report) = editable(open_str(&v2).unwrap());
        assert_eq!(again, project, "{name}");
        assert!(!again_report.migrated(), "{name}");
        assert_eq!(to_document_string(&again).unwrap(), v2, "{name}");
    }
}

/// ADR-0020: a v1 document has no folders, so every asset lands at the top level under its
/// file name.
#[test]
fn the_v1_migration_puts_every_asset_at_the_top_level() {
    for (name, _) in migrated_fixtures() {
        let text = read(&fixtures().join(format!("v1/{name}.cutweave")));
        let (project, _) = editable(open_str(&text).unwrap());
        assert!(project.folders.is_empty(), "{name}");
        for media in project.media.values() {
            assert_eq!((&media.name, media.folder), (&None, None), "{name}");
        }
        let (migrated, _) = migrate_value(serde_json::from_str(&text).unwrap()).unwrap();
        assert_eq!(migrated["folders"], json!({}), "{name}");
        for media in migrated["media"].as_object().unwrap().values() {
            assert_eq!(media["name"], Value::Null, "{name}");
            assert_eq!(media["folder"], Value::Null, "{name}");
        }
    }
}

#[test]
fn the_folders_fixture_keeps_its_tree() {
    let text = read(&fixtures().join(format!("v{CURRENT_SCHEMA_VERSION}/folders.cutweave")));
    let (project, _) = editable(open_str(&text).unwrap());
    let paths: Vec<String> = project
        .folders
        .keys()
        .map(|f| project.folder_path(*f).unwrap())
        .collect();
    assert_eq!(
        paths,
        [
            "B-roll",
            "B-roll/Drone",
            "B-roll/Drone/Día 1 — 日本",
            "Empty",
            "Music"
        ]
    );
    let named: Vec<&str> = project
        .media
        .values()
        .filter_map(|m| m.name.as_deref())
        .collect();
    assert_eq!(named, ["Coastline aerial", "Theme (final mix)", "Logo ✨"]);
}

/// A v1 document with every shape the v2 migration repairs: an off-grid clip duration, a
/// misaligned and a single-member linked group, and several magnetic tracks (one of them with a
/// gap). Pinned as a golden snapshot, with the notes the user sees.
#[test]
fn the_v1_migration_repairs_legacy_shapes() {
    let text = read(&fixtures().join("v1/legacy-needs-fixes.cutweave"));
    let (migrated, report) = migrate_value(serde_json::from_str(&text).unwrap()).unwrap();
    assert_eq!((report.from_version, report.to_version), (1, 4));
    assert_eq!(report.steps[1].notes, Vec::<String>::new());
    let notes = &report.steps[0].notes;
    assert_eq!(
        notes,
        &[
            "floored 2 clip duration(s) to a whole number of frames",
            "dissolved 2 linked group(s) that were not aligned",
            "kept the first magnetic track of a sequence and cleared 1 other flag(s)",
        ]
    );
    insta::assert_snapshot!(
        "v1_legacy_needs_fixes_migrated",
        canonical_json_pretty(&migrated)
    );
    let (project, _) = editable(open_str(&text).unwrap());
    assert_eq!(project.violations(), vec![]);
    // Durations are whole frames now (30 fps: 23,520,000 flicks per frame).
    for track in project.sequences.values().flat_map(|s| s.tracks.values()) {
        for item in track.items.iter() {
            assert_eq!(item.duration().flicks() % 23_520_000, 0, "{}", item.id());
        }
    }
    let to_value = to_document_string(&project).unwrap();
    let (again, again_report) = editable(open_str(&to_value).unwrap());
    assert_eq!(again, project, "the migrated document round-trips");
    assert!(!again_report.migrated());
}

/// Migrating twice is the same as migrating once (a current document is left alone).
#[test]
fn migrating_is_idempotent_on_current_documents() {
    for (name, _) in current_fixtures() {
        let current: Value = serde_json::from_str(&read(
            &fixtures().join(format!("v{CURRENT_SCHEMA_VERSION}/{name}.cutweave")),
        ))
        .unwrap();
        let (again, report) = migrate_value(current.clone()).unwrap();
        assert_eq!(again, current, "{name}");
        assert!(!report.migrated(), "{name}");
    }
}

/// ADR-0035, the migration golden: v2 → v3 rewrites nothing. Every frozen v2 file migrates (with
/// the chain as it ended at v3) to the JSON of its frozen v3 file, which is the v2 JSON with the
/// version number changed and nothing else.
#[test]
fn the_v2_fixtures_migrate_to_v3_changing_only_the_version() {
    let chain = Migrator::new(&MIGRATIONS[..3], 3).unwrap();
    for (name, _) in migrated_from_v2() {
        let text = read(&fixtures().join(format!("v2/{name}.cutweave")));
        let before: Value = serde_json::from_str(&text).unwrap();
        let (after, report) = chain.migrate(before.clone()).unwrap();
        assert_eq!((report.from_version, report.to_version), (2, 3), "{name}");
        assert_eq!(report.steps.len(), 1, "{name}");
        assert!(report.steps[0].notes.is_empty(), "{name}");
        assert!(report.steps[0].description.contains("image sequences"));
        let frozen: Value =
            serde_json::from_str(&read(&fixtures().join(format!("v3/{name}.cutweave")))).unwrap();
        assert_eq!(after, frozen, "{name}");
        let mut expected_json = before;
        expected_json["meta"]["schema_version"] = json!(3);
        assert_eq!(after, expected_json, "{name}");
    }
}

/// ADR-0061, the migration golden: v3 → v4 rewrites nothing. Every frozen v3 file opens as the
/// project its v4 fixture holds, and the migrated JSON is the v3 JSON with the version number
/// changed and nothing else.
#[test]
fn the_v3_fixtures_migrate_to_v4_changing_only_the_version() {
    for (name, expected) in migrated_from_v3() {
        let text = read(&fixtures().join(format!("v3/{name}.cutweave")));
        let (project, report) = editable(open_str(&text).unwrap());
        assert_eq!(project, expected, "{name}");
        assert_eq!((report.from_version, report.to_version), (3, 4), "{name}");
        assert_eq!(report.steps.len(), 1, "{name}");
        assert!(report.steps[0].notes.is_empty(), "{name}");
        assert!(report.steps[0].description.contains("transcripts"));
        let v4 = read(&fixtures().join(format!("v4/{name}.cutweave")));
        assert_eq!(to_document_string(&project).unwrap(), v4, "{name}");

        let before: Value = serde_json::from_str(&text).unwrap();
        let (after, _) = migrate_value(before.clone()).unwrap();
        let mut expected_json = before;
        expected_json["meta"]["schema_version"] = json!(4);
        assert_eq!(after, expected_json, "{name}");
    }
}

/// ADR-0061: a build with the older schema version refuses a document with transcripts, with the
/// usual "newer version" message, instead of keeping them in `extra` or dropping them.
#[test]
fn a_document_with_transcripts_is_refused_by_the_older_schema_version() {
    let text = read(&fixtures().join("v4/transcripts.cutweave"));
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(schema_version_of(&doc), Ok(4));
    assert_eq!(doc["transcripts"].as_object().unwrap().len(), 2);
    // The build before this one: the chain that ends at v3.
    let older = Migrator::new(&MIGRATIONS[..3], 3).unwrap();
    let err = older.migrate(doc).unwrap_err();
    assert_eq!(
        err,
        MigrationError::NewerVersion {
            found: 4,
            supported: 3
        }
    );
    assert_eq!(
        err.to_string(),
        "schema version 4 is newer than this version of Cutweave supports (3)"
    );
}

/// The transcripts fixture keeps every field through a round trip and validates, also when the
/// medium a transcript was made from is gone (ADR-0061).
#[test]
fn the_transcripts_fixture_keeps_every_field() {
    use cutweave_model::{WordFlag, WordKind};
    let text = read(&fixtures().join("v4/transcripts.cutweave"));
    let (project, report) = editable(open_str(&text).unwrap());
    assert!(!report.migrated());
    assert_eq!(project.violations(), vec![]);
    let spoken = project
        .transcripts
        .values()
        .find(|t| t.source.media().is_some())
        .unwrap();
    assert_eq!(spoken.words.len(), 6);
    assert_eq!(spoken.words[1].kind, WordKind::Punct);
    assert!(spoken.words[3].has_flag(WordFlag::Edited));
    assert_eq!(spoken.speakers[0].label, "Ana");
    // A bare word has no optional member in the file.
    let doc: Value = serde_json::from_str(&text).unwrap();
    let word = &doc["transcripts"][spoken.id.to_string()]["words"][5];
    assert_eq!(word["speaker"], spoken.speakers[1].id.to_string());
    assert!(word.get("conf").is_none() && word.get("kind").is_none());
    assert_eq!(to_document_string(&project).unwrap(), text);

    let mut orphan = project.clone();
    orphan.media.clear();
    assert_eq!(orphan.violations(), vec![]);
}

/// ADR-0035: a build with the older schema version refuses a document with an image sequence,
/// with the usual "newer version" message, instead of misreading the run as one picture.
#[test]
fn a_document_with_an_image_sequence_is_refused_by_the_older_schema_version() {
    let text = read(&fixtures().join("v3/image-sequence.cutweave"));
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(schema_version_of(&doc), Ok(3));
    let kinds: Vec<&str> = doc["media"]
        .as_object()
        .unwrap()
        .values()
        .map(|m| m["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"image_sequence"), "{kinds:?}");
    // The build before this one: the chain that ends at v2.
    let older = Migrator::new(&MIGRATIONS[..2], 2).unwrap();
    let err = older.migrate(doc).unwrap_err();
    assert_eq!(
        err,
        MigrationError::NewerVersion {
            found: 3,
            supported: 2
        }
    );
    assert_eq!(
        err.to_string(),
        "schema version 3 is newer than this version of Cutweave supports (2)"
    );
}

/// WP-3A.01 (R37): text joined schema v3 without a version bump, so the fixture is v3, holds
/// text items on a text track, keeps every field through a round trip and validates.
#[test]
fn the_text_fixture_round_trips_with_every_field() {
    use cutweave_model::text::TextStyleRef;
    let text = read(&fixtures().join(format!("v{CURRENT_SCHEMA_VERSION}/text.cutweave")));
    let doc: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(schema_version_of(&doc), Ok(CURRENT_SCHEMA_VERSION));
    let (project, report) = editable(open_str(&text).unwrap());
    assert!(!report.migrated());
    assert_eq!(project.violations(), vec![]);
    let sequence = project.sequences.values().next().unwrap();
    let track = sequence
        .tracks_in_order()
        .find(|t| t.kind == TrackKind::Text)
        .unwrap();
    let items: Vec<_> = track.items.iter().filter_map(|i| i.as_text()).collect();
    assert_eq!(items.len(), 2);
    let title = items[0];
    assert_eq!(title.content.to_plain(), "Hello, world \u{1F389}");
    let TextStyleRef::Inline { style } = &title.style else {
        panic!("inline style");
    };
    assert!(style.size.is_animated());
    assert_eq!(style.strokes.len(), 1);
    assert!(title.animation.is_none());
    assert_eq!(
        items[1].style,
        TextStyleRef::Named {
            name: "subtitle".into()
        }
    );
    // The wire form: a `kind` tag, `box` and the style source.
    let value: Value = serde_json::to_value(&project).unwrap();
    let sequence = value["sequences"]
        .as_object()
        .unwrap()
        .values()
        .next()
        .unwrap();
    let track = sequence["tracks"]
        .as_object()
        .unwrap()
        .values()
        .find(|t| t["kind"] == "text")
        .unwrap();
    let item = track["items"].as_object().unwrap().values().next().unwrap();
    assert_eq!(item["kind"], "text");
    assert!(item["box"].is_object());
    assert_eq!(item["style"]["source"], "inline");
    // Saving writes the same bytes.
    assert_eq!(to_document_string(&project).unwrap(), text);
}

/// A text item on a video track is an invalid document.
#[test]
fn text_items_belong_on_text_tracks() {
    let mut project = expected_text();
    let seq_id = *project.sequences.keys().next().unwrap();
    let sequence = project.sequences.get_mut(&seq_id).unwrap();
    let text_track = sequence
        .tracks_in_order()
        .find(|t| t.kind == TrackKind::Text)
        .unwrap()
        .id;
    let video_track = sequence
        .tracks_in_order()
        .find(|t| t.kind == TrackKind::Video)
        .unwrap()
        .id;
    let item = sequence.tracks[&text_track]
        .items
        .iter()
        .next()
        .unwrap()
        .clone();
    sequence
        .track_mut(&text_track)
        .unwrap()
        .items
        .remove(&item.id());
    sequence.track_mut(&video_track).unwrap().items.insert(item);
    let problems = project.violations();
    assert!(
        problems
            .iter()
            .any(|p| p.to_string().contains("text track")),
        "{problems:?}"
    );
}

#[test]
fn the_image_sequence_fixture_keeps_its_run() {
    let text = read(&fixtures().join(format!("v{CURRENT_SCHEMA_VERSION}/image-sequence.cutweave")));
    let (project, report) = editable(open_str(&text).unwrap());
    assert!(!report.migrated());
    let asset = project
        .media
        .values()
        .find(|m| m.kind == MediaKind::ImageSequence)
        .unwrap();
    let run = asset.image_sequence.as_ref().unwrap();
    assert_eq!(
        run.file_name(run.first).as_deref(),
        Some("shot 50%_0098.png")
    );
    assert_eq!(run.number_for_frame(23), 119, "frame 22 and 23 are missing");
    assert_eq!(asset.probe.duration, run.duration());
    // A still next to it has no `image_sequence` key at all.
    let doc: Value = serde_json::from_str(&text).unwrap();
    let stills = doc["media"]
        .as_object()
        .unwrap()
        .values()
        .filter(|m| m["kind"] == "image")
        .filter(|m| m.get("image_sequence").is_none())
        .count();
    assert_eq!(stills, 1);
}

#[test]
fn a_newer_document_opens_read_only_and_keeps_unknown_fields() {
    let text = read(&fixtures().join("newer/v999.cutweave"));
    let OpenOutcome::ReadOnly {
        project,
        found_version,
        reason,
    } = open_str(&text).unwrap()
    else {
        panic!("a v999 document must open read-only");
    };
    assert_eq!(found_version, 999);
    assert!(reason.contains("newer version"), "{reason}");
    assert_eq!(project.meta.schema_version, 999);
    assert!(project.extra.get("reviews").is_some());
    // Nothing is dropped: the read-only view re-serializes to the same JSON.
    let original: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(serde_json::to_value(&project).unwrap(), original);
    assert_eq!(
        migrate_to_current(original).unwrap_err(),
        MigrationError::NewerVersion {
            found: 999,
            supported: CURRENT_SCHEMA_VERSION
        }
    );
}

#[test]
fn unknown_fields_survive_open_and_save() {
    let mut doc: Value = serde_json::from_str(&read(
        &fixtures().join(format!("v{CURRENT_SCHEMA_VERSION}/three-clips.cutweave")),
    ))
    .unwrap();
    doc["x_plugin_index"] = json!({"b": 1, "a": 2});
    let seq = doc["sequences"]
        .as_object()
        .unwrap()
        .keys()
        .next()
        .unwrap()
        .clone();
    doc["sequences"][&seq]["x_markers"] = json!([{"t": 0}]);
    let (project, _) = editable(open(doc.clone()).unwrap());
    let saved = to_document_string(&project).unwrap();
    let reopened: Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(reopened, doc);
    let (again, _) = editable(open_str(&saved).unwrap());
    assert_eq!(again, project);
}

#[test]
fn opening_rejects_documents_that_are_not_projects() {
    assert_eq!(open(json!([1])).unwrap_err(), MigrationError::NotAnObject);
    assert_eq!(
        open(json!({"meta": {}})).unwrap_err(),
        MigrationError::MissingVersion
    );
    let err = open(json!({"meta": {"schema_version": CURRENT_SCHEMA_VERSION}})).unwrap_err();
    assert!(matches!(err, MigrationError::Malformed { .. }), "{err:?}");
    let mut doc: Value =
        serde_json::from_str(&read(&fixtures().join("v0/three-clips.cutweave"))).unwrap();
    doc["sequences"] = json!([]);
    let err = open(doc).unwrap_err();
    assert!(
        matches!(err, MigrationError::Step { from: 0, .. }),
        "{err:?}"
    );
    assert!(err.to_string().contains("/sequences"), "{err}");
}

#[test]
fn saving_is_deterministic_and_ends_with_a_newline() {
    let project = expected_edge_cases();
    let a = to_document_string(&project).unwrap();
    let b = to_document_string(&project.clone()).unwrap();
    assert_eq!(a, b);
    assert!(a.ends_with("}\n"));
    assert!(!a.contains('\r'));
}

/// #168: a v2 document written before the folders and the visual fields existed still opens,
/// and saving it twice gives the same bytes.
#[test]
fn an_old_v2_document_opens_and_saves_idempotently() {
    let mut v: Value =
        serde_json::from_str(&read(&fixtures().join("v2/three-clips.cutweave"))).unwrap();
    v.as_object_mut().unwrap().remove("folders");
    for asset in v["media"].as_object_mut().unwrap().values_mut() {
        let a = asset.as_object_mut().unwrap();
        a.remove("name");
        a.remove("folder");
    }
    for seq in v["sequences"].as_object_mut().unwrap().values_mut() {
        for track in seq["tracks"].as_object_mut().unwrap().values_mut() {
            for item in track["items"].as_object_mut().unwrap().values_mut() {
                item["visual"].as_object_mut().unwrap().remove("crop");
                item["visual"].as_object_mut().unwrap().remove("flip");
                item["visual"].as_object_mut().unwrap().remove("blend_mode");
                item["audio"].as_object_mut().unwrap().remove("pan");
                item["audio"].as_object_mut().unwrap().remove("fade_in");
                item["audio"].as_object_mut().unwrap().remove("fade_out");
            }
        }
    }
    let (project, _) = editable(open(v).unwrap());
    assert_eq!(project, expected_three_clips());
    let once = to_document_string(&project).unwrap();
    let (again, report) = editable(open_str(&once).unwrap());
    assert!(!report.migrated());
    assert_eq!(to_document_string(&again).unwrap(), once);
}
