// SPDX-License-Identifier: GPL-3.0-or-later
//! Text items on the way to the compositor (WP-3A.05): evaluation, the render graph and the
//! items `render.frame` lists. The pixels are `gpu/text_tests.rs`'s. Font:
//! `cutweave-text/tests/fonts/BebasNeue-Regular.ttf` (OFL-1.1).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::many_single_char_names,
    clippy::assert_is_empty
)]

use std::sync::Arc;

use cutweave_model::text::{RichText, TextItem, TextStyle, TextStyleRef};
use cutweave_model::{
    Animatable, Duration, Interp, ItemId, Keyframe, Keyframes, Track, TrackId, TrackKind,
};
use cutweave_text::fonts::{FontDb, FontSource};

use crate::eval::{TimelineIndex, evaluate};
use crate::frame::{FrameError, FrameSource, VideoFrame};
use crate::graph::{GraphOptions, PassOp, Target, build};
use crate::inspect::{HiddenReason, frame_items};
use crate::scene::FrameRequest;
use crate::testkit::{ThreeClips, sec, three_clips};

const BEBAS: &[u8] = include_bytes!("../../cutweave-text/tests/fonts/BebasNeue-Regular.ttf");

/// Pictures from the three-clip source, fonts when `fonts` is set.
struct Source<'a> {
    pictures: &'a dyn FrameSource,
    fonts: Option<Arc<FontDb>>,
}

impl FrameSource for Source<'_> {
    fn frame(&self, request: &FrameRequest) -> Result<Arc<VideoFrame>, FrameError> {
        self.pictures.frame(request)
    }

    fn fonts(&self) -> Option<Arc<FontDb>> {
        self.fonts.clone()
    }
}

fn bebas() -> Arc<FontDb> {
    let mut db = FontDb::new();
    db.add_data(BEBAS.to_vec(), FontSource::Bundled).unwrap();
    Arc::new(db)
}

/// The three clips with a text track between the two video tracks: a title from 1 s to 5 s
/// whose opacity fades in from 0 at its start to 1 after 2 s.
fn with_title() -> (ThreeClips, ItemId, TrackId) {
    let mut fixture = three_clips(384, 216);
    let seq = fixture.seq;
    let (track, item) = (TrackId::from_u128(41), ItemId::from_u128(51));
    let mut text = TextItem::new(
        item,
        sec(1.0),
        Duration::from_secs(4).unwrap(),
        RichText::plain("Title"),
    );
    let mut style = TextStyle::default();
    style.font.family = "Bebas Neue".into();
    text.style = TextStyleRef::Inline {
        style: Box::new(style),
    };
    text.visual.opacity = Animatable::Keyframes(
        Keyframes::new(vec![
            Keyframe::new(sec(0.0), 0.0, Interp::Linear),
            Keyframe::new(sec(2.0), 1.0, Interp::Linear),
        ])
        .unwrap(),
    );
    let sequence = fixture.project.sequences.get_mut(&seq).unwrap();
    // `track_order` is top to bottom: V2 (the picture-in-picture), the title, V1.
    sequence.insert_track(1, Track::new(track, TrackKind::Text, "T1"));
    sequence
        .track_mut(&track)
        .unwrap()
        .items
        .insert(text.into());
    (fixture, item, track)
}

