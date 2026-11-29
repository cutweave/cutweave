// SPDX-License-Identifier: GPL-3.0-or-later
//! The compound-clip reference graph (arch §4.3, WP-2B.04): which sequence each `sequence_ref`
//! asset plays, which timelines use a sequence, and how deeply the nesting goes.
//!
//! [`Project::violations`] already refuses a document whose sequences contain each other
//! ([`Invariant::CompoundCycle`](crate::Invariant::CompoundCycle)). The helpers here are the
//! same graph seen from the other side: a command that is about to create or retarget a
//! reference asks them whether the edge it would add closes a cycle or pushes the nesting past
//! [`MAX_COMPOUND_DEPTH`], and the renderer asks them nothing at all — it recurses through
//! [`Project::compound_target`] and stops at the same limit, so a document that slipped past
//! validation still cannot make it loop forever.
//!
//! Every walk here is bounded by [`MAX_COMPOUND_DEPTH`] and tolerates a cyclic document: these
//! functions are also what reports the cycle, so they cannot assume it away.

use std::collections::{BTreeMap, BTreeSet};

use crate::{Item, ItemId, MediaId, MediaKind, Project, SequenceId, TrackId};

/// How many sequences one chain of compound clips may hold, the outermost counted.
///
/// A plain sequence is depth 1; a sequence holding a compound clip is depth 2. Eight leaves
/// generous room over the three levels the product asks to play live and the six the reference
/// graphs are property-tested to, while keeping the recursive render's cost bounded: each level
/// is another offscreen canvas composited per frame, and the inner ones are re-evaluated for
/// every frame of the outer timeline.
pub const MAX_COMPOUND_DEPTH: usize = 8;

/// How many nested canvases one frame of a sequence may need.
///
/// The depth limit alone does not bound the work. A sequence holding eight compound clips, each
/// of a sequence holding eight more, is only three levels deep yet asks for hundreds of
/// offscreen canvases in one frame: the cost grows as `clips ^ depth`, so a hand-crafted file of
/// a few dozen sequences could make a single frame take minutes. This bounds the whole tree
/// instead, so no shape of document can make a frame cost more than a known amount.
/// [`Project::compound_scene_cost`] is the figure it bounds.
///
/// Sixty-four is far above any real edit — a title compound reused a handful of times inside
/// another compound comes to about a dozen — and is already more offscreen canvases than the
/// compositor can draw within a 1080p frame budget, so a project near the limit is slow long
/// before it is refused. It is one constant: raise it if real work ever needs more.
pub const MAX_COMPOUND_SCENES: usize = 64;

/// One place a sequence is used as a compound clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CompoundRef {
    /// The sequence whose timeline holds the clip (the outer one).
    pub sequence: SequenceId,
    /// The track the clip sits on.
    pub track: TrackId,
    /// The clip.
    pub item: ItemId,
    /// The `sequence_ref` asset the clip plays.
    pub media: MediaId,
}

impl Project {
    /// The sequence a `sequence_ref` asset plays, if the asset is one and its sequence exists.
    #[must_use]
    pub fn compound_target(&self, media: MediaId) -> Option<SequenceId> {
        let asset = self.media.get(&media)?;
        if asset.kind != MediaKind::SequenceRef {
            return None;
        }
        asset.sequence.filter(|s| self.sequences.contains_key(s))
    }

    /// Every clip that plays `inner` as a compound clip, in document order.
    #[must_use]
    pub fn compound_refs(&self, inner: SequenceId) -> Vec<CompoundRef> {
        let mut out = Vec::new();
        for (sequence, seq) in &self.sequences {
            for track in seq.tracks.values() {
                for item in track.items.iter() {
                    let Item::Clip(clip) = item else { continue };
                    if self.compound_target(clip.media) == Some(inner) {
                        out.push(CompoundRef {
                            sequence: *sequence,
                            track: track.id,
                            item: clip.id,
                            media: clip.media,
                        });
                    }
                }
            }
        }
        out
    }

