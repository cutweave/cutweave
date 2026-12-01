// SPDX-License-Identifier: GPL-3.0-or-later
//! The in-process dispatch API (WP-1I.04): what the JSON-RPC layer (WP-1I.02), MCP (WP-1J.01),
//! the CLI (WP-1K.01) and tests call. One [`Connection`] per client connection
//! ([`EngineHandle::connect`](crate::EngineHandle::connect)); [`Connection::call`] runs any
//! registered command, query or engine command by name.
//!
//! # Routing
//!
//! - Queries (outside a transaction) run on the calling thread against the live snapshot,
//!   without touching the doc actor.
//! - Document commands, queries inside a transaction and the doc actor's engine commands
//!   (`edit.*`) are submitted to the doc actor with the envelope (`request_id` dedup,
//!   `expected_rev`, `tx`).
//! - `job.*` run against the job manager (`job.wait` blocks up to 60 s: async callers use
//!   [`Connection::call_async`], which runs the call on the blocking pool).
//! - `media.import` gets a per-call import context (the caller's path policy, a batch
//!   transaction on a connection of its own, analysis jobs).
//! - `view.*` run against the session's view state (`view.changed` to the other clients).
//! - the transport commands (the `view.*` family the playback subsystem registers) take their
//!   turn in the connection's transport queue first: the engine applies one client's transport
//!   commands in the order that client sent them ([`Connection::send_transport`], ADR-0049).
//! - `project.*` session commands swap or save the session.
//! - Anything else is offered to the [`Subsystems`](crate::Subsystems).
//!
//! The actor is always the connection's, derived from the credential (ADR-0016): nothing in a
//! [`Call`] can name another one. Engine commands outside the doc actor are not deduplicated
//! by `request_id`. `expected_rev` is checked for every call that is not read-only
//! (WP-2I.04): by the doc actor, atomically with the change, for what runs there; for an engine
//! command outside it, against the live revision right before the command runs (the document
//! may still change while such a command works). Reads outside a transaction ignore it.

use std::any::TypeId;
use std::sync::Arc;

use cutweave_commands::{
    ActorCtx, Applied, CmdError, ConnId, DocState, EntryKind, QueryCtx, RequestId, ResourceKind,
    Rev, Submit, TxId,
};
use serde_json::{Map, Value};

use crate::engine::Core;
use crate::transport_order::Pending;

/// One request: a registered name, its params and the envelope (`_meta` on the wire).
#[derive(Clone, Debug, PartialEq)]
pub struct Call {
    /// The command, query or engine command (`clip.split`, `timeline.get`, `job.wait`).
    pub name: String,
    /// Its params (a JSON object; `null` means `{}`).
    pub params: Value,
    /// Idempotency key: a repeat within 10 minutes returns the first result.
    pub request_id: Option<RequestId>,
    /// Fail with `Conflict` unless the document is at this revision.
    pub expected_rev: Option<Rev>,
    /// Run inside this open transaction of the connection.
    pub tx: Option<TxId>,
    /// A gesture update that replaces the earlier ones (`_meta.replace`, WP-2A.12).
    pub replace: bool,
}

impl Call {
    /// `name` with `params` and no envelope.
    #[must_use]
    pub fn new(name: impl Into<String>, params: Value) -> Call {
        Call {
            name: name.into(),
            params,
            request_id: None,
            expected_rev: None,
            tx: None,
            replace: false,
        }
    }

    /// With an idempotency key.
    #[must_use]
    pub fn with_request_id(mut self, id: RequestId) -> Call {
        self.request_id = Some(id);
        self
    }

    /// With an expected revision.
    #[must_use]
    pub fn with_expected_rev(mut self, rev: Rev) -> Call {
        self.expected_rev = Some(rev);
        self
    }

    /// Inside an open transaction.
    #[must_use]
    pub fn in_tx(mut self, tx: TxId) -> Call {
        self.tx = Some(tx);
        self
    }

    /// As a gesture update that replaces the earlier ones (`_meta.replace`).
    #[must_use]
    pub fn replacing(mut self) -> Call {
        self.replace = true;
        self
    }
}

/// The result of a [`Call`].
#[derive(Clone, Debug)]
pub struct Reply {
    /// The output (a JSON object).
    pub output: Value,
    /// The live document revision after the call (for queries: of the snapshot read).
    pub rev: Rev,
    /// The committed revision after the call.
    pub committed_rev: Rev,
    /// The doc actor's result (request id, transaction, patch, `replayed`), when the call ran
    /// there.
    pub applied: Option<Applied>,
}

struct Inner {
    core: Arc<Core>,
    ctx: ActorCtx,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // Rolls back the connection's open transaction and releases its soft locks; the id is
        // retired for good. The internal connection is shared and never closed.
        if self.ctx.conn() == ConnId::INTERNAL {
            return;
        }
        self.core.transport.closed(self.ctx.conn());
        if let Ok(doc) = self.core.doc() {
            drop(doc.close_connection(self.ctx.conn()));
        }
        self.core
            .connections
            .closed(&self.ctx, &self.core.deps.events);
    }
}

