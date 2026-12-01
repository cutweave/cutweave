// SPDX-License-Identifier: GPL-3.0-or-later
// The edits of the audio controls (WP-2E.05): the fade handles and the volume line on the
// timeline and the faders of the mixer. Both are the same kind of thing, a value dragged under
// the pointer, so they share this.
//
// A drag is one gesture transaction (`GestureSession`, arch §5.2): each frame's newest position
// goes out as an absolute command (latest wins), release commits one undo step, Esc or a pointer
// lost rolls it back. A drag that ends where it began commits nothing: the transaction is
// cancelled, so a click on a handle or a fader leaves no entry in the history. A press that never
// moves does not even open one. A single change (a mute, a double-click reset, a point added) is
// one batch transaction, so its undo entry carries a name.
import type { RpcClient, RpcError, TxId } from "@cutweave/protocol";
import type { StoreApi } from "zustand/vanilla";
import { type EngineStoreState, engineStore } from "../engine/engineStore.ts";
import { i18n } from "../i18n/index.ts";
import { type ToastStore, toastStore } from "../state/toastStore.ts";
import { describeRefusal, type Translate, translator } from "./errors.ts";
import { type AudioMove, type FrameScheduler, GestureSession, toRpcError } from "./gesture.ts";

export interface AudioEditorDeps {
  readonly engine: StoreApi<EngineStoreState>;
  readonly toasts: StoreApi<ToastStore>;
  readonly t: Translate;
  readonly frames?: FrameScheduler;
}

/** One drag of a value: what it started from, where it is and the engine session behind it. */
export class ValueDrag<V> {
  readonly #editor: AudioEditor;
  readonly #label: string;
  readonly #subject: string;
  readonly #start: V;
  readonly #equal: (a: V, b: V) => boolean;
  #last: V;
  #session: GestureSession | null = null;

  constructor(
    editor: AudioEditor,
    options: { label: string; subject: string; start: V; equal?: (a: V, b: V) => boolean },
  ) {
    this.#editor = editor;
    this.#label = options.label;
    this.#subject = options.subject;
    this.#start = options.start;
    this.#last = options.start;
    this.#equal = options.equal ?? ((a, b) => a === b);
  }

  /** Whether the value is not where the drag began. */
  get changed(): boolean {
    return !this.#equal(this.#last, this.#start);
  }

  /** Whether a transaction is open (the value left its start at least once). */
  get open(): boolean {
    return this.#session !== null;
  }

  /** The value is now `value`; `move` is the command that puts the document there. */
  move(value: V, move: AudioMove): void {
    this.#last = value;
    if (this.#session === null) {
      // Not left home yet: a press that has not moved opens nothing.
      if (!this.changed) return;
      this.#session = this.#editor.open(this.#label, this.#subject);
      if (this.#session === null) return;
    }
    this.#session.update(move);
  }

  /**
   * Ends the drag: `commit` keeps it as one undo step unless it ended where it began; otherwise
   * it is rolled back. Resolves when the engine has answered.
   */
  end(commit: boolean): Promise<void> {
    const session = this.#session;
    this.#session = null;
    if (session === null) return Promise.resolve();
    return this.#editor.close(session, commit && this.changed, this.#subject);
  }
}

export class AudioEditor {
  readonly #deps: AudioEditorDeps;
  /** Engine work in order: the next edit starts after the previous one ended. */
  #queue: Promise<unknown> = Promise.resolve();

  constructor(deps: AudioEditorDeps) {
    this.#deps = deps;
  }

  /** Resolves when every edit started so far has finished (tests). */
  settled(): Promise<void> {
    return this.#queue.then(() => undefined);
  }

  #rpc(): RpcClient | null {
    const { rpc, blocked } = this.#deps.engine.getState();
    return blocked === null ? rpc : null;
  }

  #notify(subject: string, error: unknown): void {
    this.#deps.toasts.getState().push({
      tone: "danger",
      title: this.#deps.t("inspector.failed"),
      message: `${subject}: ${describeRefusal(toRpcError(error), this.#deps.t)}`,
    });
  }

  /** A drag of a value (see {@link ValueDrag}). */
  drag<V>(options: {
    label: string;
    subject: string;
    start: V;
    equal?: (a: V, b: V) => boolean;
  }): ValueDrag<V> {
    return new ValueDrag(this, options);
  }

  /** @internal Opens the gesture of a {@link ValueDrag}. */
  open(label: string, subject: string): GestureSession | null {
    const rpc = this.#rpc();
    if (rpc === null) return null;
    const after = this.#queue;
    const session = new GestureSession({
      rpc,
      label,
      after,
      ...(this.#deps.frames !== undefined && { frames: this.#deps.frames }),
      onAbort: (error: RpcError) => this.#notify(subject, error),
    });
    return session;
  }

  /** @internal Finishes the gesture of a {@link ValueDrag}. */
  close(session: GestureSession, commit: boolean, subject: string): Promise<void> {
    const done = session.finish(commit).then((outcome) => {
      if (outcome.kind === "refused") this.#notify(subject, outcome.error);
      else if (outcome.kind === "aborted" && !outcome.reported)
        this.#notify(subject, outcome.error);
    });
    this.#queue = done.catch(() => undefined);
    return done;
  }

  /**
   * A command that acts on engine state (`audio.normalize` measures the sound as a job), so it
   * cannot run inside a transaction: it makes its own undo step. Queued behind the changes
   * already sent, so the order they were made in is kept.
   */
  runCommand(subject: string, work: (rpc: RpcClient) => Promise<unknown>): Promise<void> {
    const run = async (): Promise<void> => {
      const rpc = this.#rpc();
      if (rpc === null) return;
      try {
        await work(rpc);
      } catch (error) {
        this.#notify(subject, error);
      }
    };
    const done = this.#queue.then(run, run);
    this.#queue = done;
    return done;
  }

  /** One change as one batch transaction, so its undo entry carries `label`. */
  run(
    label: string,
    subject: string,
    work: (rpc: RpcClient, tx: TxId) => Promise<unknown>,
  ): Promise<void> {
    const run = async (): Promise<void> => {
      const rpc = this.#rpc();
      if (rpc === null) return;
      let tx: TxId | null = null;
      try {
        const opened = await rpc.call("edit.begin_tx", { kind: "batch", label });
        tx = opened.tx;
        await work(rpc, tx);
        await rpc.call("edit.commit_tx", { tx });
      } catch (error) {
        if (tx !== null) await rpc.call("edit.cancel_tx", { tx }).catch(() => undefined);
        this.#notify(subject, error);
      }
    };
    const done = this.#queue.then(run, run);
    this.#queue = done;
    return done;
  }
}

let shared: AudioEditor | null = null;

/**
 * The editor's one `AudioEditor`. The mixer and the timeline's audio overlays both edit through
 * it, so their drags and changes reach the engine in the order they were made.
 */
export function audioEditor(): AudioEditor {
  shared ??= new AudioEditor({
    engine: engineStore,
    toasts: toastStore,
    t: (key, vars) => translator(i18n.t.bind(i18n))(key, vars),
  });
  return shared;
}