#[test]
fn a_text_track_evaluates_into_the_scene_with_its_keyframes() {
    let (f, item, track) = with_title();
    // Before it starts and after it ends: nothing.
    for t in [0.5, 5.5] {
        assert!(
            evaluate(&f.project, f.seq, sec(t))
                .unwrap()
                .texts
                .is_empty()
        );
    }
    // At 2 s (1 s in) the fade is half way, and the title sits between clip A (bottom) and the
    // picture-in-picture C (top): drawn after one layer.
    let scene = evaluate(&f.project, f.seq, sec(2.0)).unwrap();
    assert_eq!(scene.layers.len(), 2);
    let [text] = scene.texts.as_slice() else {
        panic!("{:?}", scene.texts)
    };
    assert_eq!((text.item, text.track, text.below), (item, track, 1));
    assert_eq!(text.time, sec(1.0));
    assert!((text.opacity - 0.5).abs() < 1e-9, "{}", text.opacity);
    // The indexed evaluation, which a preview runs every frame, is the same.
    let index = TimelineIndex::new(&f.project, f.seq).unwrap();
    for t in [0.5, 1.0, 2.0, 3.5, 5.5] {
        assert_eq!(
            index.evaluate(sec(t)),
            evaluate(&f.project, f.seq, sec(t)).unwrap(),
            "at {t} s"
        );
    }
    // A hidden track and a disabled item draw nothing.
    let mut hidden = f.project.clone();
    let seq = hidden.sequences.get_mut(&f.seq).unwrap();
    seq.track_mut(&track).unwrap().hidden = true;
    assert!(evaluate(&hidden, f.seq, sec(2.0)).unwrap().texts.is_empty());
    let mut disabled = f.project.clone();
    let seq = disabled.sequences.get_mut(&f.seq).unwrap();
    let mut changed = seq
        .track(&track)
        .unwrap()
        .items
        .get(&item)
        .unwrap()
        .as_text()
        .unwrap()
        .clone();
    changed.enabled = false;
    seq.track_mut(&track).unwrap().items.insert(changed.into());
    assert!(
        evaluate(&disabled, f.seq, sec(2.0))
            .unwrap()
            .texts
            .is_empty()
    );
}

#[test]
fn the_graph_keeps_the_stacking_order_of_titles_and_clips() {
    let (f, item, _) = with_title();
    let scene = evaluate(&f.project, f.seq, sec(2.0)).unwrap();
    let source = Source {
        pictures: &*f.source,
        fonts: Some(bebas()),
    };
    let graph = build(
        &scene,
        Target::rgba8(384, 216),
        &source,
        &GraphOptions::default(),
    )
    .unwrap();
    assert_eq!(graph.texts.len(), 1);
    let order: Vec<_> = graph
        .passes
        .iter()
        .filter_map(|p| match &p.op {
            PassOp::Composite(c) => Some(c.item),
            _ => None,
        })
        .collect();
    assert_eq!(
        order,
        vec![Some(f.a), Some(item), Some(f.c)],
        "bottom to top: clip A, the title, the picture-in-picture"
    );
    // The text pass reads nothing and writes the texture the title's composite reads.
    let text = graph
        .passes
        .iter()
        .find(|p| matches!(p.op, PassOp::Text(_)))
        .unwrap();
    assert!(text.inputs.is_empty());
    let composite = graph
        .passes
        .iter()
        .find(|p| matches!(&p.op, PassOp::Composite(c) if c.item == Some(item)))
        .unwrap();
    assert_eq!(composite.inputs[1], text.output);

    // The listing of what is on screen has it, between the two clips, top first.
    let (visible, hidden) = frame_items(&scene, &graph);
    let ids: Vec<_> = visible.iter().map(|v| v.item).collect();
    assert_eq!(ids, vec![f.c, item, f.a]);
    assert!(hidden.is_empty());
    let title = &visible[1];
    assert_eq!(title.media, None);
    assert!((title.opacity - 0.5).abs() < 1e-9);
    // Its rectangle is the text box, around the centre of the 384 x 216 image.
    let (cx, cy) = (
        title.rect.x + title.rect.width / 2,
        title.rect.y + title.rect.height / 2,
    );
    assert!(
        cx.abs_diff(192) < 4 && cy.abs_diff(108) < 4,
        "{:?}",
        title.rect
    );
    assert!(
        title.rect.width > 20 && title.rect.height > 10,
        "{:?}",
        title.rect
    );

    // The same graph twice is the same graph (the pass key follows the content).
    let again = build(
        &scene,
        Target::rgba8(384, 216),
        &source,
        &GraphOptions::default(),
    )
    .unwrap();
    assert_eq!(graph.output_key(), again.output_key());
}