/// `project.info`, whose `allowed_roots` the engine fills in: the document does not know them.
const PROJECT_INFO: &str = "project.info";

/// Puts the folders agents may use right now into a `project.info` reply (WP-1J.05).
fn fill_allowed_roots(core: &Core, reply: &mut Reply) -> Result<(), CmdError> {
    let roots = core.allowed_roots_now()?;
    if let Value::Object(map) = &mut reply.output {
        map.insert("allowed_roots".into(), Value::from(roots));
    }
    Ok(())
}

/// `edit.set_history_limit` (WP-2A.13): it runs on the document actor, and the engine keeps
/// the limit for the documents it opens later and for `project.info`.
const SET_HISTORY_LIMIT: &str = "edit.set_history_limit";

/// Puts the undo steps kept per actor into a `project.info` reply.
fn fill_history_limit(core: &Core, reply: &mut Reply) {
    if let (Some(limit), Value::Object(map)) = (core.history_limit(), &mut reply.output) {
        map.insert("history_limit".into(), Value::from(limit));
    }
}

/// A client connection: the credential-derived caller ([`ActorCtx`]) on a connection id of
/// its own. Cheap to clone (requests may run concurrently); closed when the last clone drops.
#[derive(Clone)]
pub struct Connection {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("ctx", &self.inner.ctx)
            .finish_non_exhaustive()
    }
}

impl Connection {
    /// A new connection of `ctx`. An agent's is listed in `project.connections` (and announced
    /// with `project.connection_opened`) until its last clone drops (WP-1J.05).
    pub(crate) fn new(core: Arc<Core>, ctx: ActorCtx) -> Connection {
        core.connections
            .opened(&ctx, core.deps.clock.now(), &core.deps.events);
        Connection {
            inner: Arc::new(Inner { core, ctx }),
        }
    }

    /// The caller: connection id, actor and access.
    #[must_use]
    pub fn ctx(&self) -> &ActorCtx {
        &self.inner.ctx
    }

    /// Whether `name` is a transport command: one of the family the engine applies in the
    /// order this connection sent them ([`send_transport`](Self::send_transport), ADR-0049).
    #[must_use]
    pub fn is_transport(&self, name: &str) -> bool {
        self.inner.core.is_transport(name)
    }

    /// Hands a transport command to this connection's transport queue and returns at once,
    /// without applying it (ADR-0049). The command's place in the order is taken here, by this
    /// call returning, so a client that sends a seek and then a play without awaiting either
    /// gets them applied in that order: call this in the order the client sent them.
    ///
    /// The ordering is confined to that family, so anything else is refused here and goes
    /// through [`call`](Self::call) as before; ask [`is_transport`](Self::is_transport) first.
    pub fn send_transport(&self, call: Call) -> Result<Pending, CmdError> {
        if !self.is_transport(&call.name) {
            // error-text: allow a registry command name
            return Err(CmdError::unsupported(format!(
                "`{}` is not a transport command: it is not ordered per client",
                call.name
            )));
        }
        let conn = self.clone();
        let id = self.inner.ctx.conn();
        Ok(self
            .inner
            .core
            .transport
            .submit(id, Box::new(move || conn.call_now(call))))
    }

    /// Runs `call` and waits for the result (blocking: never call it on an async worker; use
    /// [`call_async`](Self::call_async) there). A transport command takes its turn in this
    /// connection's transport queue first (ADR-0049).
    pub fn call(&self, call: Call) -> Result<Reply, CmdError> {
        if self.is_transport(&call.name) {
            return self.send_transport(call)?.wait();
        }
        self.call_now(call)
    }

    /// [`call`](Self::call) without the transport queue: what the queue itself runs, and the
    /// path of every call that is not a transport command.
    fn call_now(&self, call: Call) -> Result<Reply, CmdError> {
        let project_info = call.name == PROJECT_INFO;
        let history_limit = call.name == SET_HISTORY_LIMIT;
        let mut reply = self.dispatch(call)?;
        if project_info {
            fill_allowed_roots(&self.inner.core, &mut reply)?;
            fill_history_limit(&self.inner.core, &mut reply);
        }
        if history_limit && let Some(steps) = reply.output.get("steps").and_then(Value::as_u64) {
            self.inner
                .core
                .remember_history_limit(u32::try_from(steps).unwrap_or(u32::MAX));
        }
        Ok(reply)
    }

