// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-2B.04: evaluating compound clips — a sequence used as media.
//!
//! What these check is that the recursion **terminates** and is **deterministic**: the same
//! inputs give the identical scene and the identical segment list however often they are asked
//! for, a chain longer than [`MAX_COMPOUND_DEPTH`] draws and plays nothing rather than
//! recursing, and a document that slipped past validation with a cycle in it still evaluates.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::assert_is_empty)]

use cutweave_model::{
    Clip, Color, Duration, Extra, FrameRate, Item, ItemId, MAX_COMPOUND_DEPTH, MAX_COMPOUND_SCENES,
    MediaAsset, MediaId, MediaKind, ProbeInfo, Project, SampleRate, Sequence, SequenceFormat,
    SequenceId, Speed, StreamInfo, StreamKind, Time, Track, TrackId, TrackKind,
};

use crate::{SceneDescription, TimelineIndex, evaluate, evaluate_audio};

const S: i64 = 705_600_000;

fn t(flicks: i64) -> Time {
    Time::from_flicks(flicks).unwrap()
}

fn sec(s: i64) -> Time {
    t(s * S)
}

fn dur(s: i64) -> Duration {
    Duration::from_secs(s).unwrap()
}

fn stream(index: u32, kind: StreamKind) -> StreamInfo {
    StreamInfo {
        index,
        kind,
        codec: None,
        profile: None,
        width: (kind == StreamKind::Video).then_some(1920),
        height: (kind == StreamKind::Video).then_some(1080),
        pixel_format: None,
        sample_rate: None,
        channels: None,
        language: None,
        extra: Extra::new(),
    }
}

/// A project of several sequences, so that one can be put inside another.
struct Nest {
    project: Project,
    next: u128,
}

impl Nest {
    fn new() -> Nest {
        Nest {
            project: Project::new("nest"),
            next: 1,
        }
    }

    fn id(&mut self) -> u128 {
        self.next += 1;
        self.next
    }

    /// A sequence `w × h` with one video track and one audio track, in that order.
    fn sequence(&mut self, w: u32, h: u32) -> (SequenceId, TrackId, TrackId) {
        let id = SequenceId::from_u128(self.id());
        let mut format = SequenceFormat::new(w, h, FrameRate::FPS_24, SampleRate::HZ_48_000);
        format.background = Color::rgb(1, 2, 3);
        let mut sequence = Sequence::new(id, format!("S{}", id.as_u128()), format);
        let video = TrackId::from_u128(self.id());
        let audio = TrackId::from_u128(self.id());
        sequence.insert_track(0, Track::new(video, TrackKind::Video, "V1"));
        sequence.insert_track(1, Track::new(audio, TrackKind::Audio, "A1"));
        self.project.sequences.insert(id, sequence);
        (id, video, audio)
    }

    /// A video file asset with picture and sound.
    fn file(&mut self) -> MediaId {
        let id = MediaId::from_u128(self.id());
        let probe = ProbeInfo {
            duration: Some(dur(600)),
            streams: vec![stream(0, StreamKind::Video), stream(1, StreamKind::Audio)],
            ..ProbeInfo::default()
        };
        self.project.media.insert(
            id,
            MediaAsset::file(id, MediaKind::Video, "/media/a", probe),
        );
        id
    }

    /// A `sequence_ref` asset playing `inner`.
    fn compound(&mut self, inner: SequenceId) -> MediaId {
        let id = MediaId::from_u128(self.id());
        self.project
            .media
            .insert(id, MediaAsset::sequence_ref(id, inner));
        id
    }

    fn clip(
        &mut self,
        sequence: SequenceId,
        track: TrackId,
        media: MediaId,
        start: Time,
        duration: Duration,
    ) -> ItemId {
        let id = ItemId::from_u128(self.id());
        let clip = Clip::new(id, media, start, duration);
        self.project
            .sequences
            .get_mut(&sequence)
            .unwrap()
            .track_mut(&track)
            .unwrap()
            .items
            .insert(Item::Clip(clip));
        id
    }

    fn edit_clip(
        &mut self,
        sequence: SequenceId,
        track: TrackId,
        item: ItemId,
        f: impl FnOnce(&mut Clip),
    ) {
        self.project
            .sequences
            .get_mut(&sequence)
            .unwrap()
            .track_mut(&track)
            .unwrap()
            .items
            .update(&item, |i| f(i.as_clip_mut().unwrap()));
    }

