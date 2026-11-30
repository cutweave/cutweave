// SPDX-License-Identifier: GPL-3.0-or-later
// WP-2E.05: a drag of an audio control is one gesture transaction and one undo step, latest wins,
// and one that ends where it began (or never moved) leaves nothing behind.
import { MockTransport, RpcClient, RpcError } from "@cutweave/protocol";
import { describe, expect, it, vi } from "vitest";
import { createStore } from "zustand/vanilla";
import type { EngineStoreState } from "../engine/engineStore.ts";
import { createToastStore } from "../state/toastStore.ts";
import { AudioEditor } from "./audioEdits.ts";
import type { AudioMove } from "./gesture.ts";

const fade = (flicks: number): AudioMove => ({
  name: "audio.set_fade",
  input: { item: "itm_a" as never, in: flicks },
});

function setup(refuse = false) {
  const transport = new MockTransport()
    .handle("edit.begin_tx", () => ({ tx: "tx_1", kind: "gesture", label: "Fade in", rev: 1 }))
    .handle("edit.commit_tx", () => ({ tx: "tx_1", kind: "gesture", changed: true, rev: 3 }))
    .handle("edit.cancel_tx", () => ({ tx: "tx_1", kind: "gesture", rev: 4 }))
    .handle("audio.set_fade", () => {
      if (refuse) throw new RpcError("invalid", "no room");
      return { item: "itm_a", changed: [], clamped: false, keyed: [] };
    });
  const rpc = new RpcClient(transport);
  const engine = createStore<Pick<EngineStoreState, "rpc" | "blocked">>(() => ({
    rpc,
    blocked: null,
  })) as unknown as ConstructorParameters<typeof AudioEditor>[0]["engine"];
  const toasts = createToastStore();
  // Frames run at once: every move may send.
  const frames = {
    request: (cb: () => void) => {
      cb();
      return cb;
    },
    cancel: () => undefined,
  };
  const editor = new AudioEditor({ engine, toasts, t: (key) => key, frames });
  const sent = (method: string) => transport.requests.filter((r) => r.method === method);
  return { editor, sent, toasts };
}

describe("a drag of an audio value", () => {
  it("opens nothing for a press that never moved", async () => {
    const { editor, sent } = setup();
    const drag = editor.drag({ label: "Fade in", subject: "fade", start: 0 });
    drag.move(0, fade(0));
    await drag.end(true);
    expect(sent("edit.begin_tx")).toHaveLength(0);
  });

  it("is one transaction of absolute updates, committed once", async () => {
    const { editor, sent } = setup();
    const drag = editor.drag({ label: "Fade in", subject: "fade", start: 0 });
    drag.move(100, fade(100));
    drag.move(250, fade(250));
    await drag.end(true);
    expect(sent("edit.begin_tx")).toHaveLength(1);
    expect(sent("edit.begin_tx")[0]?.params).toMatchObject({ kind: "gesture", label: "Fade in" });
    expect(sent("audio.set_fade").at(-1)?.params).toMatchObject({ in: 250 });
    expect(sent("edit.commit_tx")).toHaveLength(1);
    expect(sent("edit.cancel_tx")).toHaveLength(0);
  });

  it("commits nothing when it ends where it began", async () => {
    const { editor, sent } = setup();
    const drag = editor.drag({ label: "Fade in", subject: "fade", start: 40 });
    drag.move(300, fade(300));
    drag.move(40, fade(40));
    expect(drag.changed).toBe(false);
    await drag.end(true);
    expect(sent("edit.commit_tx")).toHaveLength(0);
    expect(sent("edit.cancel_tx")).toHaveLength(1);
  });

  it("rolls back on Esc", async () => {
    const { editor, sent } = setup();
    const drag = editor.drag({ label: "Fade in", subject: "fade", start: 0 });
    drag.move(300, fade(300));
    await drag.end(false);
    expect(sent("edit.commit_tx")).toHaveLength(0);
    expect(sent("edit.cancel_tx")).toHaveLength(1);
  });

  it("tells the person when the engine refuses the final position", async () => {
    const { editor, sent, toasts } = setup(true);
    const drag = editor.drag({ label: "Fade in", subject: "fade", start: 0 });
    drag.move(300, fade(300));
    await drag.end(true);
    await editor.settled();
    expect(sent("edit.commit_tx")).toHaveLength(0);
    expect(toasts.getState().notices).toHaveLength(1);
  });
});

describe("a single change", () => {
  it("is one batch transaction with a name", async () => {
    const { editor, sent } = setup();
    const work = vi.fn(async () => undefined);
    await editor.run("Mute track", "A1", work);
    expect(sent("edit.begin_tx")[0]?.params).toMatchObject({ kind: "batch", label: "Mute track" });
    expect(work).toHaveBeenCalledOnce();
    expect(sent("edit.commit_tx")).toHaveLength(1);
  });

  it("is rolled back and reported when it fails", async () => {
    const { editor, sent, toasts } = setup();
    await editor.run("Mute track", "A1", async () => {
      throw new RpcError("locked", "the track is locked");
    });
    expect(sent("edit.cancel_tx")).toHaveLength(1);
    expect(sent("edit.commit_tx")).toHaveLength(0);
    expect(toasts.getState().notices).toHaveLength(1);
  });
});
