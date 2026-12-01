// SPDX-License-Identifier: GPL-3.0-or-later
// The empty state every panel shows before it has anything (design/README.md, states): what will
// appear here, in the panel's own words, and the first thing to do. The agent tone tints the icon
// for AI surfaces.
import { Button, Panel } from "@cutweave/ui";
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { EditorStory } from "../stories/EditorStory.tsx";
import { EmptyState } from "./EmptyState.tsx";

export default {
  title: "Editor/Empty state",
};

const column = { width: "var(--layer-width-md)" } as const;

function InPanel({ title, children }: { readonly title: string; readonly children: ReactNode }) {
  return (
    <div style={column}>
      <Panel title={title}>{children}</Panel>
    </div>
  );
}

function MixerEmpty() {
  const { t } = useTranslation();
  return (
    <InPanel title={t("panel.mixer")}>
      <EmptyState
        icon="audio-waveform"
        title={t("mixer.empty.title")}
        body={t("mixer.empty.body")}
      />
    </InPanel>
  );
}

function HistoryEmpty() {
  const { t } = useTranslation();
  return (
    <InPanel title={t("panel.history")}>
      <EmptyState
        icon="history"
        title={t("history.panel.emptyTitle")}
        body={t("history.panel.emptyBody")}
      />
    </InPanel>
  );
}

function StudioEmpty() {
  const { t } = useTranslation();
  return (
    <InPanel title={t("assets.tabs.ai-studio")}>
      <EmptyState
        icon="sparkles"
        tone="agent"
        title={t("assets.empty.ai-studio.title")}
        body={t("assets.empty.ai-studio.body")}
      />
    </InPanel>
  );
}

/** The dock's own empty state, as it lays it out (`Dock.tsx`). */
function DockEmpty() {
  const { t } = useTranslation();
  return (
    <div className="cw-dock-empty">
      <EmptyState icon="layout-grid" title={t("dock.empty.title")} body={t("dock.empty.body")}>
        <div className="cw-dock-empty__actions">
          <Button variant="primary">{t("dock.empty.reopen")}</Button>
          <Button>{t("workspace.reset")}</Button>
        </div>
      </EmptyState>
    </div>
  );
}

/** The Mixer before the sequence has sound: a fader for each audio track will be here. */
export const Mixer = {
  render: () => (
    <EditorStory>
      <MixerEmpty />
    </EditorStory>
  ),
};

/** The History panel before the first change. */
export const History = {
  render: () => (
    <EditorStory>
      <HistoryEmpty />
    </EditorStory>
  ),
};

/** An AI surface: the icon takes the agent tone. */
export const AgentTone = {
  render: () => (
    <EditorStory>
      <StudioEmpty />
    </EditorStory>
  ),
};

/** With its first actions: the dock once every panel is closed. */
export const WithActions = {
  render: () => (
    <EditorStory size={{ width: "var(--layer-width-lg)", height: "var(--layer-width-sm)" }}>
      <DockEmpty />
    </EditorStory>
  ),
};