    fn at(&self, sequence: SequenceId, time: Time) -> SceneDescription {
        evaluate(&self.project, sequence, time).unwrap()
    }
}

/// `outer` playing `inner` from zero for the whole of it: the shape `compound.create` and
/// `sequence.insert_as_compound` make.
fn nest_whole(n: &mut Nest, outer: (SequenceId, TrackId), inner: SequenceId) -> ItemId {
    let length = n.project.sequences[&inner].duration();
    let asset = n.compound(inner);
    n.clip(outer.0, outer.1, asset, Time::ZERO, length)
}

// ----- video ---------------------------------------------------------------------------------

#[test]
fn a_compound_layer_carries_the_inner_scene_at_the_inner_time() {
    let mut n = Nest::new();
    let (inner, iv, _) = n.sequence(1280, 720);
    let file = n.file();
    let a = n.clip(inner, iv, file, Time::ZERO, dur(2));
    let b = n.clip(inner, iv, file, sec(2), dur(2));
    let (outer, ov, _) = n.sequence(1920, 1080);
    let compound = nest_whole(&mut n, (outer, ov), inner);

    let scene = n.at(outer, sec(3));
    assert_eq!(scene.layers.len(), 1);
    let layer = &scene.layers[0];
    assert_eq!(layer.item, compound);
    // The layer is placed as if it showed a 1280x720 picture, which is the inner canvas.
    assert_eq!(layer.request.source_size, Some((1280, 720)));
    assert!(!layer.request.still);
    let sub = layer.inner.as_ref().expect("the inner scene");
    assert_eq!((sub.width, sub.height), (1280, 720));
    assert_eq!(sub.sequence, inner);
    assert_eq!(sub.time, sec(3));
    // At three seconds into the compound the second inner clip is showing.
    assert_eq!(sub.layers.len(), 1);
    assert_eq!(sub.layers[0].item, b);
    // And one second in, the first.
    let early = n.at(outer, sec(1));
    assert_eq!(early.layers[0].inner.as_ref().unwrap().layers[0].item, a);
}

#[test]
fn the_outer_clips_speed_and_trim_move_the_inner_time() {
    let mut n = Nest::new();
    let (inner, iv, _) = n.sequence(1920, 1080);
    let file = n.file();
    n.clip(inner, iv, file, Time::ZERO, dur(8));
    let (outer, ov, _) = n.sequence(1920, 1080);
    let compound = nest_whole(&mut n, (outer, ov), inner);
    n.edit_clip(outer, ov, compound, |c| {
        c.speed = Speed::new(2, 1).unwrap();
        c.duration = dur(4);
    });
    // Two seconds into a double-speed compound is four seconds into the sequence it plays.
    let scene = n.at(outer, sec(2));
    assert_eq!(scene.layers[0].inner.as_ref().unwrap().time, sec(4));
}

#[test]
fn the_same_frame_evaluates_identically_however_often_it_is_asked_for() {
    let mut n = Nest::new();
    let (inner, iv, _) = n.sequence(1280, 720);
    let file = n.file();
    n.clip(inner, iv, file, Time::ZERO, dur(4));
    let (middle, mv, _) = n.sequence(1920, 1080);
    nest_whole(&mut n, (middle, mv), inner);
    let (outer, ov, _) = n.sequence(1920, 1080);
    nest_whole(&mut n, (outer, ov), middle);

    // Two levels of nesting, and the same frame asked for twice.
    let once = n.at(outer, sec(2));
    let twice = n.at(outer, sec(2));
    assert_eq!(once, twice);
    // The nesting really is two deep.
    let depth = once.layers[0].inner.as_ref().unwrap().layers[0]
        .inner
        .as_ref()
        .unwrap();
    assert_eq!(depth.sequence, inner);
    assert_eq!((depth.width, depth.height), (1280, 720));

    // The indexed path (the preview's) gives exactly the same scene, also twice over.
    let index = TimelineIndex::new(&n.project, outer).unwrap();
    assert_eq!(index.evaluate(sec(2)), once);
    assert_eq!(index.evaluate(sec(2)), once);
    // And reusing a scene across frames leaves no trace of the frame before.
    let mut reused = index.evaluate(Time::ZERO);
    index.evaluate_into(sec(2), &mut reused);
    assert_eq!(reused, once);
}

