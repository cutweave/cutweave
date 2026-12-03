// SPDX-License-Identifier: GPL-3.0-or-later
//! Timeline evaluation: `(project snapshot, sequence, t) → SceneDescription` (arch §8).
//!
//! A pure function of its inputs: no I/O, no clock, no randomness, no state between calls.
//! Iteration order follows the model's ordered maps, so equal inputs give identical output.
//!
//! Rules (all per track, walking `track_order`):
//!
//! * A clip is active at `t` when `start <= t < start + duration` (end exclusive).
//! * Video: video tracks that are not hidden; enabled clips whose media exists and has pictures
//!   (video or still image). Layers are ordered bottom first.
//! * Audio: audio tracks only (a clip's sound lives on its own audio track; linked video clips
//!   are silent), not muted, honouring solo; enabled clips whose media has sound.
//! * **Compound clips** (`sequence_ref` media, WP-2B.04) are evaluated recursively: the inner
//!   sequence is evaluated at the clip's source time (so the outer clip's speed, reverse and
//!   freeze carry inwards) and the resulting scene hangs off the layer as [`Layer::inner`], for
//!   the compositor to draw to its own canvas and place like a decoded frame. Audio nests the
//!   same way in [`evaluate_audio`], where the inner clips' sound comes back as ordinary
//!   segments carrying the enclosing clips' envelopes. Nesting is bounded by
//!   [`MAX_COMPOUND_DEPTH`]: a chain longer than that draws and plays nothing instead of
//!   recursing, so even a document that slipped past validation with a cycle in it evaluates in
//!   finite time. Depth alone is not enough, because compound clips multiply: a frame also draws
//!   at most [`MAX_COMPOUND_SCENES`] nested canvases, and a compound clip past that budget draws
//!   and plays nothing. Both limits are backstops — [`Project::violations`] refuses such a
//!   document at load, and the commands refuse to build one — so a valid project never meets
//!   them.
//! * Source time is the model's one mapping, [`SourceMap::at`] of the time since the clip start
//!   (`cutweave_model::source_time`, WP-2D.01): speed, reverse and freeze frames. Freeze frames
//!   are silent.
//! * Visual properties (transform, opacity, crop, flip; keyframes §6 and §7) are evaluated by
//!   the keyframe core at the item-relative time `t − start` (so speed and slips never move
//!   them) and clamped to each property's evaluation range ([`PropId`]'s registry: opacity and
//!   crop edges to `0..=1`, scale to `≥ 0`), then sanitized (a non-finite number falls back to
//!   the identity) so the compositor never sees NaN. The blend mode is static. Values stay
//!   `f64` here; they become `f32` only at the GPU boundary.
//! * The background fill (WP-2B.02; [`crate::backdrop`]) is static. A blur names the layer it
//!   blurs: the lowest one showing, or the one on the main track (the magnetic track; without
//!   one, the lowest video track). With no such layer at `t`, or an image that is gone or is
//!   not a still, the scene has no fill and the colour shows.
//! * Anything that cannot be resolved (missing media, unrepresentable time) skips that clip
//!   instead of failing: evaluation of a valid project never panics and never errors on content.
//!
//! **Repeated evaluation** (the preview render thread, arch §10): [`TimelineIndex`] flattens a
//! sequence once per document revision into sorted arrays, and
//! [`TimelineIndex::evaluate_into`] then fills a reused [`SceneDescription`] with exactly
//! [`evaluate`]'s result and no heap allocation (the model's persistent trees allocate cursor
//! stacks when walked once a track outgrows one node).

use std::sync::Arc;

use cutweave_model::{
    Animatable, BackgroundFill, BackgroundFit, BlurSource, Clip, Color, Duration, FrameRate, Item,
    MAX_COMPOUND_DEPTH, MAX_COMPOUND_SCENES, MediaAsset, MediaKind, Project, PropId, Sequence,
    SequenceId, SourceMap, StreamKind, TextItem, Time, Track, TrackId, TrackKind, Vec2,
    VisualProps,
};

use crate::scene::{
    AudioActivation, AudioSegment, BackgroundNode, Crop, Enclosing, Flip, FrameRequest, Layer,
    LayerTransform, SceneDescription, TextLayer,
};

/// Why a sequence could not be evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EvalError {
    /// The project has no sequence with this ID.
    UnknownSequence(SequenceId),
}

impl core::fmt::Display for EvalError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            EvalError::UnknownSequence(id) => write!(f, "unknown sequence {id}"),
        }
    }
}

impl core::error::Error for EvalError {}

/// A scene of `sequence` at `t` with no layers or audio yet.
fn empty_scene(seq: SequenceId, sequence: &Sequence, t: Time) -> SceneDescription {
    let format = &sequence.format;
    SceneDescription {
        sequence: seq,
        time: t,
        width: format.width,
        height: format.height,
        frame_rate: format.frame_rate,
        background: format.background,
        background_node: None,
        layers: Vec::new(),
        texts: Vec::new(),
        audio: Vec::new(),
    }
}

