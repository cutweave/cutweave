// SPDX-License-Identifier: GPL-3.0-or-later
//! [`DecoderPool`]: the video decoders of one media file (arch §7, ADR-0003, WP-1D.03).
//!
//! Opening a decoder costs a container open (and, without an index, a scan of the whole file),
//! and a long-GOP seek costs the decode-forward from its keyframe, so decoders are kept and
//! reused:
//!
//! - **Bounded.** At most [`max_live`](DecoderPool::max_live) decoders exist at once
//!   ([`DEFAULT_MAX_LIVE`](DecoderPool::DEFAULT_MAX_LIVE) = 4), checked out or idle. A checkout
//!   beyond that waits until one is released.
//! - **Reuse and LRU eviction.** A checkout takes an idle decoder opened with the same
//!   [`DecodeOpts`] (layout, mode, threads; [`DecodeOpts::same_decoder`]): the one positioned
//!   just before `near`, so a forward scrub keeps decoding instead of seeking, else the most
//!   recently used. When the pool is full and only decoders with other options are idle, the
//!   least recently used of them is closed to make room.
//! - **One index scan.** The first decoder builds (or is given) the [`FrameIndex`]; every later
//!   one is opened with it.
//! - **Cancellation at once.** A checkout carries a [`CancelToken`]. Each pooled decoder runs
//!   on its own thread, and a lease's call waits for that thread's answer *or* its token;
//!   [`CancelToken::cancel`] wakes the wait directly. A cancelled request (a checkout waiting
//!   for a free decoder, a pending seek) therefore returns as soon as its thread is scheduled,
//!   even while the decoder is inside a long FFmpeg call (a frame-threaded flush waits for every
//!   frame in flight: tens of milliseconds at 4K); the decoder thread drops the work at its next
//!   packet. The WBS budget is 10 ms. Linked tokens ([`CancelToken::linked`]) are polled every
//!   millisecond instead.
//! - **Read-ahead** (issue #311). A checkout with [`DecodeOpts::read_ahead`] `= n` makes its
//!   decoder's thread keep the `n` frames after the last one it returned decoded between calls
//!   (at most 64 MiB of pictures), so a reader in presentation order (playback: a `seek_exact`
//!   to the next frame, or `next_frame`) gets them without waiting for a decode, and the
//!   decoders of several media decode at once instead of one after another on the caller's
//!   thread. A call the frames ahead answer takes them under a short lock without a trip to the
//!   decoder thread; frames before the one a seek asks for are let go on the way, and any other
//!   call lets go of them all and goes to the decoder as before. A frame from there is the
//!   decoder's own `next_frame`, bit-identical to a seek to it (as [`ReadBack`](crate::ReadBack)
//!   relies on too). The last frame of a stream is always left to the decoder (end-of-stream
//!   rules). Frames nobody asked for within 2 s are let go, so a stopped playback does not hold
//!   pictures, and the decoder moves back to the frame after the last one it returned (a decode
//!   from the keyframe while nothing waits), so resuming playback there does not decode the GOP
//!   again; a call that comes meanwhile cancels the move. The read-ahead is the checkout's, not
//!   the decoder's: a checkout without it (the default) decodes nothing ahead.
//! - **Modes share decoders on long-GOP streams.** There a decoder opened for
//!   [`DecodeMode::Seek`](crate::DecodeMode) and one for `Sequential` are the same (frame
//!   threads, or one hardware thread, either way; only intra-only streams thread differently),
//!   so a checkout with no decoder of its own mode positioned before `near` takes one of the
//!   other mode that reaches `near` by decoding forward in the same GOP: playback that starts
//!   where a paused frame was just decoded continues on its decoder instead of opening one
//!   (issue #311).
//!
//! A [`DecoderLease`] is a [`VideoDecoder`]; releasing it ([`DecoderPool::release`] or dropping
//! it) returns the decoder to the pool. A decoder that failed (anything but a cancel or an
//! out-of-range request) is closed instead of pooled.
//!
//! - **Hardware failures stick** (WP-1D.04). Once one decoder of the media goes over from
//!   hardware to software ([`VideoDecoder::hw_failed`]), the pool opens every later decoder in
//!   software ([`DecoderPool::hw_failed`]), so a stream the GPU cannot handle fails once, not
//!   once per decoder.

use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration as Wall, Instant};

use cutweave_model::Time;

use crate::backend::{DecodeOpts, HwMode, MediaBackend, VideoDecoder};
use crate::cancel::Waker;
use crate::{CancelToken, FrameIndex, MediaError, VideoFrame};

/// How long a blocked wait sleeps between looks at its token. A native cancel wakes it at
/// once; this only bounds how often linked checks are polled (the OS timer may stretch it).
const WAIT_SLICE: Wall = Wall::from_millis(1);
/// The most bytes of pictures one decoder keeps decoded ahead (at least one frame): eight
/// 1080p 4:2:0 frames, five 4K ones.
const AHEAD_BYTES: usize = 64 << 20;
/// Frames decoded ahead that no call asked for within this long are let go (playback stopped).
const AHEAD_IDLE: Wall = Wall::from_secs(2);