#[test]
fn without_fonts_a_title_is_unavailable_not_silently_missing() {
    let (f, item, _) = with_title();
    let scene = evaluate(&f.project, f.seq, sec(2.0)).unwrap();
    let source = Source {
        pictures: &*f.source,
        fonts: None,
    };
    let graph = build(
        &scene,
        Target::rgba8(384, 216),
        &source,
        &GraphOptions::default(),
    )
    .unwrap();
    assert!(graph.texts.is_empty());
    assert!(graph.missing.iter().any(|(i, _)| *i == item));
    let (visible, hidden) = frame_items(&scene, &graph);
    assert_eq!(visible.len(), 2);
    assert_eq!(hidden.len(), 1);
    assert_eq!(
        (hidden[0].item, hidden[0].reason),
        (item, HiddenReason::Unavailable)
    );
}

#[test]
fn a_transparent_title_is_culled_and_listed_as_transparent() {
    let (f, item, track) = with_title();
    // At its first frame the fade is at 0.
    let scene = evaluate(&f.project, f.seq, sec(1.0)).unwrap();
    assert_eq!(scene.texts[0].opacity, 0.0);
    let source = Source {
        pictures: &*f.source,
        fonts: Some(bebas()),
    };
    let graph = build(
        &scene,
        Target::rgba8(384, 216),
        &source,
        &GraphOptions::default(),
    )
    .unwrap();
    assert!(graph.texts.is_empty());
    let (_, hidden) = frame_items(&scene, &graph);
    assert_eq!(
        hidden
            .iter()
            .map(|h| (h.item, h.track, h.reason))
            .collect::<Vec<_>>(),
        vec![(item, track, HiddenReason::Transparent)]
    );
}

#[test]
fn the_item_transform_places_the_text_box() {
    use crate::text::resolve;
    let (f, _, _) = with_title();
    let mut scene = evaluate(&f.project, f.seq, sec(3.0)).unwrap();
    let fonts = bebas();
    // Default placement: the text box's middle is the canvas middle.
    let at = |layer: &crate::scene::TextLayer, size: (u32, u32)| {
        let input = resolve(layer, (384, 216), size, &fonts).unwrap();
        let [x, y, w, h] = input.text_box;
        let [a, b, c, d, tx, ty] = input.matrix;
        let mid = (x + w / 2.0, y + h / 2.0);
        (
            a * mid.0 + c * mid.1 + tx,
            b * mid.0 + d * mid.1 + ty,
            input,
        )
    };
    let layer = &mut scene.texts[0];
    let (mx, my, input) = at(layer, (384, 216));
    assert!(
        (mx - 192.0).abs() < 0.01 && (my - 108.0).abs() < 0.01,
        "{mx} {my}"
    );
    // The same frame at twice the output size: everything doubles (the pass draws at the
    // output's own resolution).
    let (bx, by, big) = at(layer, (768, 432));
    assert!((bx - 384.0).abs() < 0.01 && (by - 216.0).abs() < 0.01);
    assert!((big.matrix[0] / input.matrix[0] - 2.0).abs() < 1e-5);
    // Position moves it in canvas units; rotation and scale act about the anchor.
    layer.transform.position = cutweave_model::Vec2::new(0.25, -0.25);
    layer.transform.rotation_deg = 90.0;
    layer.transform.scale = cutweave_model::Vec2::new(2.0, 2.0);
    let (px, py, turned) = at(layer, (384, 216));
    assert!(
        (px - 288.0).abs() < 0.01 && (py - 54.0).abs() < 0.01,
        "{px} {py}"
    );
    assert!(turned.matrix[0].abs() < 1e-4 && (turned.matrix[1] - 2.0).abs() < 1e-4);
    // The same input twice has the same hash; another position does not.
    let (_, _, again) = at(layer, (384, 216));
    assert_eq!(turned.hash, again.hash);
    assert_ne!(turned.hash, input.hash);
}