/// Evaluates sequence `seq` of `project` at sequence time `t`.
///
/// Times outside all content yield an empty scene (background only), never an error; an unknown
/// sequence is the only failure.
pub fn evaluate(
    project: &Project,
    seq: SequenceId,
    t: Time,
) -> Result<SceneDescription, EvalError> {
    let mut budget = MAX_COMPOUND_SCENES;
    evaluate_at_depth(project, seq, t, 1, &mut budget)
}

/// [`evaluate`] at nesting level `depth` (1 for the sequence the caller asked for), with `left`
/// the nested canvases this frame may still draw ([`MAX_COMPOUND_SCENES`]).
fn evaluate_at_depth(
    project: &Project,
    seq: SequenceId,
    t: Time,
    depth: usize,
    budget: &mut usize,
) -> Result<SceneDescription, EvalError> {
    let sequence = project
        .sequences
        .get(&seq)
        .ok_or(EvalError::UnknownSequence(seq))?;
    let mut scene = empty_scene(seq, sequence, t);

    // `track_order` is top to bottom; compositing order is bottom first.
    for track in sequence
        .track_order
        .iter()
        .rev()
        .filter_map(|id| sequence.tracks.get(id))
    {
        if track.hidden {
            continue;
        }
        if track.kind == TrackKind::Text {
            if let Some(Item::Text(text)) = track.items.at(t)
                && let Some(layer) =
                    text_layer_at(&Arc::new(text.clone()), track.id, scene.layers.len(), t)
            {
                scene.texts.push(layer);
            }
            continue;
        }
        if track.kind != TrackKind::Video {
            continue;
        }
        if let Some(Item::Clip(clip)) = track.items.at(t)
            && let Some(mut layer) = layer_at(media_of(project, clip), track.id, clip, t)
            && nest_scene(project, clip, &mut layer, depth, budget)
        {
            scene.layers.push(layer);
        }
    }
    scene.background_node = node_at(fill_of(project, sequence).as_ref(), &scene.layers);

    let solo = any_solo(sequence);
    for track in sequence.tracks_in_order() {
        if !audible(track, solo) {
            continue;
        }
        if let Some(Item::Clip(clip)) = track.items.at(t)
            && let Some(a) = activation_at(media_of(project, clip), track, clip, t)
        {
            scene.audio.push(a);
        }
    }
    Ok(scene)
}

/// A sequence's background fill resolved against the project (once per document revision).
#[derive(Clone, Debug)]
enum Fill {
    /// Blur the layer on track `main`, or the lowest layer when `None`.
    Blur {
        main: Option<TrackId>,
        radius: f64,
        dim: f64,
    },
    Image {
        request: FrameRequest,
        fit: BackgroundFit,
    },
    Transparent,
}

/// The fill of `sequence`, if it has one that can draw.
fn fill_of(project: &Project, sequence: &Sequence) -> Option<Fill> {
    match sequence.format.background_fill.as_ref()? {
        BackgroundFill::Transparent => Some(Fill::Transparent),
        BackgroundFill::Blur {
            source,
            radius,
            dim,
        } => {
            let main = match source {
                BlurSource::Below => None,
                BlurSource::MainTrack => Some(main_track(sequence)?),
            };
            Some(Fill::Blur {
                main,
                radius: finite(*radius, 0.0).clamp(0.0, 1.0),
                dim: finite(*dim, 0.0).clamp(0.0, 1.0),
            })
        }
        BackgroundFill::Image { media, fit } => {
            let asset = project.media.get(media)?;
            if asset.kind != MediaKind::Image {
                return None;
            }
            let stream = first_stream(asset, StreamKind::Video);
            Some(Fill::Image {
                request: FrameRequest {
                    media: *media,
                    stream: stream.map(|s| s.index),
                    source_time: Time::ZERO,
                    source_size: stream.and_then(|s| Some((s.width?, s.height?))),
                    rotation: asset.probe.rotation,
                    color: asset.probe.color.clone(),
                    still: true,
                    proxy: false,
                    drawn_long_edge: None,
                },
                fit: *fit,
            })
        }
    }
}

/// The main track of `sequence` for a blurred background: the magnetic track, else the lowest
/// video track.
fn main_track(sequence: &Sequence) -> Option<TrackId> {
    let (mut magnetic, mut lowest) = (None, None);
    for track in sequence
        .tracks_in_order()
        .filter(|t| t.kind == TrackKind::Video)
    {
        lowest = Some(track.id);
        if track.magnetic && magnetic.is_none() {
            magnetic = Some(track.id);
        }
    }
    magnetic.or(lowest)
}

