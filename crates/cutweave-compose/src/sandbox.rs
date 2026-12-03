// SPDX-License-Identifier: GPL-3.0-or-later
//! The composition sandbox: what a composition can and cannot reach, and the errors it gets.
//!
//! A composition is a pure function from a frame (`ctx`) to a scene graph. It runs in QuickJS-ng
//! with no I/O, no clock, no unseeded random numbers and no code generation, under memory, stack
//! and time limits ([`Limits`](crate::Limits)). The sandbox is built mostly from absence and
//! then checked twice: the transpiler rejects the forbidden names where it can see them, and the
//! runtime throws a documented error where it cannot (`globalThis["fe" + "tch"]`).
//!
//! # What is absent
//!
//! * **I/O.** QuickJS's core has no `fetch`, files, `process` or timers (those live in
//!   quickjs-libc, which is not linked). No module loader is installed: only the modules the
//!   host declares exist (`@cutweave/compose`, its jsx-runtime and the composition's own files).
//! * **Intrinsics.** The context has no `Date`, `Performance`, `WeakRef`, `FinalizationRegistry`,
//!   `Proxy` or `DOMException`.
//!
//! # The documented errors
//!
//! At compile time ([`compile`](crate::compile)), a reference to one of these names (as a global,
//! not a local binding of the same name, and not in a type) is an error with a position:
//!
//! | Name | Code |
//! |---|---|
//! | `import ... from "x"` for any other module, `require`, `import x = require()` | `CW0101` |
//! | `import()` | `CW0102` |
//! | `eval`, `Function` | `CW0103` |
//! | `fetch`, `XMLHttpRequest`, `WebSocket`, `EventSource`, `process`, `Deno`, `Bun`, `window`, `document`, `navigator`, `localStorage`, `sessionStorage`, `indexedDB`, `caches`, `setTimeout`, `setInterval`, `setImmediate`, `clearTimeout`, `clearInterval`, `clearImmediate`, `queueMicrotask`, `requestAnimationFrame`, `cancelAnimationFrame`, `importScripts`, `Worker`, `SharedArrayBuffer`, `Atomics`, `WeakRef`, `FinalizationRegistry`, `Proxy`, `Date`, `performance`, `Math.random` | `CW0104` |
//!
//! At run time, reaching any of them by another route throws, and the frame fails with
//! `CW0310` and the message below (the reason after the colon varies by name):
//!
//! | Reached | Throws |
//! |---|---|
//! | `fetch` (any name in the `CW0104` row) | `ReferenceError: fetch is not available in compositions: compositions have no network` |
//! | `require` | `ReferenceError: require is not available in compositions: import from "@cutweave/compose" instead` |
//! | `process` | `ReferenceError: process is not available in compositions: compositions have no process, files or environment` |
//! | `Date`, so `Date.now()` and `new Date()` | `ReferenceError: Date is not available in compositions: compositions have no clock: use ctx.time or ctx.frame` |
//! | `eval` | `ReferenceError: eval is not available in compositions: code generation from strings is disabled` |
//! | `Function`, and `.constructor` of any function, generator or async function | `ReferenceError: Function is not available in compositions: code generation from strings is disabled` |
//! | `Math.random` | `TypeError: Math.random is not available in compositions: use ctx.random(seed)` |
//!
//! The error is thrown on any read of the name, `typeof` included: a composition cannot test
//! for these and branch, because no composition may depend on them.
//!
//! # What is locked
//!
//! After `@cutweave/compose` loads and before any composition code runs, the harness freezes
//! every intrinsic (`Object.prototype`, `Array.prototype`, `Math`, ...), `globalThis` and the
//! `@cutweave/compose` exports. A frame therefore cannot leave state in a prototype or a global
//! for the next frame, nor plant a getter on `Object.prototype` that the host would run while it
//! reads the scene. Props are frozen too. State in a module variable is still possible; frames
//! are pure by contract, and [`QuickJsRuntime::check_pure`](crate::QuickJsRuntime::check_pure)
//! catches the violation.
//!
//! # Limits
//!
//! | Limit | Default | When hit |
//! |---|---|---|
//! | Heap | 64 MiB | `CW0303`; the runtime collects garbage and keeps working |
//! | JS stack | 512 KiB | `CW0304` |
//! | Frame time | 10 ms soft, 50 ms hard | over 10 ms: `CW0308` warning; at 50 ms the frame is interrupted, `CW0302` (the interrupt cannot be caught) |
//! | CPU fuel | 1,000 interrupt polls (about 10 million calls and loop iterations) | `CW0302`, on every machine alike |
//! | Load time | 500 ms (10 times the fuel) | `CW0302` while loading |
//! | Nodes | 5,000 per frame, nested at most 64 deep | `CW0402`, `CW0403` |
//!
//! A failed frame never takes the host down: [`SceneRuntime::eval`](crate::SceneRuntime::eval)
//! returns a placeholder scene with an error overlay, and the runtime renders the next frame.
//! The wall clock only decides whether a frame is cut off, never what a frame contains; the fuel
//! budget is the deterministic limit.

#[cfg(test)]
mod tests {
    use crate::transpile::SANDBOX_GLOBALS;

    #[test]
    fn every_sandbox_global_is_documented() {
        let doc = include_str!("sandbox.rs");
        for (name, _) in SANDBOX_GLOBALS {
            assert!(
                doc.contains(&format!("`{name}`")),
                "{name} is not documented"
            );
        }
    }
}
