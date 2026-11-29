// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-client ordering of the transport commands (ADR-0049, issue #275).
//!
//! The transport commands are fire-and-forget: a client sends `view.seek` and then
//! `view.play` without waiting for the first to answer, and before this the engine served the
//! two concurrently, so two keys pressed within about 50 ms could take effect in the wrong
//! order. Here each connection gets a queue of its own: the engine takes a client's next
//! transport command only once the previous one has been applied.
//!
//! Two properties matter as much as the ordering itself, and both come out of the shape below.
//!
//! The position in the queue is taken by [`TransportQueues::submit`], which only pushes and
//! returns; it never runs the command and never waits. So the order is fixed where the client's
//! commands are still in the order it sent them — on the thread that read them off the socket —
//! rather than wherever their tasks happen to get scheduled.
//!
//! And the queue is per connection and holds nothing but transport commands. A document edit
//! is not in it, so a transport command never waits behind one; another client's commands are
//! in another queue, drained by a blocking task of its own, so two clients are not ordered
//! against each other and neither can hold up the other.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use cutweave_commands::{CmdError, ConnId};
use tokio::sync::oneshot;

use crate::dispatch::Reply;

/// Applying one transport command: the dispatch the queue defers, with everything it needs
/// already captured.
type Work = Box<dyn FnOnce() -> Result<Reply, CmdError> + Send + 'static>;

/// A locked value, poison ignored (a panicked call leaves no torn state here).
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One queued command and where its reply goes.
struct Job {
    work: Work,
    reply: oneshot::Sender<Result<Reply, CmdError>>,
}

/// One connection's queue.
#[derive(Default)]
struct Lane {
    state: Mutex<LaneState>,
}

#[derive(Default)]
struct LaneState {
    /// Waiting commands, oldest first.
    pending: VecDeque<Job>,
    /// Whether a task is draining [`pending`](Self::pending) right now. Only the task that set
    /// it clears it, and only while holding this lock, so exactly one drains a lane at a time.
    draining: bool,
}

/// Drains `lane` in order until nothing is left. The reply is sent even when nobody is waiting
/// for it (a fire-and-forget caller drops its [`Pending`]): the command still applies.
fn drain(lane: &Lane) {
    loop {
        let job = {
            let mut state = lock(&lane.state);
            if let Some(job) = state.pending.pop_front() {
                job
            } else {
                state.draining = false;
                return;
            }
        };
        let outcome = (job.work)();
        drop(job.reply.send(outcome));
    }
}

/// The transport queues of every open connection.
pub(crate) struct TransportQueues {
    /// Where the draining tasks run. The blocking pool, not an async worker: a transport
    /// command may touch a cold decoder or an audio device.
    runtime: tokio::runtime::Handle,
    lanes: Mutex<HashMap<ConnId, Arc<Lane>>>,
}

impl TransportQueues {
    pub(crate) fn new(runtime: tokio::runtime::Handle) -> TransportQueues {
        TransportQueues {
            runtime,
            lanes: Mutex::new(HashMap::new()),
        }
    }

    /// Puts `work` at the end of `conn`'s queue and returns at once. Call it in the order the
    /// client sent the commands: that call order is the order they are applied in.
    pub(crate) fn submit(&self, conn: ConnId, work: Work) -> Pending {
        let lane = {
            let mut lanes = lock(&self.lanes);
            Arc::clone(lanes.entry(conn).or_default())
        };
        let (tx, rx) = oneshot::channel();
        let start = {
            let mut state = lock(&lane.state);
            state.pending.push_back(Job { work, reply: tx });
            let idle = !state.draining;
            state.draining = true;
            idle
        };
        if start {
            let lane = Arc::clone(&lane);
            self.runtime.spawn_blocking(move || drain(&lane));
        }
        Pending { reply: rx }
    }

    /// Forgets `conn`'s queue. A drain still under way holds the lane itself alive and runs the
    /// commands already queued to their end.
    pub(crate) fn closed(&self, conn: ConnId) {
        drop(lock(&self.lanes).remove(&conn));
    }

