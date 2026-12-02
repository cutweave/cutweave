// SPDX-License-Identifier: GPL-3.0-or-later
//! `DecoderPool` (WP-1D.03) against `FakeBackend`: bounded, reused, LRU-evicting, one index
//! scan per media, and cancellable within the WBS's 10 ms (a waiting checkout and a pending
//! seek). Runs without FFmpeg.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration as Wall, Instant};

use cutweave_media::testing::{FakeMedia, FakeVideo, fake_frame_number};
use cutweave_media::{
    CancelToken, DecodeMode, DecodeOpts, DecoderPool, FakeBackend, MediaBackend, MediaError,
    PixelFormat, VideoDecoder,
};
use cutweave_model::{FrameRate, Time};

const CLIP: &str = "/fake/pool.mp4";
/// The WBS budget for a cancel to take effect.
const CANCEL_BUDGET: Wall = Wall::from_millis(10);

fn fake() -> FakeBackend {
    FakeBackend::new().with_media(
        CLIP,
        FakeMedia::video(FakeVideo::new(32, 18, FrameRate::FPS_30, 600)),
    )
}

fn pool_on(backend: &FakeBackend, max: usize) -> DecoderPool {
    DecoderPool::with_max_live(Arc::new(backend.clone()), CLIP, max)
}

fn at(n: i64) -> Time {
    FrameRate::FPS_30.frame_to_time(n).unwrap()
}

fn seek_n(d: &mut dyn VideoDecoder, n: i64) -> u32 {
    fake_frame_number(&d.seek_exact(at(n)).unwrap()).unwrap()
}

#[test]
fn checkouts_reuse_decoders_and_scan_the_index_once() {
    let backend = fake();
    let pool = DecoderPool::new(Arc::new(backend.clone()), CLIP);
    assert_eq!(pool.max_live(), DecoderPool::DEFAULT_MAX_LIVE);
    assert_eq!((pool.live(), pool.index().is_some()), (0, false));
    let never = CancelToken::new();
    let opts = DecodeOpts::default();
    let mut leases: Vec<_> = (0..4)
        .map(|_| pool.checkout(&opts, None, &never).unwrap())
        .collect();
    for (n, lease) in [0, 10, 20, 30].into_iter().zip(leases.iter_mut()) {
        assert_eq!(i64::from(seek_n(lease, n)), n);
    }
    assert_eq!((pool.live(), pool.idle(), pool.opened()), (4, 0, 4));
    assert_eq!(
        backend.index_scans(),
        1,
        "only the first decoder scans the file"
    );
    assert_eq!(pool.index().unwrap().frame_count(), 600);
    for lease in leases.drain(..2) {
        pool.release(lease);
    }
    drop(leases);
    assert_eq!((pool.live(), pool.idle()), (4, 4));
    // Idle decoders come back instead of new ones.
    let lease = pool.checkout(&opts, None, &never).unwrap();
    assert_eq!((pool.opened(), backend.decoders_opened()), (4, 4));
    drop(lease);
    pool.trim();
    assert_eq!(pool.live(), 0);
    let _lease = pool.checkout(&opts, None, &never).unwrap();
    assert_eq!(
        backend.index_scans(),
        1,
        "the pool keeps the index after a trim"
    );
}

#[test]
fn a_known_index_is_never_rescanned() {
    let backend = fake();
    let index = Arc::new(backend.index_media(Path::new(CLIP)).unwrap());
    let pool = pool_on(&backend, 2).with_index(Arc::clone(&index));
    let mut lease = pool
        .checkout(&DecodeOpts::default(), None, &CancelToken::new())
        .unwrap();
    assert_eq!(seek_n(&mut lease, 42), 42);
    assert_eq!(backend.index_scans(), 1, "only the scan made above");
    assert!(Arc::ptr_eq(&lease.index(), &index));
}