// ---------------------------------------------------------------------------------------------
// A decoder on its own thread
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy)]
enum Call {
    Next,
    Seek(Time),
}

struct Job {
    call: Call,
    cancel: CancelToken,
    reply: ReplySender,
}

struct Reply {
    result: Result<Option<VideoFrame>, MediaError>,
    is_hw: bool,
    hw_failed: bool,
}

/// Where the decoder thread leaves its answer; the caller waits on it.
#[derive(Default)]
struct Slot {
    reply: Mutex<Option<Reply>>,
    filled: Condvar,
}

impl Slot {
    fn put(&self, reply: Reply) {
        *self.reply.lock().unwrap_or_else(PoisonError::into_inner) = Some(reply);
        self.filled.notify_all();
    }
}

/// Answers a call exactly once: dropped unanswered (the decoder panicked, the thread is gone),
/// it answers with an error so the caller never waits forever.
struct ReplySender {
    slot: Arc<Slot>,
    sent: bool,
}

impl ReplySender {
    fn send(mut self, reply: Reply) {
        self.sent = true;
        self.slot.put(reply);
    }
}

impl Drop for ReplySender {
    fn drop(&mut self) {
        if !self.sent {
            self.slot.put(Reply {
                result: Err(MediaError::Backend {
                    message: "the decoder thread stopped".to_owned(),
                }),
                is_hw: false,
                hw_failed: false,
            });
        }
    }
}

/// What the decoder thread decoded ahead of its caller ([`DecodeOpts::read_ahead`]).
enum Ahead {
    Frame(VideoFrame),
    /// `next_frame` reported the end of the stream.
    End,
    /// Decoding ahead failed: the call that gets this far gets the error.
    Failed(MediaError),
}

/// Bytes of `frame`'s planes.
fn frame_bytes(frame: &VideoFrame) -> usize {
    frame.planes.iter().map(|p| p.data.len()).sum()
}

/// The decoder thread's work and what it decoded ahead, behind one lock.
struct Inbox {
    jobs: VecDeque<Job>,
    /// Frames after the last one a call got, in presentation order, each the decoder's own
    /// (a seek to it returns the same frame).
    ahead: VecDeque<Ahead>,
    /// Bytes of the frames in `ahead`.
    ahead_bytes: usize,
    /// Frames to keep decoded ahead: the last call's [`DecodeOpts::read_ahead`].
    depth: usize,
    /// The decoder sits right after the last entry of `ahead`, or after `returned` when `ahead`
    /// is empty, so its `next_frame` is the frame that follows. False once frames ahead were
    /// let go unused, or a call failed or was cancelled.
    in_order: bool,
    /// The pts of the last frame a call got.
    returned: Option<Time>,
    /// When a call last came (frames nobody asks for within [`AHEAD_IDLE`] are let go).
    asked: Instant,
    /// The decoder's hardware state after its last decode (for calls answered from `ahead`).
    hw: Hw,
    /// The token of a move back to where a reader resumes (see `run_worker`), while it runs: a
    /// call cancels it.
    rewinding: Option<CancelToken>,
    /// The worker was dropped: the thread ends.
    closed: bool,
}

impl Inbox {
    /// Whether the thread should decode one more frame ahead now.
    fn wants_more(&self) -> bool {
        self.in_order
            && !self.closed
            && self.jobs.is_empty()
            && self.ahead.len() < self.depth
            && self.ahead_bytes < AHEAD_BYTES
            && matches!(self.ahead.back(), None | Some(Ahead::Frame(_)))
    }

    fn pop(&mut self) -> Option<Ahead> {
        let entry = self.ahead.pop_front()?;
        if let Ahead::Frame(f) = &entry {
            self.ahead_bytes = self.ahead_bytes.saturating_sub(frame_bytes(f));
        }
        Some(entry)
    }

    /// Lets go of every frame decoded ahead; the decoder is then past `returned`.
    fn drop_ahead(&mut self) {
        if !self.ahead.is_empty() {
            self.ahead.clear();
            self.ahead_bytes = 0;
            self.in_order = false;
        }
    }

    /// `call`'s answer from the frames decoded ahead, if they hold it. On the way to the frame
    /// a seek asks for, the frames before it are let go (the decoder would decode past them
    /// anyway). The last frame of the stream is left to the decoder, which knows where the
    /// stream ends ([`VideoDecoder::seek_exact`]'s `OutOfRange`).
    fn serve(
        &mut self,
        call: Call,
        index: &FrameIndex,
    ) -> Option<Result<Option<VideoFrame>, MediaError>> {
        let answer = match call {
            Call::Next => match self.ahead.front()? {
                // The end stays the end for the calls after it.
                Ahead::End => return Some(Ok(None)),
                Ahead::Frame(_) | Ahead::Failed(_) => self.pop()?,
            },
            Call::Seek(t) => {
                let n = index.frame_at(t);
                if n + 1 >= index.frame_count() {
                    return None;
                }
                let want = index.time_of(n)?;
                loop {
                    match self.ahead.front()? {
                        Ahead::Frame(f) if f.pts < want => {
                            self.pop();
                        }
                        Ahead::Frame(f) if f.pts == want => break self.pop()?,
                        _ => return None,
                    }
                }
            }
        };
        Some(match answer {
            Ahead::Frame(f) => {
                self.returned = Some(f.pts);
                Ok(Some(f))
            }
            Ahead::End => Ok(None),
            Ahead::Failed(e) => {
                self.in_order = false;
                Err(e)
            }
        })
    }
}

