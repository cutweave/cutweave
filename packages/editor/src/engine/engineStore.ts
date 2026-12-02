// SPDX-License-Identifier: GPL-3.0-or-later
import type { ConnectionState, RpcClient } from "@cutweave/protocol";
import { useStore } from "zustand";
import { createStore } from "zustand/vanilla";

/** Journal recovery the supervisor ran after restarting the engine (desktop `EngineRecovery`). */
export interface EngineRecoveryView {
  readonly project: string;
  readonly applied: number;
  /** Replay stopped at a record it could not read or apply, losing it and everything after. */
  readonly records_lost: boolean;
  /**
   * Restored transactions that left the project breaking a model invariant (ADR-0057): nothing
   * was lost, but the project is worth looking over. Absent from an engine built before the
   * field existed. Main's status carries it as is, so `runtime.ts` passes it through untouched.
   */
  readonly invalid?: number;
}

/**
 * What the supervisor (Electron main, WP-1L.03) reports about the engine process: the slice of
 * the desktop `EngineStatus` the editor reads. `generation` grows with every engine launch.
 */
export interface SupervisorStatus {
  readonly state: string;
  readonly port?: number;
  readonly generation?: number;
  readonly message?: string;
  readonly recovery?: EngineRecoveryView;
  readonly lastError?: { readonly code: string; readonly message: string };
  /**
   * Subsystems of the running engine working in a reduced way (ADR-0051): a GPU that could not
   * be opened above all, since the engine now serves without waiting for the device instead of
   * failing to start. The engine is ready; this is a warning, not a block.
   */
  readonly degraded?: readonly { readonly subsystem: string; readonly reason: string }[];
}

/** Why editing is off: the engine is gone for good, or it speaks another schema. */
export type EngineBlock =
  | { readonly kind: "engine-failed"; readonly message: string | null }
  | { readonly kind: "schema-mismatch"; readonly engineVersion: string };

/** "Engine restarted — recovered", shown for a moment after the editor is back in sync. */
export interface EngineNotice {
  /** Grows with every notice, so the same text can be shown twice. */
  readonly id: number;
  /** What main restored from the journal; `null` when no project was open (nothing journaled). */
  readonly recovery: EngineRecoveryView | null;
}

export interface EngineStoreState {
  /** `none` while the editor runs without an engine (plain `vite` dev, Storybook). */
  connection: ConnectionState | "none";
  /** The typed client of the live connection; `null` without an engine. */
  rpc: RpcClient | null;
  /** The supervisor's latest report; `null` without one. */
  supervisor: SupervisorStatus | null;
  /** Set while edits are refused (a blocking message is shown). */
  blocked: EngineBlock | null;
  /** The current restart notice, if any. */
  notice: EngineNotice | null;
  /**
   * The preview frame ring the engine announced in its last `rpc.hello` (`shm`, WP-1M.04):
   * `undefined` before the first handshake, `null` when the engine publishes none.
   */
  previewRing: PreviewRing | null | undefined;
}

/** A shared-memory frame ring: its name and the epoch its header must carry (RING.md). */
export interface PreviewRing {
  readonly name: string;
  readonly epoch: string;
}

export const initialEngineState: EngineStoreState = {
  connection: "none",
  rpc: null,
  supervisor: null,
  blocked: null,
  notice: null,
  previewRing: undefined,
};

export function createEngineStore() {
  return createStore<EngineStoreState>()(() => ({ ...initialEngineState }));
}

/** What the hooks and panels read; `startEngineRuntime` is the only writer. */
export const engineStore = createEngineStore();

export function useEngineStore<T>(selector: (state: EngineStoreState) => T): T {
  return useStore(engineStore, selector);
}

/** The connection state, for banners and disabled controls. */
export function useConnectionState(): EngineStoreState["connection"] {
  return useEngineStore((s) => s.connection);
}

/** Whether an engine is attached and the connection is up. */
export function useEngineReady(): boolean {
  return useEngineStore((s) => s.connection === "ready");
}

/** The status the top bar shows, from the connection, the supervisor and any block. */
export type EngineIndicator =
  | "none"
  | "connecting"
  | "ready"
  | "degraded"
  | "reconnecting"
  | "stopped"
  | "mismatch";

/** One shared empty list, so a selector reading it does not change identity every render. */
const NOTHING_DEGRADED: readonly { readonly subsystem: string; readonly reason: string }[] = [];

/** The subsystems the supervisor reports as degraded; empty when the engine is whole. */
export function engineDegraded(
  state: EngineStoreState,
): readonly { readonly subsystem: string; readonly reason: string }[] {
  return state.supervisor?.degraded ?? NOTHING_DEGRADED;
}

export function engineIndicator(state: EngineStoreState): EngineIndicator {
  if (state.blocked?.kind === "schema-mismatch") return "mismatch";
  if (state.blocked?.kind === "engine-failed") return "stopped";
  if (state.supervisor?.state === "unavailable") return "none";
  switch (state.connection) {
    case "none":
      return "none";
    case "ready":
      // A connected engine missing a subsystem still edits, so it stays a status, not a block.
      return engineDegraded(state).length > 0 ? "degraded" : "ready";
    case "reconnecting":
      return "reconnecting";
    case "failed":
    case "closed":
      return "stopped";
    default:
      return "connecting";
  }
}