/// The background node of a scene with `layers` (bottom first). No heap allocation.
fn node_at(fill: Option<&Fill>, layers: &[Layer]) -> Option<BackgroundNode> {
    match fill? {
        Fill::Transparent => Some(BackgroundNode::Transparent),
        Fill::Image { request, fit } => Some(BackgroundNode::Image {
            request: request.clone(),
            fit: *fit,
        }),
        Fill::Blur { main, radius, dim } => {
            let layer = match main {
                None => (!layers.is_empty()).then_some(0)?,
                Some(track) => layers.iter().position(|l| l.track == *track)?,
            };
            Some(BackgroundNode::Blur {
                layer,
                radius: *radius,
                dim: *dim,
            })
        }
    }
}

/// One item of an [`IndexedTrack`].
#[derive(Clone, Debug)]
struct Entry {
    start: Time,
    /// `start + duration` in wide integers (an invalid document may overflow `Time`).
    end: i128,
    /// The clip and its media ([`media_of`]) when the item is a clip.
    clip: Option<(Clip, Option<MediaAsset>)>,
    /// The inner sequence indexed, when the clip is a compound one that may still nest.
    inner: Option<Box<TimelineIndex>>,
    /// The item, when it is a text item (shared with the layers drawn from it).
    text: Option<Arc<TextItem>>,
}

/// A track's items in `(start, id)` order, with what evaluation reads of them.
#[derive(Clone, Debug)]
struct IndexedTrack {
    id: TrackId,
    /// A text track: its items draw titles, not pictures.
    text: bool,
    gain: Animatable<f64>,
    entries: Vec<Entry>,
}

impl IndexedTrack {
    fn new(project: &Project, track: &Track, depth: usize, budget: &mut usize) -> IndexedTrack {
        let entries = track
            .items
            .iter()
            .map(|item| Entry {
                start: item.start(),
                end: i128::from(item.start().flicks()) + i128::from(item.duration().flicks()),
                clip: match item {
                    Item::Clip(clip) => Some((clip.clone(), media_of(project, clip).cloned())),
                    _ => None,
                },
                text: match item {
                    Item::Text(text) => Some(Arc::new(text.clone())),
                    _ => None,
                },
                // A compound clip's inner sequence is indexed once, with the item, so that
                // evaluating a frame of the outer timeline costs no more lookups than its own
                // items do. Past the depth limit nothing is indexed and the layer is dropped.
                inner: match item {
                    Item::Clip(clip) if depth < MAX_COMPOUND_DEPTH && *budget > 0 => project
                        .compound_target(clip.media)
                        .and_then(|inner| {
                            *budget -= 1;
                            TimelineIndex::at_depth(project, inner, depth + 1, budget).ok()
                        })
                        .map(Box::new),
                    _ => None,
                },
            })
            .collect();
        IndexedTrack {
            id: track.id,
            text: track.kind == TrackKind::Text,
            gain: track.gain.clone(),
            entries,
        }
    }

    /// The item playing at `t`, as `TrackItems::at` finds it: the last one (in `(start, id)`
    /// order) starting at or before `t`, if `t` is before its end.
    fn at(&self, t: Time) -> Option<&Entry> {
        let after = self.entries.partition_point(|e| e.start <= t);
        let entry = self.entries.get(after.checked_sub(1)?)?;
        (i128::from(t.flicks()) < entry.end).then_some(entry)
    }
}

/// A sequence flattened for repeated evaluation (see the module docs): build it when the
/// document changes, then [`evaluate_into`](TimelineIndex::evaluate_into) any number of times.
#[derive(Clone, Debug)]
pub struct TimelineIndex {
    sequence: SequenceId,
    width: u32,
    height: u32,
    frame_rate: FrameRate,
    background: Color,
    fill: Option<Fill>,
    /// Visible video and text tracks, bottom first.
    video: Vec<IndexedTrack>,
    /// Audible audio tracks (mute and solo applied), top first.
    audio: Vec<IndexedTrack>,
}

impl TimelineIndex {
    /// Indexes sequence `seq` of `project` (allocates; once per document revision).
    pub fn new(project: &Project, seq: SequenceId) -> Result<TimelineIndex, EvalError> {
        let mut budget = MAX_COMPOUND_SCENES;
        TimelineIndex::at_depth(project, seq, 1, &mut budget)
    }

    /// [`TimelineIndex::new`] at nesting level `depth`: the inner sequences of compound clips
    /// are indexed with them, down to [`MAX_COMPOUND_DEPTH`].
    fn at_depth(
        project: &Project,
        seq: SequenceId,
        depth: usize,
        budget: &mut usize,
    ) -> Result<TimelineIndex, EvalError> {
        let sequence = project
            .sequences
            .get(&seq)
            .ok_or(EvalError::UnknownSequence(seq))?;
        let format = &sequence.format;
        let video = sequence
            .track_order
            .iter()
            .rev()
            .filter_map(|id| sequence.tracks.get(id))
            .filter(|track| {
                matches!(track.kind, TrackKind::Video | TrackKind::Text) && !track.hidden
            })
            .map(|track| IndexedTrack::new(project, track, depth, budget))
            .collect();
        let solo = any_solo(sequence);
        let audio = sequence
            .tracks_in_order()
            .filter(|track| audible(track, solo))
            .map(|track| IndexedTrack::new(project, track, depth, budget))
            .collect();
        Ok(TimelineIndex {
            sequence: seq,
            width: format.width,
            height: format.height,
            frame_rate: format.frame_rate,
            background: format.background,
            fill: fill_of(project, sequence),
            video,
            audio,
        })
    }