/// A chain of `levels` sequences, each playing the next from zero over the same ten seconds, so
/// that one time is inside the compound clip at every level; the outermost is returned first.
fn chain(n: &mut Nest, levels: usize) -> Vec<(SequenceId, TrackId, TrackId)> {
    let file = n.file();
    let mut out = Vec::new();
    for _ in 0..levels {
        let s = n.sequence(1920, 1080);
        n.clip(s.0, s.1, file, sec(20), dur(10));
        out.push(s);
    }
    for i in 0..levels.saturating_sub(1) {
        let asset = n.compound(out[i + 1].0);
        n.clip(out[i].0, out[i].1, asset, Time::ZERO, dur(10));
    }
    out
}

#[test]
fn a_chain_past_the_depth_limit_draws_nothing_instead_of_recursing() {
    let mut n = Nest::new();
    let levels = chain(&mut n, MAX_COMPOUND_DEPTH + 3);
    let scene = n.at(levels[0].0, sec(5));
    // Count how deep the scene actually goes.
    let mut deep_levels = 1;
    let mut cur = &scene;
    while let Some(next) = cur.layers.first().and_then(|l| l.inner.as_ref()) {
        deep_levels += 1;
        cur = next;
    }
    assert_eq!(deep_levels, MAX_COMPOUND_DEPTH);
    // The deepest scene has no layer at all: its compound clip was past the limit.
    assert!(cur.layers.is_empty());
    // The index path stops at the same place.
    let index = TimelineIndex::new(&n.project, levels[0].0).unwrap();
    assert_eq!(index.evaluate(sec(5)), scene);
}

#[test]
fn a_fan_out_file_is_evaluated_in_bounded_time() {
    let mut n = Nest::new();
    let file = n.file();
    // Four levels of four, every sequence of a level playing every sequence of the next: only
    // four deep, so the depth limit lets it through, but unbounded recursion would ask for
    // hundreds of canvases per frame and grow as `clips ^ depth`.
    let width = 4;
    let levels = 4;
    let mut made: Vec<(SequenceId, TrackId, TrackId)> = Vec::new();
    for _ in 0..levels * width {
        let s = n.sequence(640, 360);
        n.clip(s.0, s.1, file, Time::ZERO, dur(2));
        made.push(s);
    }
    for level in 0..levels - 1 {
        for a in 0..width {
            for b in 0..width {
                let outer = made[level * width + a];
                let inner = made[(level + 1) * width + b].0;
                let asset = n.compound(inner);
                let at = Time::from_flicks((i64::try_from(b).unwrap_or(0) + 1) * 4 * S).unwrap();
                n.clip(outer.0, outer.1, asset, at, dur(2));
            }
        }
    }
    // Such a file does not open: the model refuses it, naming the sequence and the limit.
    assert!(matches!(
        n.project.validate(),
        Err(cutweave_model::Invariant::CompoundTooWide { .. })
    ));
    // Even so, evaluating it has to terminate, because a file can reach the renderer by paths
    // validation does not guard. The budget caps the canvases a frame draws.
    let scene = n.at(made[0].0, sec(5));
    assert!(nested_scenes(&scene) <= MAX_COMPOUND_SCENES);
    let index = TimelineIndex::new(&n.project, made[0].0).unwrap();
    assert!(nested_scenes(&index.evaluate(sec(5))) <= MAX_COMPOUND_SCENES);
    // Audio is bounded the same way.
    let segments = evaluate_audio(&n.project, made[0].0, Time::ZERO, sec(30)).unwrap();
    assert!(segments.len() <= MAX_COMPOUND_SCENES);
}

/// How many nested canvases `scene` asks for, counting every level.
fn nested_scenes(scene: &SceneDescription) -> usize {
    scene
        .layers
        .iter()
        .filter_map(|l| l.inner.as_deref())
        .map(|inner| 1 + nested_scenes(inner))
        .sum()
}

#[test]
fn a_cyclic_document_still_evaluates() {
    let mut n = Nest::new();
    let (a, av, _) = n.sequence(1920, 1080);
    let (b, bv, _) = n.sequence(1920, 1080);
    let file = n.file();
    n.clip(a, av, file, Time::ZERO, dur(10));
    n.clip(b, bv, file, Time::ZERO, dur(10));
    let in_a = n.compound(b);
    let in_b = n.compound(a);
    n.clip(a, av, in_a, sec(20), dur(10));
    n.clip(b, bv, in_b, sec(20), dur(10));
    // `Project::validate` rejects this, but evaluation must not hang on a file that got here
    // some other way.
    assert!(n.project.validate().is_err());
    let scene = n.at(a, sec(25));
    assert_eq!(scene.sequence, a);
    assert!(TimelineIndex::new(&n.project, a).is_ok());
}