/// A decoder's hardware state: [`VideoDecoder::is_hw`] and [`VideoDecoder::hw_failed`].
#[derive(Clone, Copy)]
struct Hw {
    is_hw: bool,
    failed: bool,
}

impl Hw {
    fn of(decoder: &dyn VideoDecoder) -> Hw {
        Hw {
            is_hw: decoder.is_hw(),
            failed: decoder.hw_failed(),
        }
    }
}

/// What a [`Worker`] and its thread share.
struct WorkerShared {
    inbox: Mutex<Inbox>,
    /// Signals the thread: a job, room ahead, or the end.
    work: Condvar,
    /// Stops a decode ahead in progress when the worker is dropped.
    stop: CancelToken,
    /// The pool's read-ahead counters.
    counts: Arc<AheadCounts>,
}

impl WorkerShared {
    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Frames decoded ahead and frames served from there, over a pool's life, and how long frames
/// decoded ahead wait for a call before they are let go.
#[derive(Debug)]
struct AheadCounts {
    decoded: AtomicU64,
    served: AtomicU64,
    /// Rewinds after frames ahead were let go (see `rewind`).
    rewinds: AtomicU64,
    idle_ms: AtomicU64,
}

impl Default for AheadCounts {
    fn default() -> AheadCounts {
        AheadCounts {
            decoded: AtomicU64::new(0),
            served: AtomicU64::new(0),
            rewinds: AtomicU64::new(0),
            idle_ms: AtomicU64::new(u64::try_from(AHEAD_IDLE.as_millis()).unwrap_or(u64::MAX)),
        }
    }
}

impl AheadCounts {
    fn idle(&self) -> Wall {
        Wall::from_millis(self.idle_ms.load(Ordering::Relaxed))
    }
}

/// A decoder running calls on its own thread, and decoding ahead between them when the caller
/// asks for it ([`DecodeOpts::read_ahead`]). Dropping it ends the thread after the call in
/// progress (which its token cancels) or the frame it is decoding ahead; the decoder is closed
/// there.
struct Worker {
    shared: Arc<WorkerShared>,
    index: Arc<FrameIndex>,
    is_hw: bool,
    hw_failed: bool,
    /// The hardware decoder it opened with, if any (reported while `is_hw`).
    hw_decoder: Option<String>,
}

impl Worker {
    fn spawn(
        decoder: Box<dyn VideoDecoder>,
        counts: Arc<AheadCounts>,
    ) -> Result<Worker, MediaError> {
        let index = decoder.index();
        let is_hw = decoder.is_hw();
        let hw_failed = decoder.hw_failed();
        let hw_decoder = decoder.hw_decoder().map(str::to_owned);
        let shared = Arc::new(WorkerShared {
            inbox: Mutex::new(Inbox {
                jobs: VecDeque::new(),
                ahead: VecDeque::new(),
                ahead_bytes: 0,
                depth: 0,
                in_order: true,
                returned: None,
                asked: Instant::now(),
                hw: Hw {
                    is_hw,
                    failed: hw_failed,
                },
                rewinding: None,
                closed: false,
            }),
            work: Condvar::new(),
            stop: CancelToken::new(),
            counts,
        });
        let thread_shared = Arc::clone(&shared);
        let thread_index = Arc::clone(&index);
        thread::Builder::new()
            .name("cutweave-decoder".to_owned())
            .spawn(move || run_worker(decoder, &thread_shared, &thread_index))
            .map_err(|e| MediaError::Backend {
                message: format!("cannot start a decoder thread: {e}"),
            })?;
        Ok(Worker {
            shared,
            index,
            is_hw,
            hw_failed,
            hw_decoder,
        })
    }