    /// The indexed sequence.
    #[must_use]
    pub fn sequence(&self) -> SequenceId {
        self.sequence
    }

    /// The scene at `t`: the same as [`evaluate`] on the indexed project.
    #[must_use]
    pub fn evaluate(&self, t: Time) -> SceneDescription {
        let mut scene = SceneDescription {
            sequence: self.sequence,
            time: t,
            width: self.width,
            height: self.height,
            frame_rate: self.frame_rate,
            background: self.background,
            background_node: None,
            layers: Vec::new(),
            texts: Vec::new(),
            audio: Vec::new(),
        };
        self.evaluate_into(t, &mut scene);
        scene
    }

    /// [`TimelineIndex::evaluate`] into `scene`, replacing its content and reusing its
    /// vectors: no heap allocation once they have grown to the most layers and sounds seen.
    ///
    /// A compound clip is the one exception: its inner scene is built fresh for the frame, so a
    /// timeline holding one allocates per frame, bounded by the nesting depth and the inner
    /// layer counts. Reusing those scenes needs a pool the compositor does not have yet.
    ///
    /// The nested-canvas budget ([`MAX_COMPOUND_SCENES`]) is spent here when the index is built
    /// rather than per frame, so the index holds at most that many nested sequences however
    /// often it is evaluated. For every document [`Project::violations`] accepts the budget is
    /// never reached and this is [`evaluate`]'s result exactly; past it the two may keep
    /// different compound clips, which only a document that is refused at load can reach.
    pub fn evaluate_into(&self, t: Time, scene: &mut SceneDescription) {
        scene.sequence = self.sequence;
        scene.time = t;
        scene.width = self.width;
        scene.height = self.height;
        scene.frame_rate = self.frame_rate;
        scene.background = self.background;
        scene.layers.clear();
        scene.texts.clear();
        scene.audio.clear();
        for track in &self.video {
            if track.text {
                if let Some(entry) = track.at(t)
                    && let Some(text) = &entry.text
                    && let Some(layer) = text_layer_at(text, track.id, scene.layers.len(), t)
                {
                    scene.texts.push(layer);
                }
                continue;
            }
            if let Some(entry) = track.at(t)
                && let Some((clip, media)) = &entry.clip
                && let Some(mut layer) = layer_at(media.as_ref(), track.id, clip, t)
            {
                let compound = media
                    .as_ref()
                    .is_some_and(|m| m.kind == MediaKind::SequenceRef);
                match (compound, entry.inner.as_ref()) {
                    (false, _) => scene.layers.push(layer),
                    (true, Some(index)) => {
                        let sub = index.evaluate(layer.request.source_time);
                        layer.request.source_size = Some((sub.width, sub.height));
                        layer.inner = Some(Box::new(sub));
                        scene.layers.push(layer);
                    }
                    // A compound clip whose sequence is gone, or that nests too deep: nothing
                    // to draw.
                    (true, None) => {}
                }
            }
        }
        scene.background_node = node_at(self.fill.as_ref(), &scene.layers);
        for track in &self.audio {
            if let Some(Entry {
                clip: Some((clip, media)),
                ..
            }) = track.at(t)
                && let Some(a) =
                    activation_on(media.as_ref(), (track.id, track.gain.eval(t)), clip, t)
            {
                scene.audio.push(a);
            }
        }
    }
}

/// The audible stretches of clips within the timeline range `[start, end)`, in track order
/// (top to bottom) then start order. Shared by the mixer (WP-1G).
///
/// A compound clip contributes the inner sequence's own segments, lifted onto this timeline and
/// carrying the compound clip in their [`AudioSegment::enclosing`] chain: the mixer plays them
/// as ordinary voices and multiplies the enclosing envelopes over them, which is what a bus
/// feeding the compound clip would give (mixing is linear, these are scalar gains).
///
/// Lifting a segment through a compound clip inverts that clip's source mapping, which rounds:
/// a lifted edge can sit one flick from where exact arithmetic would put it, per level of
/// nesting. A flick is 1/705,600,000 of a second, so at any sample rate the mixer supports this
/// is far inside one sample and the sample the edge lands on is the same.
pub fn evaluate_audio(
    project: &Project,
    seq: SequenceId,
    start: Time,
    end: Time,
) -> Result<Vec<AudioSegment>, EvalError> {
    let rate = project
        .sequences
        .get(&seq)
        .ok_or(EvalError::UnknownSequence(seq))?
        .format
        .sample_rate;
    let mut out = Vec::new();
    let mut budget = MAX_COMPOUND_SCENES;
    collect_audio(project, seq, start, end, 1, &mut budget, &mut out)?;
    // Everything is mixed at the rate of the sequence asked for, however deep it came from.
    for segment in &mut out {
        segment.sample_rate = rate;
    }
    Ok(out)
}

