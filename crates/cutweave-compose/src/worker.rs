// SPDX-License-Identifier: GPL-3.0-or-later
//! [`SceneWorker`]: a [`QuickJsRuntime`] on a thread of its own, with a watchdog.
//!
//! QuickJS runtimes are not `Send`, and the interrupt that enforces the frame time limit is only
//! polled in bytecode: a native builtin (a huge sort) can run past it (S4b finding 15). The
//! worker gives the engine a `Send` handle and a backstop: when a frame has not come back within
//! the watchdog time, the caller gets a placeholder at once and the worker is abandoned (its
//! thread ends when the call returns; nothing waits for it). The owner then spawns a new one.

use std::sync::Arc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::diagnostic::{Diagnostic, codes};
use crate::frame::{Frame, FrameInput, SceneSize, placeholder};
use crate::runtime::{CompositionDescription, Limits, LoadError, QuickJsRuntime, SceneRuntime};
use crate::transpile::Compiled;

/// The native stack of a worker thread: far above the JS stack limit (S4b finding 11).
const STACK_BYTES: usize = 8 << 20;

/// Why a worker could not start.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum WorkerError {
    /// The composition did not load.
    #[error(transparent)]
    Load(#[from] LoadError),
    /// The thread could not be started.
    #[error("the composition worker could not start: {0}")]
    Spawn(String),
}

/// A frame request: an owned copy of a [`FrameInput`].
struct Request {
    frame: i64,
    frames: i64,
    rate: cutweave_model::FrameRate,
    size: SceneSize,
    props: Arc<serde_json::Value>,
    seed: u32,
    reply: mpsc::Sender<Frame>,
}

/// A composition runtime on its own thread.
pub struct SceneWorker {
    requests: Option<mpsc::Sender<Request>>,
    thread: Option<thread::JoinHandle<()>>,
    description: CompositionDescription,
    watchdog: Duration,
    wedged: bool,
}

impl SceneWorker {
    /// Starts a thread, loads `compiled` there, and waits for its description.
    ///
    /// The watchdog defaults to four times the hard frame limit plus 50 ms (250 ms by default).
    ///
    /// # Errors
    /// [`WorkerError::Load`] when the composition does not load, [`WorkerError::Spawn`] when no
    /// thread could be started.
    pub fn spawn(compiled: Compiled, limits: Limits) -> Result<SceneWorker, WorkerError> {
        let (requests, inbox) = mpsc::channel::<Request>();
        let (ready, loaded) = mpsc::channel::<Result<CompositionDescription, LoadError>>();
        let thread = thread::Builder::new()
            .name("cutweave-compose".into())
            .stack_size(STACK_BYTES)
            .spawn(move || {
                let mut runtime = match QuickJsRuntime::new(&compiled, limits) {
                    Ok(r) => {
                        let _ = ready.send(Ok(r.description().clone()));
                        r
                    }
                    Err(e) => {
                        let _ = ready.send(Err(e));
                        return;
                    }
                };
                while let Ok(req) = inbox.recv() {
                    let input = FrameInput {
                        frame: req.frame,
                        frames: req.frames,
                        rate: req.rate,
                        size: req.size,
                        props: &req.props,
                        seed: req.seed,
                    };
                    let _ = req.reply.send(runtime.eval(&input));
                }
            })
            .map_err(|e| WorkerError::Spawn(e.to_string()))?;
        let description = match loaded.recv() {
            Ok(Ok(d)) => d,
            Ok(Err(e)) => {
                let _ = thread.join();
                return Err(WorkerError::Load(e));
            }
            Err(_) => {
                let _ = thread.join();
                return Err(WorkerError::Spawn(
                    "the worker stopped while loading".into(),
                ));
            }
        };
        let watchdog = limits.hard_time.saturating_mul(4) + Duration::from_millis(50);
        Ok(SceneWorker {
            requests: Some(requests),
            thread: Some(thread),
            description,
            watchdog,
            wedged: false,
        })
    }

    /// The composition's description.
    #[must_use]
    pub fn description(&self) -> &CompositionDescription {
        &self.description
    }

    /// Changes how long [`eval`](Self::eval) waits before it abandons the worker.
    pub fn set_watchdog(&mut self, watchdog: Duration) {
        self.watchdog = watchdog;
    }

    /// Whether the worker was abandoned (a frame outlived the watchdog, or the thread died):
    /// every later frame is a placeholder; spawn a new worker.
    #[must_use]
    pub fn is_wedged(&self) -> bool {
        self.wedged
    }

    fn fail(&mut self, size: SceneSize, d: Diagnostic) -> Frame {
        self.wedged = true;
        // Dropping the sender ends the thread's loop once it is free; nothing waits for it.
        self.requests = None;
        self.thread = None;
        Frame {
            scene: Arc::new(placeholder(size, &d)),
            error: Some(d),
            warnings: Vec::new(),
            logs: Vec::new(),
            cached: false,
        }
    }

    /// Evaluates a frame on the worker; like [`SceneRuntime::eval`], it always gives a scene.
    pub fn eval(&mut self, input: &FrameInput<'_>) -> Frame {
        let stopped = || {
            Diagnostic::error(
                codes::ENGINE,
                "the composition's worker stopped; it has to be started again",
            )
        };
        let Some(requests) = &self.requests else {
            return self.fail(input.size, stopped());
        };
        let (reply, answer) = mpsc::channel();
        let req = Request {
            frame: input.frame,
            frames: input.frames,
            rate: input.rate,
            size: input.size,
            props: Arc::new(input.props.clone()),
            seed: input.seed,
            reply,
        };
        if requests.send(req).is_err() {
            return self.fail(input.size, stopped());
        }
        match answer.recv_timeout(self.watchdog) {
            Ok(frame) => frame,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                tracing::warn!(id = %self.description.id, frame = input.frame, "composition worker abandoned by the watchdog");
                let d = Diagnostic::error(
                    codes::TIMEOUT,
                    format!(
                        "the frame did not finish within {} ms; the composition's worker was abandoned",
                        self.watchdog.as_millis()
                    ),
                );
                self.fail(input.size, d)
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => self.fail(input.size, stopped()),
        }
    }
}

impl std::fmt::Debug for SceneWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SceneWorker")
            .field("id", &self.description.id)
            .field("wedged", &self.wedged)
            .finish_non_exhaustive()
    }
}

impl Drop for SceneWorker {
    fn drop(&mut self) {
        self.requests = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