    /// How many connections have a queue (tests: that closing one forgets it).
    #[cfg(test)]
    pub(crate) fn lanes(&self) -> usize {
        lock(&self.lanes).len()
    }
}

/// A transport command on its way: it is already in the queue, in its place in the order, and
/// it will be applied whether or not anyone waits for this.
#[must_use = "the command is queued either way; drop this only if its reply is of no interest"]
pub struct Pending {
    reply: oneshot::Receiver<Result<Reply, CmdError>>,
}

/// The reply never came: the engine went down with the command still queued.
fn lost() -> CmdError {
    CmdError::internal("the transport command was dropped before it was applied")
}

impl Pending {
    /// Waits for the command to be applied (blocking: never call it on an async worker, use
    /// [`wait_async`](Self::wait_async) there).
    pub fn wait(self) -> Result<Reply, CmdError> {
        self.reply.blocking_recv().unwrap_or_else(|_| Err(lost()))
    }

    /// Waits for the command to be applied, from async code.
    pub async fn wait_async(self) -> Result<Reply, CmdError> {
        self.reply.await.unwrap_or_else(|_| Err(lost()))
    }
}

impl std::fmt::Debug for Pending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pending").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use cutweave_commands::Rev;

    use super::*;

    fn reply(n: u64) -> Reply {
        Reply {
            output: serde_json::json!({ "n": n }),
            rev: Rev(n),
            committed_rev: Rev(n),
            applied: None,
        }
    }

    /// Commands submitted one after the other are applied in that order, however slow the
    /// first one is: the second does not start until the first has finished.
    #[test]
    fn a_lane_applies_what_it_was_given_in_order() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let queues = TransportQueues::new(rt.handle().clone());
        let conn = ConnId::new(1);
        let order = Arc::new(Mutex::new(Vec::new()));
        let running = Arc::new(AtomicU64::new(0));
        let mut waiting = Vec::new();
        for n in 0..8u64 {
            let order = Arc::clone(&order);
            let running = Arc::clone(&running);
            waiting.push(queues.submit(
                conn,
                Box::new(move || {
                    // Nothing else may be in flight for this connection.
                    assert_eq!(running.fetch_add(1, Ordering::SeqCst), 0);
                    if n == 0 {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    lock(&order).push(n);
                    running.fetch_sub(1, Ordering::SeqCst);
                    Ok(reply(n))
                }),
            ));
        }
        for (n, pending) in waiting.into_iter().enumerate() {
            let out = pending.wait().unwrap();
            assert_eq!(out.output["n"], serde_json::json!(n as u64));
        }
        assert_eq!(*lock(&order), (0..8).collect::<Vec<u64>>());
    }

    /// Two connections are not ordered against each other: one held up inside its command does
    /// not stop the other from being served.
    #[test]
    fn two_lanes_do_not_wait_for_each_other() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let queues = TransportQueues::new(rt.handle().clone());
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let held = queues.submit(
            ConnId::new(1),
            Box::new(move || {
                release_rx.recv().unwrap();
                Ok(reply(1))
            }),
        );
        // The other connection is served while the first is still inside its command.
        let other = queues
            .submit(ConnId::new(2), Box::new(|| Ok(reply(2))))
            .wait()
            .unwrap();
        assert_eq!(other.output["n"], serde_json::json!(2));
        release_tx.send(()).unwrap();
        assert_eq!(held.wait().unwrap().output["n"], serde_json::json!(1));
    }

    /// A caller that does not wait still gets its command applied, and closing a connection
    /// forgets its queue.
    #[test]
    fn a_dropped_pending_still_applies_and_closing_forgets_the_lane() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let queues = TransportQueues::new(rt.handle().clone());
        let conn = ConnId::new(1);
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        drop(queues.submit(
            conn,
            Box::new(move || {
                done_tx.send(()).unwrap();
                Ok(reply(1))
            }),
        ));
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(queues.lanes(), 1);
        queues.closed(conn);
        assert_eq!(queues.lanes(), 0);
    }
}
