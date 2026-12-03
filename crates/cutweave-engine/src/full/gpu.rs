// SPDX-License-Identifier: GPL-3.0-or-later
//! The full engine's GPU, opened on its own thread (WP-1I.05; arch §8, §19).
//!
//! Opening a wgpu device costs 1.8 to 2.6 s on every backend and adapter measured (issue #232),
//! and much more the first time a user profile runs the driver (it builds its shader caches: 5
//! to 15 s on a fresh Windows profile). That was about 90% of an engine start, so since
//! [ADR-0051](../../../../docs/adr/0051-ready-before-the-gpu-device.md) **no engine waits for
//! it**: the device opens on `cw-gpu-init` while the rest starts, and the ready line is reported
//! without it. `ready` promises the server, the command surface and a project — not a device.
//!
//! What that means for the parts that need one:
//!
//! - `render.frame` and exports **wait** for the device (up to [`RENDER_WAIT`]) and then work;
//!   without one they render on the CPU reference renderer.
//! - Preview shows black frames until the device arrives, then re-renders the current frame.
//! - A device that cannot be opened at all is reported from the **running** engine: the engine
//!   falls back to the software adapter, then to the CPU, and says so with
//!   `engine.degraded{subsystem: "gpu"}`, which [`FullHandle::degraded`](super::FullHandle)
//!   also keeps. It no longer exits 11 during launch; exit 11 keeps its meaning for a GPU
//!   failure detected before the ready line is claimed, which now means only one that stops the
//!   `cw-gpu-init` thread from starting at all.
//!
//! **A one-shot engine opens no device until something needs one** (issue #420). It runs one
//! request (`cutweave exec`, `query`, `render`) and stops, and most requests never draw. Opened
//! at start, the device was wasted work its shutdown then waited for, because shutdown joins
//! `cw-gpu-init`: seconds on every call, and for ever where the driver never answers (a D3D12
//! device in a fresh Windows profile on a separate desktop hung the user flows). So there the
//! opener is [`deferred`](LateGpu::deferred) and the first `render.frame`, export or frame import
//! starts it ([`LateGpu::demand`]), then waits as above; preview never asks for it, since a
//! one-shot engine's preview goes nowhere. The app's engine and a headless one still open it at
//! start, where preview and agents need it soon.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use cutweave_render::gpu::{
    AdapterChoice, Compositor, CompositorOptions, GpuContext, GpuFrameBackend,
};
use cutweave_render::graph::{GraphOptions, RenderGraph};
use cutweave_render::query::FrameBackend;
use cutweave_render::{FrameSource, Image, SceneDescription};

use super::frames::MediaFrames;

/// How long a `render.frame` or export waits for a GPU that is still opening.
pub const RENDER_WAIT: Duration = Duration::from_secs(60);

/// A device and the two compositors (`render.frame` and export; preview).
pub(crate) type Opened = (GpuContext, Compositor, Compositor);

struct State {
    /// Whether the device finished opening (or is known to be absent).
    settled: bool,
    ctx: Option<GpuContext>,
    frame: Option<Compositor>,
    preview: Option<Compositor>,
}

/// Starts the thread that opens the device and settles it into the [`LateGpu`] it is given.
pub(crate) type OpenGpu = Box<dyn FnOnce(Arc<LateGpu>) -> io::Result<JoinHandle<()>> + Send>;

/// Whether the device has been asked for.
enum Opener {
    /// Not yet: [`LateGpu::demand`] starts it.
    Waiting(OpenGpu),
    /// Asked for: the thread opening it (`None` while it is being started, or if it could not
    /// be), joined at shutdown.
    Started(Option<JoinHandle<()>>),
    /// Nothing opens a device any more (shut down, or a GPU settled by hand).
    Closed,
}

/// The GPU as it arrives (see the module docs).
pub(crate) struct LateGpu {
    state: Mutex<State>,
    changed: Condvar,
    settled: AtomicBool,
    opener: Mutex<Opener>,
}

impl std::fmt::Debug for LateGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LateGpu")
            .field("settled", &self.is_settled())
            .finish_non_exhaustive()
    }
}

