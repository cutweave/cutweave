// SPDX-License-Identifier: GPL-3.0-or-later
// The built-in panels, registered once when the dock is imported. Minimum sizes come from layout
// tokens (design/tokens.json), so no pixel literal lives here.
import { tokenPx } from "../dock/theme.ts";
import { ExportQueuePanel } from "../export/ExportQueuePanel.tsx";
import "../export/queueRegistration.ts";
import { QUEUE_PANEL } from "../export/useExport.ts";
import { HistoryPanel } from "../history/HistoryPanel.tsx";
import { AssetBrowserPanel } from "../panels/AssetBrowserPanel.tsx";
import { GraphEditorPanel } from "../panels/graph/GraphEditorPanel.tsx";
import "../history/index.ts";
import { MixerPanel } from "../mixer/MixerPanel.tsx";
import { InspectorPanel } from "../panels/InspectorPanel.tsx";
import { PreviewPanel } from "../panels/PreviewPanel.tsx";
import { TimelinePanel } from "../panels/TimelinePanel.tsx";
import { registerPanel } from "./panelRegistry.ts";

/** The Graph Editor panel's id (WP-2C.07). */
export const GRAPH_PANEL = "graph-editor";
/** The Mixer panel's id (WP-2E.05). */
export const MIXER_PANEL = "mixer";

export function registerBuiltinPanels(): void {
  registerPanel({
    id: "assets",
    title: "panel.assets",
    component: AssetBrowserPanel,
    defaultDock: { ref: "preview", direction: "left" },
    minSize: () => ({ width: tokenPx("--layer-width-sm") }),
  });
  registerPanel({
    id: "preview",
    title: "panel.preview",
    component: PreviewPanel,
    defaultDock: { ref: "timeline", direction: "above" },
    minSize: () => ({ width: tokenPx("--layer-width-md") }),
  });
  registerPanel({
    id: "inspector",
    title: "panel.inspector",
    component: InspectorPanel,
    defaultDock: { ref: "preview", direction: "right" },
    minSize: () => ({ width: tokenPx("--layer-width-sm") }),
  });
  registerPanel({
    id: "timeline",
    title: "panel.timeline",
    component: TimelinePanel,
    defaultDock: { ref: null, direction: "below" },
    minSize: () => ({ height: tokenPx("--track-md") * 3 }),
  });
  // WP-2H.11: opens as a tab next to the Inspector, from Edit > History or View > Panels.
  registerPanel({
    id: "history",
    title: "panel.history",
    component: HistoryPanel,
    defaultDock: { ref: "inspector", direction: "within" },
    startClosed: true,
    minSize: () => ({ width: tokenPx("--layer-width-sm") }),
  });
  // WP-2G.04: the export queue, a tab next to the Inspector, from View > Panels or the toast
  // of an export added to the queue.
  registerPanel({
    id: QUEUE_PANEL,
    title: "panel.exports",
    component: ExportQueuePanel,
    defaultDock: { ref: "inspector", direction: "within" },
    startClosed: true,
    minSize: () => ({ width: tokenPx("--layer-width-sm") }),
  });
  // WP-2C.07: the graph editor, a tab next to the Timeline, from View > Panels.
  registerPanel({
    id: GRAPH_PANEL,
    title: "panel.graph",
    component: GraphEditorPanel,
    defaultDock: { ref: "timeline", direction: "within" },
    startClosed: true,
    minSize: () => ({ height: tokenPx("--track-md") * 3 }),
  });
  // WP-2E.05: the mixer, a tab next to the Inspector, from View > Panels. Closed until asked for:
  // a layout saved before it existed does not grow a panel it never had.
  registerPanel({
    id: MIXER_PANEL,
    title: "panel.mixer",
    component: MixerPanel,
    defaultDock: { ref: "inspector", direction: "within" },
    startClosed: true,
    minSize: () => ({ width: tokenPx("--layer-width-md") }),
  });
}

registerBuiltinPanels();