/// [`evaluate_audio`] of `seq` at nesting level `depth`, in `seq`'s own time. `budget` is the
/// nested mixes this window may still gather ([`MAX_COMPOUND_SCENES`]).
fn collect_audio(
    project: &Project,
    seq: SequenceId,
    start: Time,
    end: Time,
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<AudioSegment>,
) -> Result<(), EvalError> {
    let sequence = project
        .sequences
        .get(&seq)
        .ok_or(EvalError::UnknownSequence(seq))?;
    let solo = any_solo(sequence);
    if end <= start {
        return Ok(());
    }
    for track in sequence.tracks_in_order() {
        if !audible(track, solo) {
            continue;
        }
        for item in track.items.overlapping(start, end) {
            let Item::Clip(clip) = item else { continue };
            match compound_lift(project, clip, depth, budget) {
                Some(lift) => lift_audio(project, &lift, track, (start, end), depth, budget, out)?,
                None => {
                    if let Some(segment) = segment_in(project, sequence, track, clip, start, end) {
                        out.push(segment);
                    }
                }
            }
        }
    }
    Ok(())
}

/// A compound clip's placement of its inner sequence on this timeline: the inverse of the
/// clip's own source mapping ([`SourceMap`]).
struct Lift<'a> {
    clip: &'a Clip,
    inner: SequenceId,
    map: SourceMap,
}

/// The lift of `clip`, when it is a compound clip whose sound this level should gather: an
/// enabled clip with a live inner sequence, not frozen (a freeze frame is silent, as for any
/// clip), and not past the nesting limit.
fn compound_lift<'a>(
    project: &Project,
    clip: &'a Clip,
    depth: usize,
    budget: &mut usize,
) -> Option<Lift<'a>> {
    let asset = project.media.get(&clip.media)?;
    if asset.kind != MediaKind::SequenceRef {
        return None;
    }
    let inner = project.compound_target(clip.media)?;
    if !clip.enabled || clip.freeze.is_some() || depth >= MAX_COMPOUND_DEPTH || *budget == 0 {
        return None;
    }
    *budget -= 1;
    Some(Lift {
        clip,
        inner,
        map: SourceMap::of(clip),
    })
}

impl Lift<'_> {
    /// Inner sequence time at item time `offset` into the compound clip.
    fn inner_at(&self, offset: i64) -> Option<i64> {
        self.map.at(offset)
    }

    /// This timeline's time at which the compound clip plays inner time `inner`, clamped to the
    /// clip's own extent: the inverse of [`Lift::inner_at`] up to a flick of rounding.
    fn outer_at(&self, inner: i64) -> i64 {
        let moved = inner.saturating_sub(self.map.source_in);
        let along = if self.map.reverse {
            (self.map.span() - 1).max(0) - moved
        } else {
            moved
        };
        let offset = self.map.speed.timeline(along).clamp(0, self.map.len);
        self.clip.start.flicks().saturating_add(offset)
    }

    /// `[start, end)` of this timeline turned into the inner window to gather, and the extent
    /// the lifted segments are clipped to.
    fn window(&self, start: Time, end: Time) -> Option<(Time, Time, i64, i64)> {
        let clip_end = self.clip.start.flicks().saturating_add(self.map.len);
        let from = start.flicks().max(self.clip.start.flicks());
        let to = end.flicks().min(clip_end);
        if to <= from {
            return None;
        }
        let a = self.inner_at(from - self.clip.start.flicks())?;
        // The last flick of the window, so a reversed clip's window is not empty.
        let b = self.inner_at(to - 1 - self.clip.start.flicks())?;
        let (lo, hi) = (a.min(b), a.max(b).saturating_add(1));
        Some((
            Time::from_flicks(lo).ok()?,
            Time::from_flicks(hi).ok()?,
            from,
            to,
        ))
    }
}