    /// Runs `call` and waits for the answer or for `cancel`: from the frames decoded ahead when
    /// they hold it (no trip to the decoder thread), else on the decoder thread. `read_ahead`:
    /// frames the thread keeps decoded ahead from now on.
    fn call(
        &mut self,
        call: Call,
        cancel: &CancelToken,
        read_ahead: u8,
    ) -> Result<Option<VideoFrame>, MediaError> {
        cancel.check()?;
        {
            let mut inbox = self.shared.lock();
            inbox.depth = usize::from(read_ahead);
            inbox.asked = Instant::now();
            if let Some(result) = inbox.serve(call, &self.index) {
                self.is_hw = inbox.hw.is_hw;
                self.hw_failed |= inbox.hw.failed;
                drop(inbox);
                if matches!(result, Ok(Some(_))) {
                    self.shared.counts.served.fetch_add(1, Ordering::Relaxed);
                }
                // There is room ahead again.
                self.shared.work.notify_all();
                return result;
            }
        }
        let slot = Arc::new(Slot::default());
        // Registered before the job is sent and the token checked again: a cancel in between
        // wakes the wait below instead of being missed.
        let wake: Waker = {
            let slot = Arc::clone(&slot);
            Arc::new(move || {
                let _held = slot.reply.lock().unwrap_or_else(PoisonError::into_inner);
                slot.filled.notify_all();
            })
        };
        let _registered = cancel.on_cancel(wake);
        let job = Job {
            call,
            cancel: cancel.clone(),
            reply: ReplySender {
                slot: Arc::clone(&slot),
                sent: false,
            },
        };
        {
            let mut inbox = self.shared.lock();
            if inbox.closed {
                drop(inbox);
                drop(job); // answers "stopped"
            } else {
                inbox.jobs.push_back(job);
                if let Some(rewind) = &inbox.rewinding {
                    // The call goes first; the decoder is wherever the rewind stopped.
                    rewind.cancel();
                }
                drop(inbox);
                self.shared.work.notify_all();
            }
        }
        let mut reply = slot.reply.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(r) = reply.take() {
                self.is_hw = r.is_hw;
                self.hw_failed |= r.hw_failed;
                return r.result;
            }
            if cancel.is_cancelled() {
                // The decoder thread drops the work at its next packet.
                return Err(MediaError::Cancelled);
            }
            // The timeout only matters for linked tokens, which cannot wake the wait.
            reply = slot
                .filled
                .wait_timeout(reply, WAIT_SLICE)
                .map_or_else(|e| e.into_inner().0, |(guard, _)| guard);
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        {
            let mut inbox = self.shared.lock();
            inbox.closed = true;
            if let Some(rewind) = &inbox.rewinding {
                rewind.cancel();
            }
        }
        self.shared.stop.cancel();
        self.shared.work.notify_all();
    }
}

/// The decoder thread: runs the calls in order and, between them, decodes ahead while the last
/// caller asked for it and there is room.
fn run_worker(mut decoder: Box<dyn VideoDecoder>, shared: &WorkerShared, index: &FrameIndex) {
    let mut inbox = shared.lock();
    loop {
        if let Some(job) = inbox.jobs.pop_front() {
            let (result, hw) = if job.cancel.is_cancelled() {
                (Err(MediaError::Cancelled), inbox.hw)
            } else if let Some(result) = inbox.serve(job.call, index) {
                if matches!(result, Ok(Some(_))) {
                    shared.counts.served.fetch_add(1, Ordering::Relaxed);
                }
                (result, inbox.hw)
            } else {
                // What is ahead (if anything) is not this call's answer: the decoder answers.
                inbox.drop_ahead();
                let resume = !inbox.in_order;
                let returned = inbox.returned;
                drop(inbox);
                decoder.set_cancel(Some(job.cancel));
                let result = match job.call {
                    Call::Seek(t) => decoder.seek_exact(t).map(Some),
                    // Frames ahead were let go: the frame after the last one returned.
                    Call::Next if resume => next_after(decoder.as_mut(), index, returned),
                    Call::Next => decoder.next_frame(),
                };
                decoder.set_cancel(None);
                let hw = Hw::of(decoder.as_ref());
                inbox = shared.lock();
                inbox.hw = hw;
                match &result {
                    Ok(Some(frame)) => {
                        inbox.returned = Some(frame.pts);
                        inbox.in_order = true;
                    }
                    // The end, or a seek past it: the decoder stays where it was.
                    Ok(None) | Err(MediaError::OutOfRange { .. }) => {}
                    Err(_) => inbox.in_order = false,
                }
                (result, hw)
            };
            drop(inbox);
            // The caller may have stopped waiting (cancelled); that is fine.
            job.reply.send(Reply {
                result,
                is_hw: hw.is_hw,
                hw_failed: hw.failed,
            });
            inbox = shared.lock();
            continue;
        }
        if inbox.closed {
            break;
        }
        if inbox.wants_more() {
            drop(inbox);
            decoder.set_cancel(Some(shared.stop.clone()));
            let result = decoder.next_frame();
            decoder.set_cancel(None);
            let hw = Hw::of(decoder.as_ref());
            inbox = shared.lock();
            inbox.hw = hw;
            match result {
                Ok(Some(frame)) => {
                    inbox.ahead_bytes += frame_bytes(&frame);
                    inbox.ahead.push_back(Ahead::Frame(frame));
                    shared.counts.decoded.fetch_add(1, Ordering::Relaxed);
                }
                Ok(None) => inbox.ahead.push_back(Ahead::End),
                // Only the worker's own token: it is being dropped.
                Err(MediaError::Cancelled) => inbox.in_order = false,
                Err(e) => inbox.ahead.push_back(Ahead::Failed(e)),
            }
            continue;
        }
        // Nothing to do: wait for a call, room ahead or the end. Frames decoded ahead that
        // nobody asked for within AHEAD_IDLE are let go (playback stopped).
        if inbox.ahead.is_empty() {
            inbox = shared
                .work
                .wait(inbox)
                .unwrap_or_else(PoisonError::into_inner);
        } else {
            let idle = inbox.asked.elapsed();
            let limit = shared.counts.idle();
            if idle >= limit {
                inbox = rewind(inbox, decoder.as_mut(), shared, index);
                continue;
            }
            inbox = shared
                .work
                .wait_timeout(inbox, limit.saturating_sub(idle))
                .map_or_else(|e| e.into_inner().0, |(guard, _)| guard);
        }
    }
    // Calls still queued are answered "stopped" as their senders drop.
    let jobs = std::mem::take(&mut inbox.jobs);
    inbox.drop_ahead();
    drop(inbox);
    drop(jobs);
    drop(decoder);
}

/// Playback stopped: lets go of the frames decoded ahead, stops reading ahead until a call asks
/// again, and moves the decoder back to the frame after the last one a call got. Without the
/// move the decoder would sit past the frames let go, and resuming playback would decode its
/// GOP again from the keyframe (a hitch when it resumes); with it, that decode happens now,
/// while nothing waits, and the frame a reader asks for next is the one the decoder holds (a
/// seek to it returns it again). A call that comes meanwhile cancels the move and goes first.
fn rewind<'a>(
    mut inbox: MutexGuard<'a, Inbox>,
    decoder: &mut dyn VideoDecoder,
    shared: &'a WorkerShared,
    index: &FrameIndex,
) -> MutexGuard<'a, Inbox> {
    let back_to = inbox.returned.and_then(|p| {
        let n = index.frame_at(p) + 1;
        if n < index.frame_count() {
            index.time_of(n)
        } else {
            None
        }
    });
    inbox.drop_ahead();
    inbox.depth = 0;
    let Some(t) = back_to else {
        return inbox;
    };
    let token = CancelToken::new();
    inbox.rewinding = Some(token.clone());
    drop(inbox);
    decoder.set_cancel(Some(token));
    // The frame itself is not kept: the decoder holds it.
    let rewound = decoder.seek_exact(t).is_ok();
    decoder.set_cancel(None);
    let hw = Hw::of(decoder);
    let mut inbox = shared.lock();
    inbox.rewinding = None;
    inbox.hw = hw;
    if rewound {
        shared.counts.rewinds.fetch_add(1, Ordering::Relaxed);
    }
    inbox
}

