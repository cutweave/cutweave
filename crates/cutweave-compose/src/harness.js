// SPDX-License-Identifier: GPL-3.0-or-later
//
// The host harness of the composition runtime (WP-3B.03). The Rust host evaluates it in every
// runtime after `@cutweave/compose` and before any composition code, calls `harden` once, then
// drives the composition through `load`, `props` and `frame`. Compositions cannot import it (the
// transpiler allows only `@cutweave/compose`, its jsx-runtime and their own files).

import * as compose from "@cutweave/compose";
import { describe, renderFrame } from "@cutweave/compose/host";

// Intrinsics the harness needs, taken before `harden` locks the realm.
const g = globalThis;
const FunctionPrototype = Object.getPrototypeOf(() => {});
const { defineProperty, freeze, getOwnPropertyDescriptor, getPrototypeOf, isFrozen } = Object;
const { ownKeys } = Reflect;
const stringify = JSON.stringify;
const parse = JSON.parse;
const SetCtor = Set;

/** The code of an error a sandbox global throws (docs: cutweave_compose::sandbox). */
const SANDBOX = "CW0310";
/** The code of the error for a `render` that returns a promise. */
const ASYNC = "CW0305";

function coded(error, code) {
  defineProperty(error, "cwCode", { value: code, enumerable: false });
  return error;
}

/** A getter that throws the documented error for `name`. */
function unavailable(name, why, Kind) {
  return function unavailableInCompositions() {
    throw coded(new Kind(`${name} is not available in compositions: ${why}`), SANDBOX);
  };
}

function lock(object, name, get) {
  defineProperty(object, name, { get, set: undefined, enumerable: false, configurable: false });
}

/** Freezes every object reachable from `roots` through properties and prototypes. */
function lockdown(roots) {
  const seen = new SetCtor();
  const stack = [...roots];
  while (stack.length > 0) {
    const o = stack.pop();
    if ((typeof o !== "object" && typeof o !== "function") || o === null || seen.has(o)) continue;
    seen.add(o);
    freeze(o);
    stack.push(getPrototypeOf(o));
    for (const key of ownKeys(o)) {
      const d = getOwnPropertyDescriptor(o, key);
      if (d === undefined) continue;
      if ("value" in d) stack.push(d.value);
      else stack.push(d.get, d.set);
    }
  }
  return seen.size;
}

// ----- console: kept per frame, capped -------------------------------------------------------------

const MAX_LOGS = 50;
const MAX_LOG_LENGTH = 1000;
let logs = [];
let droppedLogs = 0;

function text(v) {
  if (typeof v === "string") return v;
  try {
    const s = stringify(v);
    return s === undefined ? String(v) : s;
  } catch {
    return String(v);
  }
}

function logger(level) {
  return (...args) => {
    if (logs.length >= MAX_LOGS) {
      droppedLogs++;
      return;
    }
    let message = args.map(text).join(" ");
    if (message.length > MAX_LOG_LENGTH) message = `${message.slice(0, MAX_LOG_LENGTH)}...`;
    logs.push({ level, message });
  };
}

/**
 * Locks the realm: every name in `globalsJson` (`[[name, reason], ...]`), `eval`, `Function`,
 * `require` and `Math.random` throw a documented error when reached; `console` keeps lines per
 * frame; then every intrinsic and the `@cutweave/compose` exports are frozen, so no frame can
 * leave state in a prototype or a global for the next. Returns how many objects were frozen.
 */
export function harden(globalsJson) {
  for (const [name, why] of parse(globalsJson)) lock(g, name, unavailable(name, why, ReferenceError));
  lock(g, "eval", unavailable("eval", "code generation from strings is disabled", ReferenceError));
  lock(g, "require", unavailable("require", 'import from "@cutweave/compose" instead', ReferenceError));
  const ctor = unavailable("Function", "code generation from strings is disabled", ReferenceError);
  const prototypes = [
    FunctionPrototype,
    getPrototypeOf(function* () {}),
    getPrototypeOf(async () => {}),
    getPrototypeOf(async function* () {}),
  ];
  lock(g, "Function", ctor);
  for (const p of prototypes) lock(p, "constructor", ctor);
  lock(Math, "random", unavailable("Math.random", "use ctx.random(seed)", TypeError));
  defineProperty(g, "console", {
    value: freeze({
      log: logger("log"),
      info: logger("info"),
      warn: logger("warn"),
      error: logger("error"),
      debug: logger("debug"),
    }),
    writable: false,
    enumerable: false,
    configurable: false,
  });
  // Intrinsics no global property leads to: iterators, generators, async functions, typed arrays.
  const samples = [
    [][Symbol.iterator](),
    new Map().entries(),
    new Set().values(),
    ""[Symbol.iterator](),
    /x/g[Symbol.matchAll](""),
    function* () {}(),
    (async function* () {})(),
    new Uint8Array(0),
    Promise.resolve(),
    ...prototypes,
  ];
  const exports = [];
  for (const key of ownKeys(compose)) exports.push(compose[key]);
  return lockdown([g, ...samples, ...exports]);
}

/** A definition whose `render` refuses to return a promise; same id, props and duration. */
function guarded(def) {
  const render = def.render;
  return freeze({
    id: def.id,
    props: def.props,
    duration: def.duration,
    render(ctx) {
      const out = render.call(def, ctx);
      if (out !== null && typeof out === "object" && typeof out.then === "function") {
        throw coded(
          new TypeError("render() returned a promise: frames are synchronous, return the nodes"),
          ASYNC,
        );
      }
      return out;
    },
  });
}

/** `[description as JSON, definition to render]` for a module's default export. */
export function load(def) {
  const description = stringify(describe(def));
  return [description, guarded(def)];
}

/** Freezes `value` and every object in it (JSON data: no prototypes to follow). */
function deepFreeze(value) {
  if (typeof value === "object" && value !== null && !isFrozen(value)) {
    for (const key of ownKeys(value)) deepFreeze(value[key]);
    freeze(value);
  }
  return value;
}

/** Props for `frame`, from JSON, frozen so no frame can change them for the next. */
export function props(json) {
  return deepFreeze(parse(json));
}

/**
 * One frame's scene graph (`{ version, nodes }`), read by the host straight from the heap.
 * `size` is a fresh `{ w, h }` per frame.
 */
export function frame(def, frameProps, frameNumber, fps, frames, size, seed) {
  logs = [];
  droppedLogs = 0;
  return renderFrame(def, { frame: frameNumber, fps, frames, size, props: frameProps, seed });
}

/** The console lines of the last frame, as JSON, or null when there were none. */
export function takeLogs() {
  if (logs.length === 0 && droppedLogs === 0) return null;
  return stringify({ logs, dropped: droppedLogs });
}

/** Whether `value` is frozen (for the host's tests of `harden`). */
export function frozen(value) {
  return isFrozen(value);
}