    /// The `sequence → sequences it plays as compound clips` edges of the whole document.
    pub(crate) fn compound_edges(&self) -> BTreeMap<SequenceId, BTreeSet<SequenceId>> {
        let mut edges: BTreeMap<SequenceId, BTreeSet<SequenceId>> = BTreeMap::new();
        for (key, sequence) in &self.sequences {
            let targets = edges.entry(*key).or_default();
            for track in sequence.tracks.values() {
                for item in track.items.iter() {
                    targets.extend(item.media().and_then(|m| self.compound_target(m)));
                }
            }
        }
        edges
    }

    /// The chain of sequences that would contain each other if `outer` played `inner`, or `None`
    /// when that reference is safe.
    ///
    /// The chain starts at `outer` and ends at `outer` again, so it reads as the cycle the user
    /// would have made: `outer → inner → … → outer`. Playing a sequence inside itself is the
    /// shortest such chain.
    #[must_use]
    pub fn compound_cycle_through(
        &self,
        outer: SequenceId,
        inner: SequenceId,
    ) -> Option<Vec<SequenceId>> {
        if outer == inner {
            return Some(vec![outer, outer]);
        }
        // Breadth-first from `inner` through the edges that already exist: reaching `outer`
        // means the new edge would close a loop. `seen` keeps the walk finite even if the
        // document is already cyclic.
        let edges = self.compound_edges();
        let mut from: BTreeMap<SequenceId, SequenceId> = BTreeMap::new();
        let mut seen: BTreeSet<SequenceId> = BTreeSet::from([inner]);
        let mut queue = std::collections::VecDeque::from([inner]);
        while let Some(node) = queue.pop_front() {
            for next in edges.get(&node).into_iter().flatten() {
                if !seen.insert(*next) {
                    continue;
                }
                from.insert(*next, node);
                if *next == outer {
                    let mut back = vec![outer];
                    let mut cur = outer;
                    while let Some(prev) = from.get(&cur) {
                        back.push(*prev);
                        cur = *prev;
                    }
                    back.push(outer);
                    back.reverse();
                    return Some(back);
                }
                queue.push_back(*next);
            }
        }
        None
    }

    /// How many levels of nesting `sequence` holds, itself counted: 1 for a sequence without
    /// compound clips, 2 for one holding a compound clip of a plain sequence.
    ///
    /// Saturates at `MAX_COMPOUND_DEPTH + 1`, which is also what a cyclic document reports, so
    /// the answer is always finite.
    #[must_use]
    pub fn compound_depth_below(&self, sequence: SequenceId) -> usize {
        let edges = self.compound_edges();
        let mut memo = BTreeMap::new();
        depth_below(sequence, &edges, &mut memo, &mut BTreeSet::new())
    }

    /// How many levels of nesting end at `sequence`, itself counted: 1 when nothing plays it,
    /// 2 when a plain sequence holds a compound clip of it.
    ///
    /// Saturates like [`Project::compound_depth_below`].
    #[must_use]
    pub fn compound_depth_above(&self, sequence: SequenceId) -> usize {
        let mut up: BTreeMap<SequenceId, BTreeSet<SequenceId>> = BTreeMap::new();
        for (from, targets) in self.compound_edges() {
            for to in targets {
                up.entry(to).or_default().insert(from);
            }
        }
        let mut memo = BTreeMap::new();
        depth_below(sequence, &up, &mut memo, &mut BTreeSet::new())
    }

    /// How many nested canvases one frame of `sequence` may need: one per compound clip it
    /// holds, plus whatever each of those sequences needs in turn.
    ///
    /// This is the worst case over time — every compound clip of every level counted as if it
    /// were playing at once — which is what a bound has to be, since which clips are active
    /// depends on the frame. A sequence without compound clips costs 0. Saturates at
    /// `MAX_COMPOUND_SCENES + 1`, so a cyclic or enormous document answers in bounded time.
    #[must_use]
    pub fn compound_scene_cost(&self, sequence: SequenceId) -> usize {
        let edges = self.compound_fanout();
        let mut memo = BTreeMap::new();
        scene_cost(sequence, &edges, &mut memo, &mut BTreeSet::new())
    }