/// The frame after the one with pts `returned` (the first frame without one), by seeking to it;
/// `None` past the last frame: a sequential reader's next frame once the decoder moved on.
fn next_after(
    decoder: &mut dyn VideoDecoder,
    index: &FrameIndex,
    returned: Option<Time>,
) -> Result<Option<VideoFrame>, MediaError> {
    let n = returned.map_or(0, |p| index.frame_at(p) + 1);
    match index.time_of(n) {
        Some(t) if n < index.frame_count() => decoder.seek_exact(t).map(Some),
        _ => Ok(None),
    }
}

// ---------------------------------------------------------------------------------------------
// The pool
// ---------------------------------------------------------------------------------------------

struct Idle {
    worker: Worker,
    opts: DecodeOpts,
    /// pts of the last frame it returned.
    position: Option<Time>,
    /// Pool clock at release (larger = more recent).
    used: u64,
}

#[derive(Default)]
struct State {
    index: Option<Arc<FrameIndex>>,
    idle: Vec<Idle>,
    busy: usize,
    opening: usize,
    clock: u64,
    opened: u64,
    evicted: u64,
    /// A decoder of this media went over from hardware to software: later ones open in software.
    hw_failed: bool,
    /// Whether the index says long-GOP (some frame decodes from an earlier keyframe), once known.
    long_gop: Option<bool>,
}

impl State {
    fn live(&self) -> usize {
        self.idle.len() + self.busy + self.opening
    }

    /// The index when the stream is long-GOP (worked out once per pool): then a decoder opened
    /// for either [`DecodeMode`](crate::DecodeMode) is the same decoder (frame threads, or one
    /// hardware thread, in both), and [`pick`] may hand one out for the other.
    fn long_gop_index(&mut self) -> Option<Arc<FrameIndex>> {
        let index = self.index.as_ref()?;
        let long = *self
            .long_gop
            .get_or_insert_with(|| index.max_decode_distance() > 1);
        long.then(|| Arc::clone(index))
    }
}

struct Shared {
    backend: Arc<dyn MediaBackend>,
    path: PathBuf,
    max_live: usize,
    state: Mutex<State>,
    changed: Condvar,
    /// Frames its decoders read ahead, and served from there.
    ahead: Arc<AheadCounts>,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The decoders of one media file (see the module docs). Cheap to clone; clones share the
/// decoders. `Send + Sync`: threads check decoders out concurrently.
#[derive(Clone)]
pub struct DecoderPool {
    shared: Arc<Shared>,
}

impl DecoderPool {
    /// Live decoders per media unless configured otherwise.
    pub const DEFAULT_MAX_LIVE: usize = 4;

