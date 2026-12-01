// SPDX-License-Identifier: GPL-3.0-or-later
// Minimal Chrome DevTools Protocol client over --remote-debugging-pipe (fd 3 in, fd 4 out,
// NUL-delimited JSON). No TCP port is opened, so nothing else on the machine can attach.
import { EventEmitter } from "node:events";

export class Cdp extends EventEmitter {
  constructor(writable, readable) {
    super();
    this.w = writable;
    this.nextId = 1;
    this.pending = new Map();
    this.buf = [];
    this.closed = false;
    readable.on("data", (chunk) => this.#onData(chunk));
    readable.on("close", () => this.#onClose());
    readable.on("error", () => this.#onClose());
    writable.on("error", () => this.#onClose());
  }

  #onClose() {
    if (this.closed) return;
    this.closed = true;
    for (const { reject } of this.pending.values()) reject(new Error("CDP pipe closed"));
    this.pending.clear();
    this.emit("close");
  }

  #onData(chunk) {
    let start = 0;
    for (;;) {
      const end = chunk.indexOf(0, start);
      if (end === -1) {
        this.buf.push(chunk.subarray(start));
        return;
      }
      this.buf.push(chunk.subarray(start, end));
      const msg = JSON.parse(Buffer.concat(this.buf).toString("utf8"));
      this.buf = [];
      start = end + 1;
      if (msg.id !== undefined) {
        const p = this.pending.get(msg.id);
        if (!p) continue;
        this.pending.delete(msg.id);
        if (msg.error) p.reject(Object.assign(new Error(`${p.method}: ${msg.error.message}`), { cdp: msg.error }));
        else p.resolve(msg.result);
      } else {
        this.emit("event", msg);
        this.emit(msg.method, msg.params, msg.sessionId);
      }
    }
  }

  send(method, params = {}, sessionId = undefined) {
    if (this.closed) return Promise.reject(new Error("CDP pipe closed"));
    const id = this.nextId++;
    const msg = { id, method, params };
    if (sessionId) msg.sessionId = sessionId;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject, method });
      this.w.write(`${JSON.stringify(msg)}\0`);
    });
  }

  session(sessionId) {
    return {
      send: (m, p) => this.send(m, p, sessionId),
      on: (m, f) => this.on(m, (params, sid) => sid === sessionId && f(params)),
      id: sessionId,
    };
  }
}

/** Rejects after ms with a tagged error; the timer never keeps the process alive. */
export function withTimeout(promise, ms, what) {
  let t;
  const timeout = new Promise((_, reject) => {
    t = setTimeout(() => reject(Object.assign(new Error(`timeout: ${what} after ${ms} ms`), { timeout: true })), ms);
    t.unref?.();
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(t));
}