#[test]
fn a_full_pool_makes_checkouts_wait_for_a_release() {
    let backend = fake();
    let pool = pool_on(&backend, 2);
    let never = CancelToken::new();
    let opts = DecodeOpts::default();
    let a = pool.checkout(&opts, None, &never).unwrap();
    let b = pool.checkout(&opts, None, &never).unwrap();
    let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let waiter = {
        let pool = pool.clone();
        let opts = opts.clone();
        let released = Arc::clone(&released);
        thread::spawn(move || {
            let mut c = pool.checkout(&opts, None, &CancelToken::new()).unwrap();
            let after_release = released.load(Ordering::SeqCst);
            assert_eq!(seek_n(&mut c, 5), 5);
            after_release
        })
    };
    thread::sleep(Wall::from_millis(60));
    assert_eq!(pool.live(), 2, "never more than max_live");
    released.store(true, Ordering::SeqCst);
    drop(a);
    assert!(
        waiter.join().unwrap(),
        "the third checkout got a decoder before one was released"
    );
    assert_eq!(pool.opened(), 2);
    drop(b);
}

#[test]
fn near_picks_the_decoder_that_can_decode_forward() {
    let backend = fake();
    let pool = pool_on(&backend, 4);
    let never = CancelToken::new();
    let opts = DecodeOpts::default();
    let mut first = pool.checkout(&opts, None, &never).unwrap();
    let mut second = pool.checkout(&opts, None, &never).unwrap();
    seek_n(&mut first, 100);
    seek_n(&mut second, 300);
    assert_eq!(first.position(), Some(at(100)));
    drop(first);
    drop(second);
    let for_305 = pool.checkout(&opts, Some(at(305)), &never).unwrap();
    assert_eq!(
        for_305.position(),
        Some(at(300)),
        "positioned just before 305"
    );
    let for_120 = pool.checkout(&opts, Some(at(120)), &never).unwrap();
    assert_eq!(
        for_120.position(),
        Some(at(100)),
        "positioned just before 120"
    );
    drop(for_305);
    drop(for_120);
    // Without a hint: the most recently released.
    let recent = pool.checkout(&opts, None, &never).unwrap();
    assert_eq!(recent.position(), Some(at(100)));
}

#[test]
fn other_options_evict_the_least_recently_used_idle_decoder() {
    let backend = fake();
    let pool = pool_on(&backend, 2);
    let never = CancelToken::new();
    let native = DecodeOpts::default();
    let rgba = DecodeOpts::default().with_target(PixelFormat::Rgba8);
    let mut a = pool.checkout(&native, None, &never).unwrap();
    let mut b = pool.checkout(&native, None, &never).unwrap();
    seek_n(&mut a, 1);
    seek_n(&mut b, 2);
    drop(a); // released first: least recently used
    drop(b);
    let mut thumbs = pool.checkout(&rgba, None, &never).unwrap();
    assert_eq!(pool.evicted(), 1);
    assert_eq!(pool.live(), 2);
    let f = thumbs.seek_exact(at(7)).unwrap();
    assert_eq!(f.format, PixelFormat::Rgba8);
    assert_eq!(thumbs.opts().target_pixfmt, Some(PixelFormat::Rgba8));
    // The surviving native decoder is the one used last.
    let kept = pool.checkout(&native, None, &never).unwrap();
    assert_eq!(kept.position(), Some(at(2)));
    // Modes are options too: a sequential checkout does not take a seek decoder.
    drop(kept);
    drop(thumbs);
    let seq = pool
        .checkout(
            &native.clone().with_mode(DecodeMode::Sequential),
            None,
            &never,
        )
        .unwrap();
    assert_eq!(seq.position(), None, "a new decoder");
    assert_eq!(pool.evicted(), 2);
}