/// Gathers the inner sequence's segments through `lift` and adds them to `out` in this
/// timeline's time.
fn lift_audio(
    project: &Project,
    lift: &Lift<'_>,
    track: &Track,
    (start, end): (Time, Time),
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<AudioSegment>,
) -> Result<(), EvalError> {
    let Some((inner_start, inner_end, from, to)) = lift.window(start, end) else {
        return Ok(());
    };
    let mut inner = Vec::new();
    collect_audio(
        project,
        lift.inner,
        inner_start,
        inner_end,
        depth + 1,
        budget,
        &mut inner,
    )?;
    let clip = lift.clip;
    let enclosing = Enclosing {
        item: clip.id,
        clip_start: clip.start,
        clip_duration: clip.duration,
        gain: clip.audio.gain.clone(),
        pan: clip.audio.pan.clone(),
        fade_in: clip.audio.fade_in,
        fade_out: clip.audio.fade_out,
        track_gain_db: finite(
            track
                .gain
                .eval(Time::from_flicks(from).unwrap_or(Time::ZERO)),
            0.0,
        ),
    };
    for mut segment in inner {
        let seg_end = segment
            .dst_start
            .flicks()
            .saturating_add(segment.dst_duration.flicks());
        let (a, b) = (
            lift.outer_at(segment.dst_start.flicks()),
            lift.outer_at(seg_end),
        );
        let (lo, hi) = (a.min(b).max(from), a.max(b).min(to));
        if hi <= lo {
            continue;
        }
        let (clip_a, clip_b) = (
            lift.outer_at(segment.clip_start.flicks()),
            lift.outer_at(
                segment
                    .clip_start
                    .flicks()
                    .saturating_add(segment.clip_duration.flicks()),
            ),
        );
        let Some(lifted) = lifted_extent(lo, hi, clip_a.min(clip_b), clip_a.max(clip_b)) else {
            continue;
        };
        // A reversed compound clip plays the inner mix from its far end, so the segment now
        // starts at the source position it used to end at. `src_start` is documented as the
        // latest position of a reversed segment, which is exactly that.
        if clip.reverse {
            segment.src_start = source_end_of(&segment).unwrap_or(segment.src_start);
        }
        segment.dst_start = lifted.dst_start;
        segment.dst_duration = lifted.dst_duration;
        segment.clip_start = lifted.clip_start;
        segment.clip_duration = lifted.clip_duration;
        // The compound clip retimes the inner content, so its speed multiplies through and its
        // direction flips the inner one.
        segment.speed = compose_speed(segment.speed, (clip.speed.num(), clip.speed.den()));
        segment.reverse ^= clip.reverse;
        segment.preserve_pitch &= clip.audio.preserve_pitch;
        // The track the mixer buses it to stays the inner one: the compound clip's own track
        // gain travels with the clip, in its enclosing entry.
        segment.enclosing.insert(0, enclosing.clone());
        out.push(segment);
    }
    Ok(())
}

/// The source position a segment has reached at its end: `src_start` moved by its own length
/// times its own speed, forwards or backwards as it plays. `None` when it is not representable.
fn source_end_of(segment: &AudioSegment) -> Option<Time> {
    let speed = cutweave_model::Speed::new(segment.speed.0, segment.speed.1).ok()?;
    let moved = speed.source(segment.dst_duration.flicks());
    let end = if segment.reverse {
        segment.src_start.flicks().checked_sub(moved)?
    } else {
        segment.src_start.flicks().checked_add(moved)?
    };
    Time::from_flicks(end.max(0)).ok()
}

/// The lifted times of one segment, or `None` when they cannot be represented.
struct LiftedExtent {
    dst_start: Time,
    dst_duration: Duration,
    clip_start: Time,
    clip_duration: Duration,
}

fn lifted_extent(lo: i64, hi: i64, clip_lo: i64, clip_hi: i64) -> Option<LiftedExtent> {
    Some(LiftedExtent {
        dst_start: Time::from_flicks(lo).ok()?,
        dst_duration: Duration::try_from(Time::from_flicks(hi - lo).ok()?).ok()?,
        clip_start: Time::from_flicks(clip_lo).ok()?,
        clip_duration: Duration::try_from(Time::from_flicks(clip_hi - clip_lo).ok()?).ok()?,
    })
}

/// `inner × outer` as a speed the mixer can use, reduced and clamped to what `(u32, u32)` holds.
fn compose_speed(inner: (u32, u32), outer: (u32, u32)) -> (u32, u32) {
    let (mut num, mut den) = (
        u64::from(inner.0) * u64::from(outer.0),
        u64::from(inner.1) * u64::from(outer.1),
    );
    let mut pair = (num, den);
    while pair.1 != 0 {
        pair = (pair.1, pair.0 % pair.1);
    }
    let divisor = pair.0.max(1);
    num /= divisor;
    den /= divisor;
    match (u32::try_from(num), u32::try_from(den)) {
        (Ok(n), Ok(d)) if n > 0 && d > 0 => (n, d),
        // Beyond what a segment can carry; normal speed is the safest fallback and keeps the
        // segment audible.
        _ => (1, 1),
    }
}

fn any_solo(sequence: &Sequence) -> bool {
    sequence
        .tracks_in_order()
        .any(|t| t.kind == TrackKind::Audio && t.solo)
}

fn audible(track: &Track, any_solo: bool) -> bool {
    track.kind == TrackKind::Audio && !track.muted && (!any_solo || track.solo)
}

/// The enabled clip's media, if the clip can be evaluated against it.
fn media_of<'a>(project: &'a Project, clip: &Clip) -> Option<&'a MediaAsset> {
    if !clip.enabled {
        return None;
    }
    project.media.get(&clip.media)
}

fn first_stream(media: &MediaAsset, kind: StreamKind) -> Option<&cutweave_model::StreamInfo> {
    media.probe.streams.iter().find(|s| s.kind == kind)
}

