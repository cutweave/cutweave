// SPDX-License-Identifier: GPL-3.0-or-later
// The app's transport controller over the global stores, and the shell wiring that binds it: the
// transport keys (through the keymap) and the playhead following `playback.state`.
import { useEffect } from "react";
import { engineStore } from "../engine/engineStore.ts";
import { i18n } from "../i18n/index.ts";
import { prefsStore } from "../prefs/prefsStore.ts";
import { sessionStore } from "../session/sessionStore.ts";
import { docStore } from "../state/docStore.ts";
import { playbackStore } from "../state/playbackStore.ts";
import { recordingStore } from "../state/recordingStore.ts";
import { toastStore } from "../state/toastStore.ts";
import { viewStore } from "../state/viewStore.ts";
import { keymap, useKeymapListener } from "./keymap.ts";
import { TransportController } from "./transport.ts";

let shared: TransportController | null = null;

/** The app's transport, created on first use. */
export function transportController(): TransportController {
  shared ??= new TransportController({
    engine: engineStore,
    playback: playbackStore,
    view: viewStore,
    doc: docStore,
    // The project a gain patch is for (ADR-0050); the engine refuses one for a project it has
    // left rather than setting the gain of the project just opened.
    project: () => sessionStore.getState().path,
    // Settings > Playback (WP-2H.10): read at each stop, so a change applies at once.
    returnToStart: () => prefsStore.getState().values["playback.return_to_start"],
    // A take locks the transport (issue #296): what the engine would refuse is not sent.
    recording: () => recordingStore.getState().live !== null,
    onUnsupported: () =>
      toastStore.getState().push({
        tone: "info",
        title: i18n.t("transport.unsupportedTitle"),
        message: i18n.t("transport.unsupported"),
      }),
    onError: (error) => console.warn("[transport]", error),
  });
  return shared;
}

/**
 * Mount once (the shell): window keys go through the keymap, the transport actions are
 * registered there, and the timeline's playhead follows the engine's.
 */
export function useTransportWiring(): void {
  useKeymapListener();
  useEffect(() => {
    const transport = transportController();
    const offs = [
      transport.attach(),
      keymap.register("transport:togglePlay", () => void transport.togglePlay()),
      keymap.register("transport:playFromStart", () => void transport.playFromStart()),
      keymap.register("transport:reverse", () => void transport.shuttle("J")),
      keymap.register("transport:pause", () => void transport.shuttle("K")),
      keymap.register("transport:forward", () => void transport.shuttle("L")),
      keymap.register("transport:stepBack", () => void transport.step(-1)),
      keymap.register("transport:stepForward", () => void transport.step(1)),
      keymap.register("transport:toStart", () => void transport.toStart()),
      keymap.register("transport:toEnd", () => void transport.toEnd()),
    ];
    return () => {
      for (const off of offs) off();
    };
  }, []);
}
