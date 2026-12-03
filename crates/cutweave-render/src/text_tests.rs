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

/// #429: a font set with no face in it (the system scan has not published yet, on a build
/// without the bundled set) is no font set: the title is listed as unavailable, not as
/// offscreen.
#[test]
fn an_empty_font_set_makes_a_title_unavailable_not_offscreen() {
    let (f, item, _) = with_title();
    let scene = evaluate(&f.project, f.seq, sec(2.0)).unwrap();
    let source = Source {
        pictures: &*f.source,
        fonts: Some(Arc::new(FontDb::new())),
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
            .map(|h| (h.item, h.reason))
            .collect::<Vec<_>>(),
        vec![(item, HiddenReason::Unavailable)]
    );
}

/// #376: a text item's crop and flip are evaluated like a clip's, keyframes included, by both
/// evaluations.
#[test]
fn crop_and_flip_of_a_text_item_are_evaluated_and_animate() {
    let (mut f, item, track) = with_title();
    let seq = f.project.sequences.get_mut(&f.seq).unwrap();
    let mut text = seq
        .track(&track)
        .unwrap()
        .items
        .get(&item)
        .unwrap()
        .as_text()
        .unwrap()
        .clone();
    // The right edge wipes in over the first two seconds of the item; it is mirrored.
    text.visual.crop.right = Animatable::Keyframes(
        Keyframes::new(vec![
            Keyframe::new(sec(0.0), 1.0, Interp::Linear),
            Keyframe::new(sec(2.0), 0.0, Interp::Linear),
        ])
        .unwrap(),
    );
    text.visual.crop.top = Animatable::Static(0.25);
    text.visual.flip.horizontal = Animatable::Static(true);
    seq.track_mut(&track).unwrap().items.insert(text.into());
    let index = TimelineIndex::new(&f.project, f.seq).unwrap();
    for (t, right) in [(1.5, 0.75), (2.0, 0.5), (2.5, 0.25), (4.0, 0.0)] {
        let scene = evaluate(&f.project, f.seq, sec(t)).unwrap();
        let layer = &scene.texts[0];
        assert!(
            (layer.crop.right - right).abs() < 1e-9,
            "at {t} s: {:?}",
            layer.crop
        );
        assert!((layer.crop.top - 0.25).abs() < 1e-12);
        assert_eq!((layer.crop.left, layer.crop.bottom), (0.0, 0.0));
        assert!(layer.flip.horizontal && !layer.flip.vertical);
        assert_eq!(index.evaluate(sec(t)), scene, "at {t} s");
    }
}

/// #376: the flip mirrors the item about its text box's centre before placing it (so it stays
/// where it is), and the crop is what it leaves of the picture: nothing cut by default, the
/// cut fractions of everything drawn, nothing left when it meets itself.
#[test]
fn a_flip_mirrors_about_the_box_and_a_crop_cuts_fractions_of_the_picture() {
    use crate::text::{NO_CLIP, resolve};
    let (f, _, _) = with_title();
    let scene = evaluate(&f.project, f.seq, sec(3.0)).unwrap();
    let fonts = bebas();
    let mut layer = scene.texts[0].clone();
    let plain = resolve(&layer, (384, 216), (384, 216), &fonts).unwrap();
    assert_eq!(plain.clip, [-NO_CLIP, -NO_CLIP, NO_CLIP, NO_CLIP]);
    let to_out = |m: [f32; 6], p: (f32, f32)| {
        (
            m[0] * p.0 + m[2] * p.1 + m[4],
            m[1] * p.0 + m[3] * p.1 + m[5],
        )
    };

    layer.flip.horizontal = true;
    let flipped = resolve(&layer, (384, 216), (384, 216), &fonts).unwrap();
    let [x, y, w, h] = plain.text_box;
    // The box's corners swap sides; its centre does not move.
    let (l, r) = (
        to_out(plain.matrix, (x, y)),
        to_out(flipped.matrix, (x + w, y)),
    );
    assert!(
        (l.0 - r.0).abs() < 1e-3 && (l.1 - r.1).abs() < 1e-3,
        "{l:?} {r:?}"
    );
    let mid = (x + w / 2.0, y + h / 2.0);
    let (a, b) = (to_out(plain.matrix, mid), to_out(flipped.matrix, mid));
    assert!((a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3);
    // A mirror: the determinant changes sign, the scale does not.
    let det = |m: [f32; 6]| m[0] * m[3] - m[1] * m[2];
    assert!(det(plain.matrix) > 0.0);
    assert!((det(flipped.matrix) + det(plain.matrix)).abs() < 1e-4);
    assert_ne!(flipped.hash, plain.hash);
    layer.flip.vertical = true;
    let both = resolve(&layer, (384, 216), (384, 216), &fonts).unwrap();
    let c = to_out(both.matrix, (x + w, y + h));
    assert!((c.0 - l.0).abs() < 1e-3 && (c.1 - l.1).abs() < 1e-3);
    layer.flip = crate::scene::Flip::default();

    // Half of the left cut: the clip's left edge is half way across the picture, which holds
    // the text box; the other edges cut nothing.
    layer.crop.left = 0.5;
    let cropped = resolve(&layer, (384, 216), (384, 216), &fonts).unwrap();
    let [x0, y0, x1, y1] = cropped.clip;
    assert_eq!((y0, x1, y1), (-NO_CLIP, NO_CLIP, NO_CLIP));
    assert!(x0 > x && x0 < x + w, "{x0} in {x}..{}", x + w);
    // A crop that meets itself leaves nothing to draw.
    layer.crop.right = 0.5;
    assert!(resolve(&layer, (384, 216), (384, 216), &fonts).is_none());
    // Out of range and non-finite edges are clamped, as a picture's are.
    layer.crop = crate::scene::Crop {
        left: -3.0,
        top: f64::NAN,
        right: 0.0,
        bottom: 0.0,
    };
    assert_eq!(
        resolve(&layer, (384, 216), (384, 216), &fonts)
            .unwrap()
            .clip,
        plain.clip
    );
}

/// #376: `render.frame` lists a cropped title with the part of its box the crop leaves.
#[test]
fn a_cropped_title_is_listed_with_what_the_crop_leaves() {
    let (f, item, _) = with_title();
    let mut scene = evaluate(&f.project, f.seq, sec(3.0)).unwrap();
    let source = Source {
        pictures: &*f.source,
        fonts: Some(bebas()),
    };
    let rect = |scene: &crate::scene::SceneDescription| {
        let graph = build(
            scene,
            Target::rgba8(384, 216),
            &source,
            &GraphOptions::default(),
        )
        .unwrap();
        let (visible, _) = frame_items(scene, &graph);
        visible.into_iter().find(|v| v.item == item).unwrap().rect
    };
    let whole = rect(&scene);
    scene.texts[0].crop.right = 0.5;
    let half = rect(&scene);
    assert_eq!(
        (half.x, half.y, half.height),
        (whole.x, whole.y, whole.height)
    );
    assert!(
        half.width < whole.width && half.width > 0,
        "{half:?} of {whole:?}"
    );
}