#[test]
fn a_waiting_checkout_is_cancelled_within_10_ms() {
    let pool = pool_on(&fake(), 1);
    let held = pool
        .checkout(&DecodeOpts::default(), None, &CancelToken::new())
        .unwrap();
    let mut latencies = Vec::new();
    let mut token = CancelToken::new();
    for _ in 0..5 {
        token = CancelToken::new();
        let waiter = {
            let pool = pool.clone();
            let token = token.clone();
            thread::spawn(move || {
                let r = pool.checkout(&DecodeOpts::default(), None, &token);
                (r.map(|_| ()), Instant::now())
            })
        };
        thread::sleep(Wall::from_millis(30));
        let cancelled_at = Instant::now();
        token.cancel();
        let (result, returned_at) = waiter.join().unwrap();
        assert_eq!(result, Err(MediaError::Cancelled));
        latencies.push(returned_at.duration_since(cancelled_at));
    }
    latencies.sort();
    eprintln!("waiting checkout cancel latencies: {latencies:?}");
    assert!(
        latencies[latencies.len() / 2] < CANCEL_BUDGET,
        "waiting checkouts took {latencies:?} to cancel"
    );
    assert_eq!(pool.live(), 1);
    drop(held);
    // An already-cancelled token never gets a decoder.
    assert_eq!(
        pool.checkout(&DecodeOpts::default(), None, &token).err(),
        Some(MediaError::Cancelled)
    );
}

#[test]
fn a_pending_seek_is_cancelled_within_10_ms() {
    // 20 ms a frame: a seek to the end of a 12-frame GOP decodes for about 240 ms.
    let backend = fake().with_frame_cost(Wall::from_millis(20));
    let pool = pool_on(&backend, 2);
    let mut latencies = Vec::new();
    for round in 0..7_u64 {
        let token = CancelToken::new();
        let mut lease = pool.checkout(&DecodeOpts::default(), None, &token).unwrap();
        let seeker = thread::spawn(move || {
            let r = lease.seek_exact(at(11 + 120 * i64::try_from(round % 5).unwrap()));
            (r.map(|_| ()), Instant::now(), lease)
        });
        thread::sleep(Wall::from_millis(30 + 17 * round));
        let cancelled_at = Instant::now();
        token.cancel();
        let (result, returned_at, mut lease) = seeker.join().unwrap();
        assert_eq!(result, Err(MediaError::Cancelled));
        latencies.push(returned_at.duration_since(cancelled_at));
        // The decoder is still good with a fresh token, and exact.
        lease.set_cancel(Some(CancelToken::new()));
        assert_eq!(seek_n(&mut lease, 13), 13);
    }
    // The median, so that a scheduler hiccup on a loaded machine does not fail the run; the
    // worst case is printed (the cancel itself is a 1 ms poll).
    latencies.sort();
    eprintln!("pending fake seek cancel latencies: {latencies:?}");
    let median = latencies[latencies.len() / 2];
    assert!(
        median < CANCEL_BUDGET,
        "pending seeks took {latencies:?} to cancel"
    );
}

#[test]
fn discarded_and_failed_decoders_leave_the_pool() {
    let backend = fake();
    let pool = pool_on(&backend, 2);
    let never = CancelToken::new();
    let lease = pool.checkout(&DecodeOpts::default(), None, &never).unwrap();
    lease.discard();
    assert_eq!(pool.live(), 0);
    // Out of range is the caller's mistake, not the decoder's: it stays pooled.
    let mut lease = pool.checkout(&DecodeOpts::default(), None, &never).unwrap();
    assert!(matches!(
        lease.seek_exact(at(10_000)),
        Err(MediaError::OutOfRange { .. })
    ));
    drop(lease);
    assert_eq!(pool.idle(), 1);
}

#[test]
fn open_errors_pass_through_and_free_the_slot() {
    let backend = FakeBackend::new();
    let pool = DecoderPool::with_max_live(Arc::new(backend), "/no/such/file.mp4", 1);
    for _ in 0..3 {
        let err = pool
            .checkout(&DecodeOpts::default(), None, &CancelToken::new())
            .err();
        assert!(matches!(err, Some(MediaError::NotFound { .. })), "{err:?}");
    }
    assert_eq!(pool.live(), 0);
}