    /// A pool for `path` on `backend` holding at most [`DEFAULT_MAX_LIVE`](Self::DEFAULT_MAX_LIVE)
    /// decoders. Nothing is opened until the first checkout.
    pub fn new(backend: Arc<dyn MediaBackend>, path: impl Into<PathBuf>) -> DecoderPool {
        DecoderPool::with_max_live(backend, path, DecoderPool::DEFAULT_MAX_LIVE)
    }

    /// A pool holding at most `max_live` decoders (at least 1).
    pub fn with_max_live(
        backend: Arc<dyn MediaBackend>,
        path: impl Into<PathBuf>,
        max_live: usize,
    ) -> DecoderPool {
        DecoderPool {
            shared: Arc::new(Shared {
                backend,
                path: path.into(),
                max_live: max_live.max(1),
                state: Mutex::new(State::default()),
                changed: Condvar::new(),
                ahead: Arc::default(),
            }),
        }
    }

    /// The same pool with a known frame index (from `cache.sqlite`), so no decoder scans the
    /// file.
    #[must_use]
    pub fn with_index(self, index: Arc<FrameIndex>) -> DecoderPool {
        self.shared.lock().index = Some(index);
        self
    }

    /// The media file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.shared.path
    }

    /// The most decoders this pool keeps.
    #[must_use]
    pub fn max_live(&self) -> usize {
        self.shared.max_live
    }

    /// The frame index, once known.
    #[must_use]
    pub fn index(&self) -> Option<Arc<FrameIndex>> {
        self.shared.lock().index.clone()
    }

    /// Decoders that exist now: checked out, idle or being opened.
    #[must_use]
    pub fn live(&self) -> usize {
        self.shared.lock().live()
    }

    /// Idle decoders.
    #[must_use]
    pub fn idle(&self) -> usize {
        self.shared.lock().idle.len()
    }

    /// Decoders opened over the pool's life.
    #[must_use]
    pub fn opened(&self) -> u64 {
        self.shared.lock().opened
    }

    /// Idle decoders closed to make room for decoders with other options.
    #[must_use]
    pub fn evicted(&self) -> u64 {
        self.shared.lock().evicted
    }

    /// Frames this pool's decoders decoded ahead of their callers, and how many of them a call
    /// got ([`DecodeOpts::read_ahead`]), over the pool's life.
    #[must_use]
    pub fn read_ahead_counts(&self) -> (u64, u64) {
        (
            self.shared.ahead.decoded.load(Ordering::Relaxed),
            self.shared.ahead.served.load(Ordering::Relaxed),
        )
    }

    /// Times a decoder let go of frames it decoded ahead because no call came for them, and
    /// moved back to the frame after the last one it returned (playback stopped), over the
    /// pool's life.
    #[must_use]
    pub fn read_ahead_rewinds(&self) -> u64 {
        self.shared.ahead.rewinds.load(Ordering::Relaxed)
    }