/// The media time `clip` shows and plays `offset` into it (the model's mapping, WP-2D.01).
fn source_at(clip: &Clip, offset: Duration) -> Option<Time> {
    Time::from_flicks(SourceMap::of(clip).at(offset.flicks())?).ok()
}

/// The clip's speed for the mixer: `(num, den)`.
fn speed_of(clip: &Clip) -> (u32, u32) {
    (clip.speed.num(), clip.speed.den())
}

/// Time since the clip start, as a duration and as an item-relative time for animatables.
fn offset_in(clip: &Clip, t: Time) -> Option<(Duration, Time)> {
    let offset = t.duration_since(clip.start).ok()?;
    if offset >= clip.duration {
        return None;
    }
    let rel = Time::from_flicks(offset.flicks()).ok()?;
    Some((offset, rel))
}

/// Evaluates the inner sequence of a compound clip into `layer`, and says whether the layer can
/// draw at all: a clip whose inner sequence is gone, or that nests deeper than
/// [`MAX_COMPOUND_DEPTH`], draws nothing and is dropped. An ordinary layer is kept untouched.
fn nest_scene(
    project: &Project,
    clip: &Clip,
    layer: &mut Layer,
    depth: usize,
    budget: &mut usize,
) -> bool {
    let compound = project
        .media
        .get(&clip.media)
        .is_some_and(|m| m.kind == MediaKind::SequenceRef);
    if !compound {
        return true;
    }
    let Some(inner) = project.compound_target(clip.media) else {
        return false;
    };
    if depth >= MAX_COMPOUND_DEPTH || *budget == 0 {
        return false;
    }
    *budget -= 1;
    let Ok(scene) = evaluate_at_depth(project, inner, layer.request.source_time, depth + 1, budget)
    else {
        return false;
    };
    layer.request.source_size = Some((scene.width, scene.height));
    layer.inner = Some(Box::new(scene));
    true
}

/// The layer `clip` (on track `track`, showing `media`: [`media_of`]) contributes at `t`.
///
/// A compound clip comes back without its inner scene: the caller fills it ([`nest_scene`]) or
/// drops the layer, because the inner sequence is what gives it a size.
/// The text layer of `text` at sequence time `t`, drawn after `below` layers; `None` when the
/// item is disabled or `t` is outside it.
fn text_layer_at(text: &Arc<TextItem>, track: TrackId, below: usize, t: Time) -> Option<TextLayer> {
    let start = i128::from(text.start.flicks());
    let now = i128::from(t.flicks());
    if !text.enabled || now < start || now >= start + i128::from(text.duration.flicks()) {
        return None;
    }
    let rel = Time::from_flicks(i64::try_from(now - start).ok()?).ok()?;
    // Crop and flip are a text item's as a clip's (#376): evaluated, and animated, the same way.
    let (transform, opacity, crop, flip) = visual_at(&text.visual, rel);
    Some(TextLayer {
        item: text.id,
        track,
        below,
        content: Arc::clone(text),
        time: rel,
        transform,
        opacity,
        blend: text.visual.blend_mode.into(),
        crop,
        flip,
    })
}

fn layer_at(media: Option<&MediaAsset>, track: TrackId, clip: &Clip, t: Time) -> Option<Layer> {
    let media = media?;
    let still = match media.kind {
        // An image sequence plays like video: frame `n` is its own picture (ADR-0035). A
        // compound clip is not a still either: its picture is the inner sequence's canvas,
        // which changes with the time it is evaluated at.
        MediaKind::Video | MediaKind::ImageSequence | MediaKind::SequenceRef => false,
        MediaKind::Image => true,
        // Audio has no picture.
        MediaKind::Audio => return None,
    };
    let (offset, rel) = offset_in(clip, t)?;
    let source_time = if still {
        Time::ZERO
    } else {
        source_at(clip, offset)?
    };
    let stream = first_stream(media, StreamKind::Video);
    let visual = &clip.visual;
    let (transform, opacity, crop, flip) = visual_at(visual, rel);
    Some(Layer {
        item: clip.id,
        track,
        request: FrameRequest {
            media: clip.media,
            stream: stream.map(|s| s.index),
            source_time,
            source_size: stream.and_then(|s| Some((s.width?, s.height?))),
            rotation: media.probe.rotation,
            color: media.probe.color.clone(),
            still,
            proxy: false,
            drawn_long_edge: None,
        },
        transform,
        opacity,
        blend: visual.blend_mode.into(),
        crop,
        flip,
        effects: Vec::new(),
        inner: None,
    })
}

/// A scalar property at item time `rel`, clamped to its evaluation range (keyframes §7) and
/// sanitized.
fn scalar_at(anim: &Animatable<f64>, id: PropId, rel: Time, fallback: f64) -> f64 {
    finite(anim.eval_clamped(rel, id.spec().clamp), fallback)
}

/// A vector property at item time `rel`, clamped and sanitized like [`scalar_at`].
fn vec_at(anim: &Animatable<Vec2>, id: PropId, rel: Time, fallback: Vec2) -> Vec2 {
    finite_vec(anim.eval_clamped(rel, id.spec().clamp), fallback)
}