    /// [`Project::compound_scene_cost`] of every sequence, sharing one graph and one memo: what
    /// validation wants, which would otherwise rebuild both per sequence.
    pub(crate) fn compound_scene_costs(&self) -> BTreeMap<SequenceId, usize> {
        let edges = self.compound_fanout();
        let mut memo = BTreeMap::new();
        for sequence in edges.keys() {
            scene_cost(*sequence, &edges, &mut memo, &mut BTreeSet::new());
        }
        memo
    }

    /// `sequence → the sequence each of its compound clips plays`, with repeats kept: two clips
    /// of the same inner sequence are two canvases in a frame, so the cost counts both.
    fn compound_fanout(&self) -> BTreeMap<SequenceId, Vec<SequenceId>> {
        let mut out: BTreeMap<SequenceId, Vec<SequenceId>> = BTreeMap::new();
        for (key, sequence) in &self.sequences {
            let targets = out.entry(*key).or_default();
            for track in sequence.tracks.values() {
                for item in track.items.iter() {
                    targets.extend(item.media().and_then(|m| self.compound_target(m)));
                }
            }
        }
        out
    }

    /// `Ok(())` when `outer` may play `inner` as a compound clip, or the reason it may not.
    ///
    /// The two reasons are a cycle and nesting past [`MAX_COMPOUND_DEPTH`]. The depth counts the
    /// whole chain the edge would be part of, not just the two sequences: dropping a three-deep
    /// sequence into one that is itself six deep is refused even though neither side is too deep
    /// on its own.
    pub fn compound_edge_allowed(
        &self,
        outer: SequenceId,
        inner: SequenceId,
    ) -> Result<(), CompoundEdgeError> {
        if let Some(cycle) = self.compound_cycle_through(outer, inner) {
            return Err(CompoundEdgeError::Cycle { cycle });
        }
        let depth = self
            .compound_depth_above(outer)
            .saturating_add(self.compound_depth_below(inner));
        if depth > MAX_COMPOUND_DEPTH {
            return Err(CompoundEdgeError::TooDeep {
                depth,
                limit: MAX_COMPOUND_DEPTH,
            });
        }
        // What the document would cost with the new clip in it: the edge is added to a copy of
        // the reference graph and every sequence costed again, because the extra canvases are
        // paid by each sequence that reaches `outer`, once per path to it.
        let mut edges = self.compound_fanout();
        edges.entry(outer).or_default().push(inner);
        let mut memo = BTreeMap::new();
        let scenes = edges
            .keys()
            .copied()
            .collect::<Vec<_>>()
            .into_iter()
            .map(|seq| scene_cost(seq, &edges, &mut memo, &mut BTreeSet::new()))
            .max()
            .unwrap_or(0);
        if scenes > MAX_COMPOUND_SCENES {
            return Err(CompoundEdgeError::TooWide {
                scenes,
                limit: MAX_COMPOUND_SCENES,
            });
        }
        Ok(())
    }
}

/// Why a sequence may not be played inside another.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompoundEdgeError {
    /// The sequences would contain each other.
    #[error(
        "a sequence cannot play itself, directly or through other compound clips: {}",
        chain(cycle)
    )]
    Cycle {
        /// The chain of sequences, the outer one at both ends.
        cycle: Vec<SequenceId>,
    },
    /// The nesting would be deeper than [`MAX_COMPOUND_DEPTH`].
    #[error("compound clips may nest {limit} sequences deep; this would make {depth}")]
    TooDeep {
        /// How deep the chain would be.
        depth: usize,
        /// [`MAX_COMPOUND_DEPTH`].
        limit: usize,
    },
    /// One frame would need more nested canvases than [`MAX_COMPOUND_SCENES`].
    #[error(
        "one frame may draw at most {limit} nested sequences; this would need {scenes}. \
         Compound clips multiply: each draws its own sequence, and every compound clip inside \
         it draws again"
    )]
    TooWide {
        /// How many canvases a frame would need.
        scenes: usize,
        /// [`MAX_COMPOUND_SCENES`].
        limit: usize,
    },
}