    /// The same pool letting go of frames decoded ahead after `idle` without a call instead of
    /// 2 s (tests, tuning).
    #[must_use]
    pub fn with_read_ahead_idle(self, idle: Wall) -> DecoderPool {
        self.shared.ahead.idle_ms.store(
            u64::try_from(idle.as_millis()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        self
    }

    /// Whether a decoder of this media went over from hardware to software after a failure
    /// ([`VideoDecoder::hw_failed`], WP-1D.04). From then on, for the pool's life (the media's
    /// session), every decoder it opens decodes in software, whatever the checkout's
    /// [`HwMode`](crate::HwMode); decoders already open keep what they have.
    #[must_use]
    pub fn hw_failed(&self) -> bool {
        self.shared.lock().hw_failed
    }

    /// Closes every idle decoder (memory pressure, the file went away). Checked-out decoders are
    /// unaffected.
    pub fn trim(&self) {
        let idle = std::mem::take(&mut self.shared.lock().idle);
        drop(idle);
        self.shared.changed.notify_all();
    }

    /// A decoder opened with `opts` (its `index` is ignored once the pool knows one), for this
    /// caller alone until released. `near` is the media time the caller will ask for first, if
    /// known: an idle decoder that can reach it by decoding forward is preferred.
    ///
    /// Waits while [`max_live`](Self::max_live) decoders are checked out. `cancel` ends the wait
    /// with [`MediaError::Cancelled`], and stays the lease's token
    /// ([`VideoDecoder::set_cancel`] replaces it). Errors from opening a decoder are passed on
    /// ([`MediaBackend::open_decoder`]).
    pub fn checkout(
        &self,
        opts: &DecodeOpts,
        near: Option<Time>,
        cancel: &CancelToken,
    ) -> Result<DecoderLease, MediaError> {
        // A cancel wakes the wait below at once (registered before the token is checked).
        let wake: Waker = {
            let shared = Arc::clone(&self.shared);
            Arc::new(move || {
                let _held = shared.lock();
                shared.changed.notify_all();
            })
        };
        let _registered = cancel.on_cancel(wake);
        let mut st = self.shared.lock();
        if st.index.is_none() {
            st.index.clone_from(&opts.index);
        }
        loop {
            cancel.check()?;
            let long_gop = st.long_gop_index();
            if let Some(i) = pick(&st.idle, opts, near, long_gop.as_deref()) {
                let idle = st.idle.swap_remove(i);
                st.busy += 1;
                drop(st);
                // The decoder keeps the options it was opened with (another mode, on a long-GOP
                // stream); the read-ahead is this caller's.
                let held = DecodeOpts {
                    read_ahead: opts.read_ahead,
                    ..idle.opts
                };
                return Ok(self.lease(idle.worker, held, idle.position, cancel));
            }
            // Only one decoder scans the file for the index; the others wait for it.
            let index_pending = st.index.is_none() && st.opening > 0;
            if !index_pending {
                if st.live() < self.shared.max_live {
                    return self.open(st, opts, None, cancel);
                }
                if let Some(i) = least_recently_used(&st.idle) {
                    let evicted = st.idle.swap_remove(i);
                    st.evicted += 1;
                    return self.open(st, opts, Some(evicted), cancel);
                }
            }
            st = self
                .shared
                .changed
                .wait_timeout(st, WAIT_SLICE)
                .map_or_else(|e| e.into_inner().0, |(guard, _)| guard);
        }
    }

    /// Returns a decoder to the pool (the same as dropping the lease).
    pub fn release(&self, lease: DecoderLease) {
        drop(lease);
    }

    /// Opens a decoder in a free slot (after closing `evicted`, whose slot it takes).
    fn open(
        &self,
        mut st: MutexGuard<'_, State>,
        opts: &DecodeOpts,
        evicted: Option<Idle>,
        cancel: &CancelToken,
    ) -> Result<DecoderLease, MediaError> {
        st.opening += 1;
        let mut with_index = opts.clone();
        with_index.index.clone_from(&st.index);
        if with_index.index.is_none() {
            with_index.index.clone_from(&opts.index);
        }
        if st.hw_failed {
            with_index.hw = HwMode::Off;
        }
        drop(st);
        drop(evicted);
        let opened = self
            .shared
            .backend
            .open_decoder(&self.shared.path, &with_index)
            .and_then(|decoder| Worker::spawn(decoder, Arc::clone(&self.shared.ahead)));
        let mut st = self.shared.lock();
        st.opening -= 1;
        let mut key = opts.clone();
        key.index = None;
        let result = match opened {
            Ok(worker) => {
                if st.index.is_none() {
                    st.index = Some(Arc::clone(&worker.index));
                }
                st.hw_failed |= worker.hw_failed;
                st.opened += 1;
                if cancel.is_cancelled() {
                    // Keep the work: the next checkout gets it.
                    st.clock += 1;
                    let used = st.clock;
                    st.idle.push(Idle {
                        worker,
                        opts: key,
                        position: None,
                        used,
                    });
                    Err(MediaError::Cancelled)
                } else {
                    st.busy += 1;
                    Ok(worker)
                }
            }
            Err(e) => Err(e),
        };
        drop(st);
        self.shared.changed.notify_all();
        result.map(|worker| self.lease(worker, opts.clone(), None, cancel))
    }

    fn lease(
        &self,
        worker: Worker,
        mut opts: DecodeOpts,
        position: Option<Time>,
        cancel: &CancelToken,
    ) -> DecoderLease {
        opts.index = None;
        DecoderLease {
            index: Arc::clone(&worker.index),
            worker: Some(worker),
            cancel: cancel.clone(),
            opts,
            position,
            broken: false,
            hw_failed_seen: false,
            shared: Arc::clone(&self.shared),
        }
    }
}

impl fmt::Debug for DecoderPool {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let st = self.shared.lock();
        f.debug_struct("DecoderPool")
            .field("path", &self.shared.path)
            .field("max_live", &self.shared.max_live)
            .field("idle", &st.idle.len())
            .field("busy", &st.busy)
            .field("opening", &st.opening)
            .field("indexed", &st.index.is_some())
            .finish()
    }
}

/// The idle decoder to hand out for `opts` and `near`: among those opened with the same
/// options, the one whose last frame is closest before `near`; else, on a long-GOP stream
/// (`long_gop` is its index), one opened for the other mode that reaches `near` by decoding
/// forward in the same GOP (playback starting where a paused frame was decoded: no decoder to
/// open, no GOP to decode again); else the most recently used with the same options.
fn pick(
    idle: &[Idle],
    opts: &DecodeOpts,
    near: Option<Time>,
    long_gop: Option<&FrameIndex>,
) -> Option<usize> {
    let candidates = || {
        idle.iter()
            .enumerate()
            .filter(|(_, d)| d.opts.same_decoder(opts))
    };
    let before = near.and_then(|t| {
        candidates()
            .filter(|(_, d)| d.position.is_some_and(|p| p <= t))
            .max_by_key(|(_, d)| d.position)
            .map(|(i, _)| i)
    });
    let other_mode = || {
        let (t, index) = (near?, long_gop?);
        let key = |time: Time| {
            index
                .frames()
                .get(index.frame_at(time))
                .map(|f| f.start_idx)
        };
        let gop = key(t)?;
        idle.iter()
            .enumerate()
            .filter(|(_, d)| d.opts.mode != opts.mode && same_but_mode(&d.opts, opts))
            .filter(|(_, d)| d.position.is_some_and(|p| p <= t && key(p) == Some(gop)))
            .max_by_key(|(_, d)| d.position)
            .map(|(i, _)| i)
    };
    before
        .or_else(other_mode)
        .or_else(|| candidates().max_by_key(|(_, d)| d.used).map(|(i, _)| i))
}

/// Whether `a` and `b` open the same decoder but for their [`DecodeMode`](crate::DecodeMode).
fn same_but_mode(a: &DecodeOpts, b: &DecodeOpts) -> bool {
    DecodeOpts {
        mode: b.mode,
        ..a.clone()
    }
    .same_decoder(b)
}

fn least_recently_used(idle: &[Idle]) -> Option<usize> {
    idle.iter()
        .enumerate()
        .min_by_key(|(_, d)| d.used)
        .map(|(i, _)| i)
}

/// A decoder checked out of a [`DecoderPool`]; a [`VideoDecoder`] itself, whose calls run on
/// the decoder's thread and return [`MediaError::Cancelled`] as soon as the token is cancelled.
/// Dropping it (or [`DecoderPool::release`]) returns the decoder to the pool.
pub struct DecoderLease {
    worker: Option<Worker>,
    index: Arc<FrameIndex>,
    cancel: CancelToken,
    opts: DecodeOpts,
    position: Option<Time>,
    broken: bool,
    /// This lease already passed its decoder's `hw_failed` on to the pool.
    hw_failed_seen: bool,
    shared: Arc<Shared>,
}

impl DecoderLease {
    /// Closes the decoder instead of returning it to the pool (its state is suspect).
    pub fn discard(mut self) {
        self.broken = true;
    }