#[test]
fn threads_share_a_pool_without_exceeding_it() {
    let backend = fake().with_frame_cost(Wall::from_micros(200));
    let pool = pool_on(&backend, 3);
    let peak = Arc::new(AtomicUsize::new(0));
    let threads: Vec<_> = (0..8_u64)
        .map(|t| {
            let pool = pool.clone();
            let peak = Arc::clone(&peak);
            thread::spawn(move || {
                let mut x = t.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
                for _ in 0..25 {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    let n = i64::try_from(x % 600).unwrap();
                    let mut lease = pool
                        .checkout(&DecodeOpts::default(), Some(at(n)), &CancelToken::new())
                        .unwrap();
                    peak.fetch_max(pool.live(), Ordering::Relaxed);
                    assert_eq!(seek_n(&mut lease, n), u32::try_from(n).unwrap());
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert!(peak.load(Ordering::Relaxed) <= 3, "live peaked at {peak:?}");
    assert!(pool.opened() <= 3);
    assert_eq!(backend.index_scans(), 1);
}

/// Options of a playback checkout that keeps 4 frames decoded ahead (issue #311).
fn playing() -> DecodeOpts {
    DecodeOpts::default()
        .with_mode(DecodeMode::Sequential)
        .with_read_ahead(4)
}

/// Waits (at most 10 s) until `pool`'s decoders have decoded `n` frames ahead in all.
fn wait_read_ahead(pool: &DecoderPool, n: u64) {
    let deadline = Instant::now() + Wall::from_secs(10);
    while pool.read_ahead_counts().0 < n {
        assert!(
            Instant::now() < deadline,
            "decoded {:?} ahead (decoded, served), waited for {n}",
            pool.read_ahead_counts()
        );
        thread::sleep(Wall::from_millis(1));
    }
}

#[test]
fn read_ahead_decodes_the_next_frames_between_calls_and_serves_them() {
    // 5 ms a frame, so the frames ahead are decoded while the caller is elsewhere.
    let backend = fake().with_frame_cost(Wall::from_millis(5));
    let pool = pool_on(&backend, 2);
    let never = CancelToken::new();
    let mut lease = pool.checkout(&playing(), Some(at(30)), &never).unwrap();
    assert_eq!(seek_n(&mut lease, 30), 30);
    // Released between frames, as the preview does.
    drop(lease);
    wait_read_ahead(&pool, 4);
    thread::sleep(Wall::from_millis(30));
    assert_eq!(
        pool.read_ahead_counts(),
        (4, 0),
        "no more frames than asked for"
    );
    for n in 31..=34 {
        let mut lease = pool.checkout(&playing(), Some(at(n)), &never).unwrap();
        assert_eq!(i64::from(seek_n(&mut lease, n)), n);
        assert_eq!(lease.position(), Some(at(n)));
    }
    assert_eq!(
        pool.read_ahead_counts().1,
        4,
        "each of the four came from the frames decoded ahead"
    );
    // Without the read-ahead nothing is decoded between calls.
    let quiet = pool_on(&backend, 1);
    let plain = DecodeOpts::default().with_mode(DecodeMode::Sequential);
    let mut lease = quiet.checkout(&plain, None, &never).unwrap();
    assert_eq!(seek_n(&mut lease, 30), 30);
    drop(lease);
    thread::sleep(Wall::from_millis(50));
    assert_eq!(quiet.read_ahead_counts(), (0, 0));
}

#[test]
fn frames_read_ahead_are_the_frames_a_seek_returns() {
    let backend = fake();
    let pool = pool_on(&backend, 2);
    let reference = pool_on(&backend, 1);
    let never = CancelToken::new();
    // Playback order with a skipped frame, a repeat, a jump ahead and one back, and the end of
    // the stream (frame 599 is the last).
    for n in [
        10, 11, 12, 14, 15, 40, 41, 41, 42, 5, 6, 7, 596, 597, 598, 599,
    ] {
        let mut lease = pool.checkout(&playing(), Some(at(n)), &never).unwrap();
        let got = lease.seek_exact(at(n)).unwrap();
        drop(lease);
        let mut plain = reference
            .checkout(&DecodeOpts::default(), Some(at(n)), &never)
            .unwrap();
        assert_eq!(got, plain.seek_exact(at(n)).unwrap(), "frame {n}");
        // Time for the decoder thread to decode ahead, as between two frames of playback.
        thread::sleep(Wall::from_millis(5));
    }
    assert!(
        pool.read_ahead_counts().1 > 0,
        "some frames came from the read-ahead: {:?}",
        pool.read_ahead_counts()
    );
    // Past the end: the decoder's own answer.
    let mut lease = pool.checkout(&playing(), None, &never).unwrap();
    assert!(matches!(
        lease.seek_exact(at(600)),
        Err(MediaError::OutOfRange { .. })
    ));
}

#[test]
fn next_frame_reads_on_in_order_through_the_read_ahead_to_the_end() {
    let backend = fake();
    let pool = pool_on(&backend, 1);
    let never = CancelToken::new();
    let mut lease = pool.checkout(&playing(), None, &never).unwrap();
    assert_eq!(seek_n(&mut lease, 590), 590);
    for n in 591..600 {
        let frame = lease.next_frame().unwrap().unwrap();
        assert_eq!(fake_frame_number(&frame), Some(n));
        thread::sleep(Wall::from_millis(2));
    }
    assert_eq!(lease.next_frame().unwrap(), None);
    assert_eq!(lease.next_frame().unwrap(), None, "the end stays the end");
    // A seek back from the end, then on in order.
    assert_eq!(seek_n(&mut lease, 100), 100);
    thread::sleep(Wall::from_millis(5));
    let frame = lease.next_frame().unwrap().unwrap();
    assert_eq!(fake_frame_number(&frame), Some(101));
}

#[test]
fn frames_nobody_asks_for_are_let_go_and_reading_on_stays_in_order() {
    // One 300-frame GOP, 2 ms a frame: a decode from the keyframe to frame 251 takes 0.5 s.
    let backend = FakeBackend::new()
        .with_frame_cost(Wall::from_millis(2))
        .with_media(
            CLIP,
            FakeMedia::video(FakeVideo::new(32, 18, FrameRate::FPS_30, 600).with_gop(300)),
        );
    let pool = pool_on(&backend, 1).with_read_ahead_idle(Wall::from_millis(100));
    let never = CancelToken::new();
    let mut lease = pool.checkout(&playing(), None, &never).unwrap();
    assert_eq!(seek_n(&mut lease, 250), 250);
    drop(lease);
    wait_read_ahead(&pool, 4);
    // Playback stopped: the frames decoded ahead are let go after the idle time, and the
    // decoder goes back to frame 251 meanwhile (it was at 254).
    let deadline = Instant::now() + Wall::from_secs(20);
    while pool.read_ahead_rewinds() == 0 {
        assert!(Instant::now() < deadline, "never rewound");
        thread::sleep(Wall::from_millis(5));
    }
    // So playback resumes at once, in order, without decoding the GOP again.
    let mut lease = pool.checkout(&playing(), None, &never).unwrap();
    let asked = Instant::now();
    let frame = lease.next_frame().unwrap().unwrap();
    let took = asked.elapsed();
    assert_eq!(fake_frame_number(&frame), Some(251));
    assert_eq!(
        pool.read_ahead_counts().1,
        0,
        "251 was not served from the frames let go"
    );
    assert!(
        took < Wall::from_millis(250),
        "resuming took {took:?}: the GOP was decoded again"
    );
    drop(lease);
    // A call while the decoder rewinds goes first.
    let mut lease = pool.checkout(&playing(), None, &never).unwrap();
    assert_eq!(seek_n(&mut lease, 260), 260);
    drop(lease);
    wait_read_ahead(&pool, 8);
    let rewinds = pool.read_ahead_rewinds();
    thread::sleep(Wall::from_millis(150));
    let mut lease = pool.checkout(&playing(), None, &never).unwrap();
    let asked = Instant::now();
    // 101 frames from the keyframe: 0.2 s; behind the whole rewind it would be 0.7 s.
    assert_eq!(seek_n(&mut lease, 100), 100);
    let took = asked.elapsed();
    assert_eq!(seek_n(&mut lease, 101), 101);
    assert!(pool.read_ahead_rewinds() <= rewinds + 1);
    assert!(
        took < Wall::from_millis(450),
        "the seek waited {took:?} for the rewind"
    );
}

#[test]
fn playback_starts_on_the_decoder_of_the_paused_frame_of_a_long_gop_stream() {
    let backend = fake();
    let pool = pool_on(&backend, 4);
    let never = CancelToken::new();
    // The paused frame, decoded for a seek (frame 30: the GOP of frames 24..=35).
    let mut paused = pool
        .checkout(&DecodeOpts::default(), Some(at(30)), &never)
        .unwrap();
    assert_eq!(seek_n(&mut paused, 30), 30);
    drop(paused);
    // Playback from there takes that decoder: nothing to open, frame 31 is one decode away.
    let mut playing_lease = pool.checkout(&playing(), Some(at(31)), &never).unwrap();
    assert_eq!(pool.opened(), 1, "the seek decoder plays on");
    assert_eq!(
        playing_lease.opts().mode,
        DecodeMode::Seek,
        "it keeps its options"
    );
    assert_eq!(
        playing_lease.opts().read_ahead,
        4,
        "the read-ahead is the caller's"
    );
    assert_eq!(seek_n(&mut playing_lease, 31), 31);
    drop(playing_lease);
    // Playback keeps it, also into the next GOP (frame 36 starts it).
    let mut lease = pool.checkout(&playing(), Some(at(40)), &never).unwrap();
    assert_eq!(pool.opened(), 1);
    assert_eq!(seek_n(&mut lease, 40), 40);
    drop(lease);
    // A decoder of the other mode past the frame asked for is not taken: a new one opens.
    let mut lease = pool.checkout(&playing(), Some(at(20)), &never).unwrap();
    assert_eq!(pool.opened(), 2);
    assert_eq!(seek_n(&mut lease, 20), 20);
    drop(lease);
    // The closest decoder before the frame wins whatever its mode: a paused frame at 200 is
    // where playback resumes, not the playback decoder left at 20.
    let mut paused = pool
        .checkout(&DecodeOpts::default(), Some(at(200)), &never)
        .unwrap();
    assert_eq!(seek_n(&mut paused, 200), 200);
    drop(paused);
    let lease = pool.checkout(&playing(), Some(at(201)), &never).unwrap();
    assert_eq!(lease.position(), Some(at(200)));
    drop(lease);

    // An intra stream: the modes thread differently, so they never share a decoder.
    let intra = FakeBackend::new().with_media(
        CLIP,
        FakeMedia::video(FakeVideo::new(32, 18, FrameRate::FPS_30, 600).with_gop(1)),
    );
    let pool = pool_on(&intra, 4);
    let mut paused = pool
        .checkout(&DecodeOpts::default(), Some(at(30)), &never)
        .unwrap();
    assert_eq!(seek_n(&mut paused, 30), 30);
    drop(paused);
    let _lease = pool.checkout(&playing(), Some(at(31)), &never).unwrap();
    assert_eq!(pool.opened(), 2);
}

#[test]
fn the_read_ahead_is_the_callers_not_the_decoders() {
    let backend = fake();
    let pool = pool_on(&backend, 1);
    let never = CancelToken::new();
    let mut lease = pool.checkout(&playing(), None, &never).unwrap();
    assert_eq!(seek_n(&mut lease, 30), 30);
    drop(lease);
    wait_read_ahead(&pool, 4);
    // The same decoder for a reader that does not ask for it (a reverse read-back): it reads
    // nothing ahead after its calls.
    let quiet = DecodeOpts::default().with_mode(DecodeMode::Sequential);
    let mut lease = pool.checkout(&quiet, Some(at(200)), &never).unwrap();
    assert_eq!(lease.opts().read_ahead, 0);
    assert_eq!(seek_n(&mut lease, 200), 200);
    drop(lease);
    thread::sleep(Wall::from_millis(50));
    assert_eq!(pool.read_ahead_counts().0, 4);
}