impl LateGpu {
    /// A GPU that is settled by hand ([`settle`](Self::settle)); nothing opens it (tests).
    #[cfg(test)]
    pub(crate) fn new() -> LateGpu {
        LateGpu::with_opener(Opener::Closed)
    }

    /// A GPU that `open` opens once something asks for it ([`demand`](Self::demand)).
    pub(crate) fn deferred(open: OpenGpu) -> LateGpu {
        LateGpu::with_opener(Opener::Waiting(open))
    }

    fn with_opener(opener: Opener) -> LateGpu {
        LateGpu {
            state: Mutex::new(State {
                settled: false,
                ctx: None,
                frame: None,
                preview: None,
            }),
            changed: Condvar::new(),
            settled: AtomicBool::new(false),
            opener: Mutex::new(opener),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_opener(&self) -> MutexGuard<'_, Opener> {
        self.opener.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts opening the device unless that has started already (or the GPU is closed).
    ///
    /// # Errors
    /// The opening thread could not be started; the GPU is then settled without a device, so
    /// whoever waits for it renders on the CPU.
    pub(crate) fn demand(self: &Arc<Self>) -> io::Result<()> {
        let mut opener = self.lock_opener();
        let open = match std::mem::replace(&mut *opener, Opener::Started(None)) {
            Opener::Waiting(open) => open,
            other => {
                *opener = other;
                return Ok(());
            }
        };
        match open(Arc::clone(self)) {
            Ok(thread) => {
                *opener = Opener::Started(Some(thread));
                Ok(())
            }
            Err(e) => {
                drop(opener);
                self.settle(None);
                Err(e)
            }
        }
    }

    /// Shutdown: waits for a device that is still opening (joins its thread), and makes sure one
    /// that was never asked for is not opened any more. A waiter, if any, then renders on the CPU.
    pub(crate) fn stop(&self) {
        let opener = std::mem::replace(&mut *self.lock_opener(), Opener::Closed);
        match opener {
            Opener::Waiting(_) => self.settle(None),
            Opener::Started(Some(thread)) => {
                if !self.is_settled() {
                    tracing::info!("waiting for the GPU device that is still opening");
                }
                if thread.join().is_err() {
                    tracing::error!("the GPU thread panicked");
                }
            }
            Opener::Started(None) | Opener::Closed => {}
        }
    }

    /// Whether the GPU is open (or known to be absent).
    pub(crate) fn is_settled(&self) -> bool {
        self.settled.load(Ordering::Acquire)
    }

    /// Whether a device is open.
    pub(crate) fn has_gpu(&self) -> bool {
        self.lock().ctx.is_some()
    }

    /// The adapter's key, once open.
    pub(crate) fn adapter(&self) -> Option<String> {
        self.lock().ctx.as_ref().map(|c| c.info().key.clone())
    }

    /// The adapter in use, once open (`media.capabilities`).
    pub(crate) fn adapter_info(&self) -> Option<cutweave_render::gpu::AdapterInfo> {
        self.lock().ctx.as_ref().map(|c| c.info().clone())
    }

    /// Installs the result: a device, or `None` for CPU rendering. Whatever happened, the
    /// engine is already serving (ADR-0051), so a failure arrives here as `None` after the
    /// fallbacks were tried, never as a reason that could fail the start.
    pub(crate) fn settle(&self, opened: Option<Opened>) {
        let mut st = self.lock();
        if let Some((ctx, frame, preview)) = opened {
            st.ctx = Some(ctx);
            st.frame = Some(frame);
            st.preview = Some(preview);
        }
        st.settled = true;
        self.settled.store(true, Ordering::Release);
        self.changed.notify_all();
    }

    /// Waits up to `timeout` for the GPU to settle; whether it did.
    fn wait_settled(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut st = self.lock();
        while !st.settled {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            st = self
                .changed
                .wait_timeout(st, left)
                .map_or_else(|e| e.into_inner().0, |(g, _)| g);
        }
        true
    }

    /// The preview compositor, lent to one playback session at a time.
    pub(crate) fn take_preview(&self) -> Option<Compositor> {
        self.lock().preview.take()
    }

    /// Gives the preview compositor back (the session ended).
    pub(crate) fn return_preview(&self, compositor: Compositor) {
        self.lock().preview = Some(compositor);
    }

    /// The `render.frame` / export compositor (taken once by [`LateRenderer`]).
    fn take_frame(&self) -> Option<Compositor> {
        self.lock().frame.take()
    }

    /// Drops the device and the compositors (shutdown).
    pub(crate) fn close(&self) {
        let mut st = self.lock();
        st.frame = None;
        st.preview = None;
        st.ctx = None;
    }
}

/// Opens the device and both compositors on `choice`.
pub(crate) fn open(choice: &AdapterChoice) -> Result<Opened, String> {
    let began = Instant::now();
    let ctx = GpuContext::new(choice).map_err(|e| e.to_string())?;
    let device = began.elapsed();
    let frame =
        Compositor::new(ctx.clone(), CompositorOptions::default()).map_err(|e| e.to_string())?;
    // Playback never waits for a glyph the atlas has not generated yet (it draws a frame or two
    // later); `render.frame` and exports, above, wait for every glyph.
    let preview = Compositor::new(
        ctx.clone(),
        CompositorOptions {
            text_mode: cutweave_text::msdf::Mode::Preview,
            ..CompositorOptions::default()
        },
    )
    .map_err(|e| e.to_string())?;
    tracing::info!(
        adapter = %ctx.info().key,
        device_ms = crate::startup::ms(device),
        compositors_ms = crate::startup::ms(began.elapsed().saturating_sub(device)),
        "GPU device and compositors open"
    );
    Ok((ctx, frame, preview))
}

/// The renderer of `render.frame` and exports: the GPU compositor once it is open, the CPU
/// reference renderer without a GPU (see the module docs).
pub(crate) struct LateRenderer {
    gpu: Arc<LateGpu>,
    frames: Arc<MediaFrames>,
    backend: Option<GpuFrameBackend>,
    cpu: bool,
}

impl LateRenderer {
    pub(crate) fn new(gpu: Arc<LateGpu>, frames: Arc<MediaFrames>) -> LateRenderer {
        LateRenderer {
            gpu,
            frames,
            backend: None,
            cpu: false,
        }
    }

    /// Fetches the GPU backend once the device settled (waiting for it up to [`RENDER_WAIT`]).
    fn ready(&mut self) {
        if self.backend.is_some() || self.cpu {
            return;
        }
        // The engine reports ready before the device is open (ADR-0051), so the first frame
        // asked for is the one that waits for it; the wait is logged, since from outside it
        // looks like a slow render. A one-shot engine opens it only now.
        let began = Instant::now();
        if let Err(e) = self.gpu.demand() {
            tracing::warn!(error = %e, "no GPU thread; this frame renders on the CPU");
        }
        if !self.gpu.wait_settled(RENDER_WAIT) {
            tracing::warn!("the GPU did not open in time; this frame renders on the CPU");
            return;
        }
        if began.elapsed() > Duration::from_millis(100) {
            tracing::info!(
                waited_ms = crate::startup::ms(began.elapsed()),
                "a frame waited for the GPU device to open"
            );
        }
        match self.gpu.take_frame() {
            Some(compositor) => {
                let source: Arc<dyn FrameSource + Send + Sync> = Arc::clone(&self.frames) as _;
                self.backend = Some(GpuFrameBackend::new(compositor, source));
            }
            None => self.cpu = true,
        }
    }
}

impl FrameBackend for LateRenderer {
    fn frame_source(&self) -> &dyn FrameSource {
        &*self.frames
    }

    fn graph_options(&self) -> GraphOptions {
        // The compositor's (`CompositorOptions::default().graph`), the same on the CPU.
        CompositorOptions::default().graph
    }

    fn rasterize(
        &mut self,
        scene: &SceneDescription,
        graph: &RenderGraph,
    ) -> Result<Image, String> {
        self.ready();
        match self.backend.as_mut() {
            Some(gpu) => gpu.rasterize(scene, graph),
            None => cutweave_render::reference::render(
                scene,
                graph.target,
                &*self.frames,
                &self.graph_options(),
            )
            .map_err(|e| e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn a_device_that_arrives_wakes_whoever_waits_for_it() {
        let gpu = Arc::new(LateGpu::new());
        let opener = Arc::clone(&gpu);
        let thread = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            opener.settle(None);
        });
        let waited = Instant::now();
        // A `render.frame` waits here instead of the start doing it (ADR-0051).
        assert!(gpu.wait_settled(Duration::from_secs(30)));
        assert!(waited.elapsed() < Duration::from_secs(30));
        assert!(gpu.is_settled());
        thread.join().unwrap();
    }

    #[test]
    fn waiting_for_a_device_that_never_arrives_gives_up_and_says_so() {
        let gpu = LateGpu::new();
        assert!(!gpu.wait_settled(Duration::from_millis(20)));
        assert!(!gpu.is_settled());
        assert!(!gpu.has_gpu());
    }

    #[test]
    fn a_gpu_that_cannot_be_opened_settles_without_a_device() {
        // The thread tried the adapter, then the software fallback, and found nothing: the
        // engine goes on rendering on the CPU, and `engine.degraded` has already been sent.
        let gpu = LateGpu::new();
        gpu.settle(None);
        assert!(gpu.is_settled());
        assert!(!gpu.has_gpu());
        assert_eq!(gpu.adapter(), None);
    }

    /// A deferred GPU (#420) whose opener counts its calls and starts a thread that settles only
    /// once `release` sends (or is dropped): a driver that does not answer until then.
    fn unanswered() -> (Arc<LateGpu>, Arc<AtomicUsize>, mpsc::Sender<()>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let (release, released) = mpsc::channel::<()>();
        let counter = Arc::clone(&asked);
        let gpu = Arc::new(LateGpu::deferred(Box::new(move |gpu: Arc<LateGpu>| {
            counter.fetch_add(1, Ordering::SeqCst);
            std::thread::Builder::new().spawn(move || {
                let _ = released.recv();
                gpu.settle(None);
            })
        })));
        (gpu, asked, release)
    }

    #[test]
    fn a_device_nobody_asks_for_is_never_opened_and_stopping_does_not_wait_for_it() {
        let (gpu, asked, _release) = unanswered();
        assert!(!gpu.is_settled());
        // A one-shot engine's shutdown: nothing asked for the device, so nothing is waited for,
        // although this one, once started, would not open until the test said so.
        gpu.stop();
        assert_eq!(
            asked.load(Ordering::SeqCst),
            0,
            "the device started opening"
        );
        // Whoever asks afterwards is not left waiting: there is no device, render on the CPU.
        assert!(gpu.is_settled() && !gpu.has_gpu());
        gpu.demand().unwrap();
        assert_eq!(
            asked.load(Ordering::SeqCst),
            0,
            "a stopped GPU started opening"
        );
    }

    #[test]
    fn the_first_request_that_needs_the_device_opens_it_and_stopping_waits_for_it() {
        let (gpu, asked, release) = unanswered();
        gpu.demand().unwrap();
        gpu.demand().unwrap();
        assert_eq!(
            asked.load(Ordering::SeqCst),
            1,
            "the device was opened twice"
        );
        assert!(!gpu.wait_settled(Duration::from_millis(20)));
        // Shutdown waits for a device that is still opening (its thread is joined).
        let (done, stopped) = mpsc::channel();
        let stopping = std::thread::spawn({
            let gpu = Arc::clone(&gpu);
            move || {
                gpu.stop();
                let _ = done.send(());
            }
        });
        assert!(
            stopped.recv_timeout(Duration::from_millis(50)).is_err(),
            "stopping returned while the device was still opening"
        );
        release.send(()).unwrap();
        stopping.join().unwrap();
        assert!(gpu.is_settled());
    }
}