#[test]
fn a_compound_clip_whose_sequence_is_gone_draws_nothing() {
    let mut n = Nest::new();
    let (inner, iv, _) = n.sequence(1920, 1080);
    let file = n.file();
    n.clip(inner, iv, file, Time::ZERO, dur(4));
    let (outer, ov, _) = n.sequence(1920, 1080);
    nest_whole(&mut n, (outer, ov), inner);
    n.project.sequences.remove(&inner);
    assert!(n.at(outer, sec(1)).layers.is_empty());
}

// ----- audio ---------------------------------------------------------------------------------

#[test]
fn an_inner_clips_sound_comes_back_in_outer_time_with_the_enclosing_clip() {
    let mut n = Nest::new();
    let (inner, _, ia) = n.sequence(1920, 1080);
    let file = n.file();
    let sound = n.clip(inner, ia, file, sec(1), dur(2));
    let (outer, _, oa) = n.sequence(1920, 1080);
    // The compound clip sits on an audio track, where a clip's sound lives.
    let length = n.project.sequences[&inner].duration();
    let asset = n.compound(inner);
    let compound = n.clip(outer, oa, asset, sec(5), length);
    n.edit_clip(outer, oa, compound, |c| {
        c.audio.gain = cutweave_model::Animatable::Static(-6.0);
    });

    let segments = evaluate_audio(&n.project, outer, Time::ZERO, sec(20)).unwrap();
    assert_eq!(segments.len(), 1);
    let s = &segments[0];
    // The inner clip starts a second into the sequence, which the compound clip plays from
    // five seconds: six seconds on the outer timeline.
    assert_eq!(s.item, sound);
    assert_eq!(s.dst_start, sec(6));
    assert_eq!(s.dst_duration, dur(2));
    assert_eq!(s.src_start, Time::ZERO);
    // Its own gain is untouched; the compound clip's rides on top as a bus.
    assert_eq!(s.clip_gain_db, 0.0);
    assert_eq!(s.enclosing.len(), 1);
    assert_eq!(s.enclosing[0].item, compound);
    assert_eq!(s.enclosing[0].clip_start, sec(5));
    assert_eq!(*s.enclosing[0].gain.value_at(Time::ZERO), -6.0);
    // Mixed at the outer sequence's rate.
    assert_eq!(s.sample_rate, SampleRate::HZ_48_000);
}