fn chain(cycle: &[SequenceId]) -> String {
    cycle
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" → ")
}

/// The nested canvases one frame of `node` may need: one per compound clip, plus what each of
/// those sequences needs. Bounded by `MAX_COMPOUND_SCENES + 1`, and `on_stack` makes a cyclic
/// document report that bound instead of recursing forever.
fn scene_cost(
    node: SequenceId,
    edges: &BTreeMap<SequenceId, Vec<SequenceId>>,
    memo: &mut BTreeMap<SequenceId, usize>,
    on_stack: &mut BTreeSet<SequenceId>,
) -> usize {
    const CEILING: usize = MAX_COMPOUND_SCENES + 1;
    if let Some(cost) = memo.get(&node) {
        return *cost;
    }
    if !on_stack.insert(node) {
        return CEILING;
    }
    let mut total: usize = 0;
    for next in edges.get(&node).into_iter().flatten() {
        total = total
            .saturating_add(1)
            .saturating_add(scene_cost(*next, edges, memo, on_stack));
        if total >= CEILING {
            total = CEILING;
            break;
        }
    }
    on_stack.remove(&node);
    memo.insert(node, total);
    total
}

/// The longest chain from `node` along `edges`, `node` counted, bounded by
/// `MAX_COMPOUND_DEPTH + 1`. `on_stack` makes a cyclic document report the bound instead of
/// recursing forever.
fn depth_below(
    node: SequenceId,
    edges: &BTreeMap<SequenceId, BTreeSet<SequenceId>>,
    memo: &mut BTreeMap<SequenceId, usize>,
    on_stack: &mut BTreeSet<SequenceId>,
) -> usize {
    const CEILING: usize = MAX_COMPOUND_DEPTH + 1;
    if let Some(d) = memo.get(&node) {
        return *d;
    }
    if !on_stack.insert(node) {
        return CEILING;
    }
    let mut deepest = 0;
    for next in edges.get(&node).into_iter().flatten() {
        deepest = deepest.max(depth_below(*next, edges, memo, on_stack));
        if deepest >= CEILING {
            break;
        }
    }
    on_stack.remove(&node);
    let depth = deepest.saturating_add(1).min(CEILING);
    memo.insert(node, depth);
    depth
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::assert_is_empty)]
    use super::*;
    use crate::{
        Clip, Duration, IdGen, Invariant, MediaAsset, SeededGen, Sequence, Track, TrackKind,
    };

    /// A project of `n` sequences, each with one video track.
    fn project(n: usize) -> (Project, Vec<SequenceId>, SeededGen) {
        let mut ids = SeededGen::new(7);
        let mut doc = Project::new("compound");
        let mut out = Vec::new();
        for i in 0..n {
            let mut seq = Sequence::new(
                ids.mint(),
                format!("S{i}"),
                doc.settings.default_format.clone(),
            );
            seq.insert_track(0, Track::new(ids.mint(), TrackKind::Video, "V1"));
            out.push(seq.id);
            doc.sequences.insert(seq.id, seq);
        }
        (doc, out, ids)
    }

    /// Makes `outer` play `inner` as a compound clip.
    /// Makes `outer` play `inner` as a compound clip, after whatever its track already holds,
    /// so that a sequence can hold several without the clips overlapping.
    fn nest(doc: &mut Project, ids: &mut SeededGen, outer: SequenceId, inner: SequenceId) {
        let asset = MediaAsset::sequence_ref(ids.mint(), inner);
        let id = asset.id;
        doc.media.insert(id, asset);
        let seq = doc.sequences.get_mut(&outer).unwrap();
        let track = *seq.track_order.iter().next().unwrap();
        let items = &mut seq.tracks.get_mut(&track).unwrap().items;
        let clip = Clip::new(ids.mint(), id, items.end(), Duration::from_secs(1).unwrap());
        items.insert(Item::Clip(clip));
    }

    #[test]
    fn a_sequence_never_plays_itself() {
        let (doc, seqs, _) = project(1);
        assert!(matches!(
            doc.compound_edge_allowed(seqs[0], seqs[0]),
            Err(CompoundEdgeError::Cycle { .. })
        ));
    }

    #[test]
    fn a_reference_back_up_the_chain_is_a_cycle() {
        let (mut doc, seqs, mut ids) = project(3);
        nest(&mut doc, &mut ids, seqs[0], seqs[1]);
        nest(&mut doc, &mut ids, seqs[1], seqs[2]);
        // S2 playing S0 would close S0 → S1 → S2 → S0.
        let Err(CompoundEdgeError::Cycle { cycle }) = doc.compound_edge_allowed(seqs[2], seqs[0])
        else {
            panic!("expected a cycle");
        };
        assert_eq!(cycle, vec![seqs[2], seqs[0], seqs[1], seqs[2]]);
        // The other direction adds nothing: S0 already reaches S2.
        assert!(doc.compound_edge_allowed(seqs[0], seqs[2]).is_ok());
    }

    #[test]
    fn depth_counts_the_whole_chain_and_stops_at_the_limit() {
        let (mut doc, seqs, mut ids) = project(MAX_COMPOUND_DEPTH + 1);
        for i in 0..MAX_COMPOUND_DEPTH - 1 {
            nest(&mut doc, &mut ids, seqs[i], seqs[i + 1]);
        }
        let top = seqs[0];
        let bottom = seqs[MAX_COMPOUND_DEPTH - 1];
        assert_eq!(doc.compound_depth_below(top), MAX_COMPOUND_DEPTH);
        assert_eq!(doc.compound_depth_above(bottom), MAX_COMPOUND_DEPTH);
        assert_eq!(doc.compound_depth_above(top), 1);
        // The chain is already at the limit, so the deepest sequence takes nothing more.
        assert!(matches!(
            doc.compound_edge_allowed(bottom, seqs[MAX_COMPOUND_DEPTH]),
            Err(CompoundEdgeError::TooDeep { depth, limit })
                if depth == MAX_COMPOUND_DEPTH + 1 && limit == MAX_COMPOUND_DEPTH
        ));
        // One level shallower it still fits exactly.
        assert!(
            doc.compound_edge_allowed(seqs[MAX_COMPOUND_DEPTH - 2], seqs[MAX_COMPOUND_DEPTH])
                .is_ok()
        );
    }

    #[test]
    fn the_scene_cost_counts_every_canvas_a_frame_could_need() {
        let (mut doc, seqs, mut ids) = project(3);
        // A plain sequence draws no nested canvas.
        assert_eq!(doc.compound_scene_cost(seqs[0]), 0);
        // S1 plays S2 twice: two canvases, because two clips draw it twice in one frame even
        // though they name the same sequence.
        nest(&mut doc, &mut ids, seqs[1], seqs[2]);
        nest(&mut doc, &mut ids, seqs[1], seqs[2]);
        assert_eq!(doc.compound_scene_cost(seqs[1]), 2);
        // S0 plays S1 twice: two canvases of its own, each costing S1's two.
        nest(&mut doc, &mut ids, seqs[0], seqs[1]);
        nest(&mut doc, &mut ids, seqs[0], seqs[1]);
        assert_eq!(doc.compound_scene_cost(seqs[0]), 2 * (1 + 2));
    }

    /// `width` sequences at each of `levels` levels, every sequence of a level playing every
    /// sequence of the next: the shape that multiplies, and the reason depth alone is not a
    /// bound.
    fn fan_out(levels: usize, width: usize) -> Project {
        let (mut doc, seqs, mut ids) = project(levels * width);
        for level in 0..levels - 1 {
            for a in 0..width {
                for b in 0..width {
                    let outer = seqs[level * width + a];
                    let inner = seqs[(level + 1) * width + b];
                    nest(&mut doc, &mut ids, outer, inner);
                }
            }
        }
        doc
    }

    #[test]
    fn a_fan_out_that_would_cost_a_frame_too_much_is_refused_at_load() {
        // Four levels of four, which is only four deep and so passes the depth limit, but asks
        // for hundreds of canvases in one frame.
        let doc = fan_out(4, 4);
        let worst = doc
            .sequences
            .keys()
            .map(|s| doc.compound_scene_cost(*s))
            .max()
            .unwrap();
        assert!(worst > MAX_COMPOUND_SCENES, "{worst} canvases");
        // The file does not open: validation names the sequence and the limit, and answers in
        // bounded time rather than being walked out in full.
        let Err(Invariant::CompoundTooWide { scenes, limit, .. }) = doc.validate() else {
            panic!("a fan-out this wide must be refused");
        };
        assert_eq!(limit, u32::try_from(MAX_COMPOUND_SCENES).unwrap());
        assert!(scenes > limit);
        // A shape that fits is still accepted, so the bound does not refuse ordinary nesting.
        assert_eq!(fan_out(3, 2).validate(), Ok(()));
    }

    #[test]
    fn an_edge_that_would_cost_a_frame_too_much_is_refused() {
        // A sequence already at the budget takes nothing more.
        let (mut doc, seqs, mut ids) = project(MAX_COMPOUND_SCENES + 3);
        for i in 0..MAX_COMPOUND_SCENES {
            nest(&mut doc, &mut ids, seqs[0], seqs[i + 1]);
        }
        assert_eq!(doc.compound_scene_cost(seqs[0]), MAX_COMPOUND_SCENES);
        assert_eq!(doc.validate(), Ok(()));
        let spare = seqs[MAX_COMPOUND_SCENES + 1];
        assert!(matches!(
            doc.compound_edge_allowed(seqs[0], spare),
            Err(CompoundEdgeError::TooWide { scenes, limit })
                if scenes == MAX_COMPOUND_SCENES + 1 && limit == MAX_COMPOUND_SCENES
        ));
        // The cost is paid by every sequence that reaches the one being changed, so a clip
        // added to a sequence `S0` plays is refused too, even though that sequence is empty.
        assert!(matches!(
            doc.compound_edge_allowed(seqs[1], spare),
            Err(CompoundEdgeError::TooWide { .. })
        ));
        // Between two sequences nothing plays, there is room.
        assert!(
            doc.compound_edge_allowed(spare, seqs[MAX_COMPOUND_SCENES + 2])
                .is_ok()
        );
    }

    #[test]
    fn refs_name_every_user_of_a_sequence() {
        let (mut doc, seqs, mut ids) = project(2);
        nest(&mut doc, &mut ids, seqs[0], seqs[1]);
        let refs = doc.compound_refs(seqs[1]);
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].sequence, seqs[0]);
        assert!(doc.compound_refs(seqs[0]).is_empty());
    }

    #[test]
    fn a_cyclic_document_still_answers_about_depth() {
        let (mut doc, seqs, mut ids) = project(2);
        nest(&mut doc, &mut ids, seqs[0], seqs[1]);
        nest(&mut doc, &mut ids, seqs[1], seqs[0]);
        assert_eq!(doc.compound_depth_below(seqs[0]), MAX_COMPOUND_DEPTH + 1);
        assert_eq!(doc.compound_depth_above(seqs[0]), MAX_COMPOUND_DEPTH + 1);
    }
}
