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

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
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

/// The GPU as it arrives (see the module docs).
pub(crate) struct LateGpu {
    state: Mutex<State>,
    changed: Condvar,
    settled: AtomicBool,
}

impl std::fmt::Debug for LateGpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LateGpu")
            .field("settled", &self.is_settled())
            .finish_non_exhaustive()
    }
}

impl LateGpu {
    pub(crate) fn new() -> LateGpu {
        LateGpu {
            state: Mutex::new(State {
                settled: false,
                ctx: None,
                frame: None,
                preview: None,
            }),
            changed: Condvar::new(),
            settled: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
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
        // looks like a slow render.
        let began = Instant::now();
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
}