    /// The pts of the last frame this decoder returned (in this lease or an earlier one).
    #[must_use]
    pub fn position(&self) -> Option<Time> {
        self.position
    }

    /// The options the decoder was opened with (without the index).
    #[must_use]
    pub fn opts(&self) -> &DecodeOpts {
        &self.opts
    }

    /// Runs `call`, recording the position of a returned frame or that the decoder failed.
    fn run(&mut self, call: Call) -> Result<Option<VideoFrame>, MediaError> {
        let Some(worker) = self.worker.as_mut() else {
            return Err(MediaError::Backend {
                message: "the decoder lease was already released".to_owned(),
            });
        };
        let result = worker.call(call, &self.cancel, self.opts.read_ahead);
        if worker.hw_failed && !self.hw_failed_seen {
            self.hw_failed_seen = true;
            self.shared.lock().hw_failed = true;
        }
        match &result {
            Ok(frame) => {
                if let Some(f) = frame {
                    self.position = Some(f.pts);
                }
            }
            Err(MediaError::Cancelled | MediaError::OutOfRange { .. }) => {}
            Err(_) => self.broken = true,
        }
        result
    }
}

impl VideoDecoder for DecoderLease {
    fn next_frame(&mut self) -> Result<Option<VideoFrame>, MediaError> {
        self.run(Call::Next)
    }

    fn seek_exact(&mut self, t: Time) -> Result<VideoFrame, MediaError> {
        self.run(Call::Seek(t))?.ok_or_else(|| MediaError::Backend {
            message: "the decoder answered a seek without a frame".to_owned(),
        })
    }

    fn index(&self) -> Arc<FrameIndex> {
        Arc::clone(&self.index)
    }

    /// Replaces the lease's token (`None`: a token that is never cancelled).
    fn set_cancel(&mut self, cancel: Option<CancelToken>) {
        self.cancel = cancel.unwrap_or_default();
    }

    fn is_hw(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| w.is_hw)
    }

    fn hw_failed(&self) -> bool {
        self.worker.as_ref().is_some_and(|w| w.hw_failed)
    }

    fn hw_decoder(&self) -> Option<&str> {
        self.worker
            .as_ref()
            .filter(|w| w.is_hw)
            .and_then(|w| w.hw_decoder.as_deref())
    }
}

impl Drop for DecoderLease {
    fn drop(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        let mut st = self.shared.lock();
        st.busy -= 1;
        if self.broken {
            drop(st);
            drop(worker);
        } else {
            st.clock += 1;
            let used = st.clock;
            st.idle.push(Idle {
                worker,
                opts: std::mem::take(&mut self.opts),
                position: self.position,
                used,
            });
            drop(st);
        }
        self.shared.changed.notify_all();
    }
}

impl fmt::Debug for DecoderLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecoderLease")
            .field("path", &self.shared.path)
            .field("opts", &self.opts)
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}