/// The animated visual properties at item time `rel`: transform, opacity, crop and flip. No
/// heap allocation (the keyframe core evaluates scalars, vectors and booleans in place).
fn visual_at(visual: &VisualProps, rel: Time) -> (LayerTransform, f64, Crop, Flip) {
    let tr = &visual.transform;
    let transform = LayerTransform {
        position: vec_at(&tr.position, PropId::TransformPosition, rel, Vec2::ZERO),
        scale: vec_at(&tr.scale, PropId::TransformScale, rel, Vec2::ONE),
        rotation_deg: scalar_at(&tr.rotation, PropId::TransformRotation, rel, 0.0),
        anchor: vec_at(
            &tr.anchor,
            PropId::TransformAnchor,
            rel,
            Vec2::new(0.5, 0.5),
        ),
    };
    // A non-finite opacity hides nothing (the identity), as before keyframes; the clamp keeps
    // it in `0..=1`.
    let opacity = scalar_at(&visual.opacity, PropId::Opacity, rel, 1.0).clamp(0.0, 1.0);
    let c = &visual.crop;
    let crop = Crop {
        left: scalar_at(&c.left, PropId::CropLeft, rel, 0.0),
        top: scalar_at(&c.top, PropId::CropTop, rel, 0.0),
        right: scalar_at(&c.right, PropId::CropRight, rel, 0.0),
        bottom: scalar_at(&c.bottom, PropId::CropBottom, rel, 0.0),
    };
    let flip = Flip {
        horizontal: visual.flip.horizontal.eval(rel),
        vertical: visual.flip.vertical.eval(rel),
    };
    (transform, opacity, crop, flip)
}

fn activation_at(
    media: Option<&MediaAsset>,
    track: &Track,
    clip: &Clip,
    t: Time,
) -> Option<AudioActivation> {
    activation_on(media, (track.id, track.gain.eval(t)), clip, t)
}

/// The sound `clip` (on the track `(id, gain)`, playing `media`: [`media_of`]) makes at `t`.
fn activation_on(
    media: Option<&MediaAsset>,
    (track, gain): (TrackId, f64),
    clip: &Clip,
    t: Time,
) -> Option<AudioActivation> {
    let media = media?;
    if !media.has_audio() || media.kind == MediaKind::SequenceRef || clip.freeze.is_some() {
        return None;
    }
    let (offset, rel) = offset_in(clip, t)?;
    Some(AudioActivation {
        item: clip.id,
        track,
        media: clip.media,
        stream: first_stream(media, StreamKind::Audio).map(|s| s.index),
        source_time: source_at(clip, offset)?,
        clip_gain_db: finite(*clip.audio.gain.value_at(rel), 0.0),
        track_gain_db: finite(gain, 0.0),
        reverse: clip.reverse,
        speed: speed_of(clip),
    })
}

fn segment_in(
    project: &Project,
    sequence: &Sequence,
    track: &Track,
    clip: &Clip,
    start: Time,
    end: Time,
) -> Option<AudioSegment> {
    let media = media_of(project, clip)?;
    if !media.has_audio() || media.kind == MediaKind::SequenceRef || clip.freeze.is_some() {
        return None;
    }
    let clip_end = clip.start.checked_add(clip.duration).ok()?;
    let dst_start = clip.start.max(start);
    let dst_end = clip_end.min(end);
    if dst_end <= dst_start {
        return None;
    }
    let (offset, rel) = offset_in(clip, dst_start)?;
    Some(AudioSegment {
        item: clip.id,
        track: track.id,
        media: clip.media,
        stream: first_stream(media, StreamKind::Audio).map(|s| s.index),
        dst_start,
        dst_duration: dst_end.duration_since(dst_start).ok()?,
        src_start: source_at(clip, offset)?,
        clip_gain_db: finite(*clip.audio.gain.value_at(rel), 0.0),
        clip_start: clip.start,
        clip_duration: clip.duration,
        gain: clip.audio.gain.clone(),
        pan: clip.audio.pan.clone(),
        fade_in: clip.audio.fade_in,
        fade_out: clip.audio.fade_out,
        // A keyframed track gain is applied by the mixer from the track; this is its value at
        // the segment's start.
        track_gain_db: finite(track.gain.eval(dst_start), 0.0),
        reverse: clip.reverse,
        speed: speed_of(clip),
        preserve_pitch: clip.audio.preserve_pitch,
        voice_effect: clip.audio.voice_effect.clone(),
        sample_rate: sequence.format.sample_rate,
        enclosing: Vec::new(),
    })
}

fn finite(v: f64, fallback: f64) -> f64 {
    if v.is_finite() { v } else { fallback }
}

fn finite_vec(v: Vec2, fallback: Vec2) -> Vec2 {
    Vec2::new(finite(v.x, fallback.x), finite(v.y, fallback.y))
}