#[test]
fn the_window_clips_the_inner_sound_to_the_compound_clip() {
    let mut n = Nest::new();
    let (inner, _, ia) = n.sequence(1920, 1080);
    let file = n.file();
    n.clip(inner, ia, file, Time::ZERO, dur(10));
    let (outer, _, oa) = n.sequence(1920, 1080);
    let asset = n.compound(inner);
    // Only the first four seconds of the inner sequence are played.
    n.clip(outer, oa, asset, sec(2), dur(4));

    let segments = evaluate_audio(&n.project, outer, Time::ZERO, sec(20)).unwrap();
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].dst_start, sec(2));
    assert_eq!(segments[0].dst_duration, dur(4));
    // Nothing before the compound clip, and nothing after it.
    assert!(
        evaluate_audio(&n.project, outer, Time::ZERO, sec(2))
            .unwrap()
            .is_empty()
    );
    assert!(
        evaluate_audio(&n.project, outer, sec(6), sec(20))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn two_levels_of_nesting_stack_their_envelopes_and_speeds() {
    let mut n = Nest::new();
    let (deep, _, da) = n.sequence(1920, 1080);
    let file = n.file();
    let sound = n.clip(deep, da, file, Time::ZERO, dur(8));
    let (middle, _, ma) = n.sequence(1920, 1080);
    let deep_asset = n.compound(deep);
    let mid_clip = n.clip(middle, ma, deep_asset, Time::ZERO, dur(8));
    n.edit_clip(middle, ma, mid_clip, |c| {
        c.speed = Speed::new(2, 1).unwrap();
        c.duration = dur(4);
    });
    let (outer, _, oa) = n.sequence(1920, 1080);
    let mid_asset = n.compound(middle);
    let outer_clip = n.clip(outer, oa, mid_asset, Time::ZERO, dur(4));

    let segments = evaluate_audio(&n.project, outer, Time::ZERO, sec(20)).unwrap();
    assert_eq!(segments.len(), 1);
    let s = &segments[0];
    assert_eq!(s.item, sound);
    // Eight seconds of sound at double speed is four on the outer timeline.
    assert_eq!(s.dst_start, Time::ZERO);
    assert_eq!(s.dst_duration, dur(4));
    assert_eq!(s.speed, (2, 1));
    // Both enclosing clips travel with it, outermost first.
    assert_eq!(
        s.enclosing.iter().map(|e| e.item).collect::<Vec<_>>(),
        vec![outer_clip, mid_clip]
    );
}

#[test]
fn a_reversed_compound_clip_plays_its_inner_sound_from_the_far_end() {
    let mut n = Nest::new();
    let (inner, _, ia) = n.sequence(1920, 1080);
    let file = n.file();
    n.clip(inner, ia, file, Time::ZERO, dur(4));
    let (outer, _, oa) = n.sequence(1920, 1080);
    let asset = n.compound(inner);
    let compound = n.clip(outer, oa, asset, Time::ZERO, dur(4));
    n.edit_clip(outer, oa, compound, |c| c.reverse = true);

    let segments = evaluate_audio(&n.project, outer, Time::ZERO, sec(10)).unwrap();
    assert_eq!(segments.len(), 1);
    let s = &segments[0];
    // The inner clip plays its media from zero for four seconds; reversed, the segment starts
    // at the end of that range and walks back, which is what `src_start` means for a reversed
    // segment.
    assert!(s.reverse);
    assert_eq!(s.src_start, sec(4));
    assert_eq!(s.dst_start, Time::ZERO);
    // Mapping a half-open range back through a reversed clip loses its last flick (1/705,600,000
    // of a second, which is a four-hundredth of a sample at 48 kHz), so the length is the clip's
    // to within that.
    assert!(
        (s.dst_duration.flicks() - dur(4).flicks()).abs() <= 1,
        "{} flicks",
        s.dst_duration.flicks()
    );
}

#[test]
fn the_same_window_gives_the_same_segments_however_often_it_is_asked_for() {
    let mut n = Nest::new();
    let (inner, _, ia) = n.sequence(1920, 1080);
    let file = n.file();
    n.clip(inner, ia, file, Time::ZERO, dur(3));
    n.clip(inner, ia, file, sec(4), dur(3));
    let (outer, _, oa) = n.sequence(1920, 1080);
    let asset = n.compound(inner);
    n.clip(outer, oa, asset, sec(1), dur(7));

    let once = evaluate_audio(&n.project, outer, Time::ZERO, sec(20)).unwrap();
    let twice = evaluate_audio(&n.project, outer, Time::ZERO, sec(20)).unwrap();
    assert_eq!(once.len(), 2);
    assert_eq!(once, twice);
}

#[test]
fn a_frozen_or_disabled_compound_clip_is_silent() {
    let mut n = Nest::new();
    let (inner, _, ia) = n.sequence(1920, 1080);
    let file = n.file();
    n.clip(inner, ia, file, Time::ZERO, dur(4));
    let (outer, _, oa) = n.sequence(1920, 1080);
    let asset = n.compound(inner);
    let compound = n.clip(outer, oa, asset, Time::ZERO, dur(4));
    n.edit_clip(outer, oa, compound, |c| {
        c.freeze = Some(cutweave_model::Freeze {
            at_source: Time::ZERO,
        });
    });
    assert!(
        evaluate_audio(&n.project, outer, Time::ZERO, sec(10))
            .unwrap()
            .is_empty()
    );
    n.edit_clip(outer, oa, compound, |c| {
        c.freeze = None;
        c.enabled = false;
    });
    assert!(
        evaluate_audio(&n.project, outer, Time::ZERO, sec(10))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_muted_inner_track_is_not_heard_through_a_compound_clip() {
    let mut n = Nest::new();
    let (inner, _, ia) = n.sequence(1920, 1080);
    let file = n.file();
    n.clip(inner, ia, file, Time::ZERO, dur(4));
    n.project
        .sequences
        .get_mut(&inner)
        .unwrap()
        .track_mut(&ia)
        .unwrap()
        .muted = true;
    let (outer, _, oa) = n.sequence(1920, 1080);
    let asset = n.compound(inner);
    n.clip(outer, oa, asset, Time::ZERO, dur(4));
    assert!(
        evaluate_audio(&n.project, outer, Time::ZERO, sec(10))
            .unwrap()
            .is_empty()
    );
}