    fn dispatch(&self, call: Call) -> Result<Reply, CmdError> {
        let core = &self.inner.core;
        let ctx = &self.inner.ctx;
        let Call {
            name,
            params,
            request_id,
            expected_rev,
            tx,
            replace,
        } = call;
        if replace && tx.is_none() {
            // Also for queries that never reach the doc actor (which checks it too).
            return Err(CmdError::invalid(
                "/_meta/replace",
                "needs `_meta.tx`: only an update inside an open gesture replaces the earlier ones",
            ));
        }
        let registry = Arc::clone(&core.deps.registry);
        let entry = registry
            .get(&name)
            .ok_or_else(|| CmdError::not_found(ResourceKind::Command, &name))?;
        // What the person sees under Connected agents (WP-1J.05): the last thing each agent
        // asked for, also when it is refused.
        core.connections
            .called(ctx, entry.meta.name, core.deps.clock.now());
        ctx.access().check(&entry.meta)?;
        let params = if params.is_null() {
            Value::Object(Map::new())
        } else {
            params
        };
        let context = entry.engine_context();
        let on_actor = match entry.kind() {
            EntryKind::Query => tx.is_some(),
            EntryKind::Command => true,
            EntryKind::Engine => context == Some(TypeId::of::<DocState>()),
        };
        if entry.kind() == EntryKind::Query && !on_actor {
            return query(core, ctx, &name, params);
        }
        if on_actor {
            let guard = core.session()?;
            let Some(session) = guard.as_ref() else {
                return Err(CmdError::unsupported("the engine is shutting down"));
            };
            let mut submit = Submit::new(ctx.clone(), name, params);
            if let Some(id) = request_id {
                submit = submit.with_request_id(id);
            }
            if let Some(rev) = expected_rev {
                submit = submit.with_expected_rev(rev);
            }
            if let Some(tx) = tx {
                submit = submit.in_tx(tx);
            }
            if replace {
                submit = submit.replacing();
            }
            // The session stays read-locked until the reply: a document swap waits for
            // requests already submitted.
            let applied = session.handle().submit(submit).wait()?;
            drop(guard);
            #[cfg(debug_assertions)]
            if entry.kind() == EntryKind::Command && !applied.replayed {
                test_crash_hook::committed();
            }
            return Ok(Reply {
                output: applied.output.clone(),
                rev: applied.rev,
                committed_rev: applied.committed_rev,
                applied: Some(applied),
            });
        }
        if tx.is_some() {
            // error-text: allow a registry command name
            return Err(CmdError::unsupported(format!(
                "`{name}` acts on engine state and cannot run inside a transaction"
            )));
        }
        let Some(context) = context else {
            // error-text: allow a registry command name
            return Err(CmdError::internal(format!(
                "`{name}` is an engine command without a context"
            )));
        };
        if let Some(expected) = expected_rev
            && !entry.meta.annotations.read_only
        {
            // On the actor thread, so the conflict names what changed since, like the actor's own.
            core.doc()?
                .run(move |state| state.check_expected_rev(expected))
                .wait()??;
        }
        core.run_engine(ctx, &name, params, context)
    }

    /// [`call`](Self::call) from async code: runs on the engine runtime's blocking pool, so
    /// waits (the doc actor's reply, `job.wait`, probing) never stall an async worker.
    pub async fn call_async(&self, call: Call) -> Result<Reply, CmdError> {
        // A transport command is queued here and awaited, rather than run on a blocking thread
        // that would only sit waiting for the queue's own (ADR-0049).
        if self.is_transport(&call.name) {
            return self.send_transport(call)?.wait_async().await;
        }
        let conn = self.clone();
        self.inner
            .core
            .runtime
            .spawn_blocking(move || conn.call_now(call))
            .await
            .map_err(|e| CmdError::internal(format!("the request task failed: {e}")))?
    }
}

/// Test hook (WP-1L.03), debug builds only: with `CUTWEAVE_TEST_CRASH_AFTER=N` the engine
/// aborts right after its Nth committed document command, before that command's reply leaves
/// (its journal record is already written), so supervisor and reconnect tests can crash the
/// engine at a known point. Release builds do not read the variable.
#[cfg(debug_assertions)]
mod test_crash_hook {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering};

    static LIMIT: OnceLock<Option<u64>> = OnceLock::new();
    static COMMITTED: AtomicU64 = AtomicU64::new(0);

    pub(super) fn committed() {
        let limit = *LIMIT.get_or_init(|| {
            std::env::var("CUTWEAVE_TEST_CRASH_AFTER")
                .ok()
                .and_then(|v| v.trim().parse().ok())
        });
        let Some(limit) = limit else { return };
        if COMMITTED.fetch_add(1, Ordering::SeqCst) + 1 >= limit {
            eprintln!("cutweave engine: CUTWEAVE_TEST_CRASH_AFTER={limit} reached; aborting");
            std::process::abort();
        }
    }
}

/// A query on the calling thread against the live snapshot, with the subsystems' renderer
/// current for the `render.*` queries (`cutweave_render::query`).
fn query(core: &Core, ctx: &ActorCtx, name: &str, params: Value) -> Result<Reply, CmdError> {
    let snap = core.doc()?.snapshot();
    let qctx = QueryCtx::new(&snap.doc, ctx.access()).with_rev(snap.rev);
    let _renderer = name
        .starts_with("render.")
        .then(|| core.deps.subsystems.frame_backend())
        .flatten()
        .map(cutweave_render::query::enter);
    let output = core.deps.registry.query_json(name, params, &qctx)?;
    Ok(Reply {
        output,
        rev: snap.rev,
        committed_rev: snap.committed_rev,
        applied: None,
    })
}
