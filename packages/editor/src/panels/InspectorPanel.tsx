// SPDX-License-Identifier: GPL-3.0-or-later
import type { MediaAsset, MediaId, ProxyStatus } from "@cutweave/protocol";
import { formatTimecode } from "@cutweave/timeline";
import {
  Button,
  InspectorRow,
  NumberScrubber,
  Slider,
  TextField,
  withSize,
  withUnit,
} from "@cutweave/ui";
import { Fragment, memo, useEffect, useId, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { engineStore } from "../engine/engineStore.ts";
import type { TKey } from "../i18n/index.ts";
import { AudioSection } from "../inspector/AudioSection.tsx";
import { selectInspectedClips, selectSelectedMedia } from "../inspector/clips.ts";
import { InspectorEditor } from "../inspector/editor.ts";
import {
  FIELDS,
  type FieldDef,
  type NumberField,
  readField,
  SECTIONS,
  type SelectedClip,
  type TextField as TextFieldDef,
  type TimeField,
} from "../inspector/fields.ts";
import { LayoutSection } from "../inspector/LayoutSection.tsx";
import { PROXY_STATES } from "../inspector/labels.ts";
import { MediaOrganize } from "../inspector/MediaOrganize.tsx";
import { MediaPreview } from "../inspector/MediaPreview.tsx";
import { Section } from "../inspector/Section.tsx";
import { SequenceSection } from "../inspector/SequenceSection.tsx";
import { SpeedSection } from "../inspector/SpeedSection.tsx";
import { useClipsWithoutTiming, useProjectWithoutItems } from "../inspector/stable.ts";
import { TrackSection } from "../inspector/TrackSection.tsx";
import { VideoSections } from "../inspector/VideoSections.tsx";
import { isMovingPicture } from "../media/kinds.ts";
import { ContextSurface } from "../menus/host.tsx";
import { prefsStore, usePref } from "../prefs/prefsStore.ts";
import { openProjectSettings } from "../project/projectSettings.ts";
import { useDocStore } from "../state/docStore.ts";
import { selectActiveSequenceId, selectSequenceSummary } from "../state/selectors.ts";
import { toastStore } from "../state/toastStore.ts";
import { useViewStore } from "../state/viewStore.ts";
import { parseTimeInput, type TimeInputError } from "../time/timeInput.ts";
import { translator } from "../timeline/errors.ts";
import { fieldTime } from "../timeline/prefs.ts";
import { EmptyState } from "./EmptyState.tsx";

const TIME_ERROR: Record<TimeInputError, TKey> = {
  syntax: "inspector.time.invalid",
  needs_rate: "inspector.time.needsRate",
  range: "inspector.time.range",
  invalid: "inspector.time.frames",
};

const MEDIA_KIND: Record<MediaAsset["kind"], TKey> = {
  video: "inspector.media.kinds.video",
  audio: "inspector.media.kinds.audio",
  image: "inspector.media.kinds.image",
  image_sequence: "inspector.media.kinds.imageSequence",
  sequence_ref: "inspector.media.kinds.sequence",
};

/** How long a committed value stays on screen waiting for the document's patch. */
const COMMIT_SETTLE_MS = 500;

/** One editor per inspector panel; an open drag rolls back when the panel goes away. */
function useInspectorEditor(): InspectorEditor {
  const { t } = useTranslation();
  const latest = useRef(translator(t));
  latest.current = translator(t);
  const editor = useMemo(
    () =>
      new InspectorEditor({
        engine: engineStore,
        toasts: toastStore,
        t: (key, vars) => latest.current(key, vars),
      }),
    [],
  );
  useEffect(
    () => () => {
      void editor.dispose();
    },
    [editor],
  );
  return editor;
}

interface RowProps<F extends FieldDef> {
  readonly field: F;
  readonly clips: readonly SelectedClip[];
  readonly editor: InspectorEditor;
  readonly disabled: boolean;
}

/** A name field: commits on Enter or blur, Escape puts the old text back. */
function NameRow({ field, clips, editor, disabled }: RowProps<TextFieldDef>) {
  const { t } = useTranslation();
  const id = useId();
  const current = readField(clips, (item) => field.read(item));
  const [draft, setDraft] = useState<string | null>(null);
  const commit = (): void => {
    const next = draft;
    setDraft(null);
    if (next === null || (!current.mixed && next === current.value)) return;
    if (current.mixed && next === "") return;
    void editor.apply(field, clips, next);
  };
  return (
    <InspectorRow label={t(field.label)} htmlFor={id}>
      <TextField
        id={id}
        value={draft ?? (current.mixed ? "" : current.value)}
        placeholder={current.mixed ? t("inspector.mixed") : undefined}
        disabled={disabled}
        onChange={setDraft}
        onBlur={commit}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            commit();
          } else if (event.key === "Escape") {
            setDraft(null);
          }
        }}
      />
    </InspectorRow>
  );
}

/** Start or duration as a timecode (or seconds, or `f:N`); one clip at a time. */
function TimeRow({ field, clips, editor, disabled }: RowProps<TimeField>) {
  const { t } = useTranslation();
  const id = useId();
  const only = clips.length === 1 ? clips[0] : undefined;
  const [draft, setDraft] = useState<string | null>(null);
  const [error, setError] = useState<TimeInputError | null>(null);
  const flicks = only === undefined ? null : field.read(only.item);
  // Settings > Timeline > Show time as: a timecode, `f:48` or `2s` (each reads back as typed).
  const timeDisplay = usePref("timeline.time_display");
  const dropFrame = usePref("timeline.drop_frame");
  const shown =
    only === undefined || flicks === null
      ? ""
      : fieldTime(flicks, only.fps, {
          "timeline.time_display": timeDisplay,
          "timeline.drop_frame": dropFrame,
        });
  const commit = (): void => {
    if (only === undefined || draft === null) return;
    const parsed = parseTimeInput(draft, only.fps);
    if (!parsed.ok) {
      setError(parsed.error);
      return;
    }
    setError(null);
    setDraft(null);
    if (parsed.flicks !== flicks) void editor.apply(field, clips, parsed.flicks);
  };
  return (
    <>
      <InspectorRow label={t(field.label)} htmlFor={id}>
        <TextField
          id={id}
          numeric
          value={draft ?? shown}
          placeholder={only === undefined ? t("inspector.mixed") : undefined}
          disabled={disabled || only === undefined}
          invalid={error !== null}
          aria-describedby={error === null ? undefined : `${id}-error`}
          onChange={(value) => {
            setDraft(value);
            setError(null);
          }}
          onBlur={() => {
            if (error === null) commit();
          }}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              commit();
            } else if (event.key === "Escape") {
              setDraft(null);
              setError(null);
            }
          }}
        />
      </InspectorRow>
      {error === null ? null : (
        <p id={`${id}-error`} className="cw-inspector__invalid label" role="alert">
          {t(TIME_ERROR[error])}
        </p>
      )}
    </>
  );
}

/** A slider or scrubber: a drag is one gesture, release commits one undo entry. */
function NumberRow({ field, clips, editor, disabled }: RowProps<NumberField>) {
  const { t } = useTranslation();
  const current = readField(clips, (item) => field.read(item));
  // What the control shows while the engine catches up: the dragged value, until the document's
  // patch shows it (or, for a refused edit, a moment after the commit answered).
  const [draft, setDraft] = useState<number | null>(null);
  const [committed, setCommitted] = useState(false);
  const settle = useRef<ReturnType<typeof setTimeout> | null>(null);
  const stopSettling = (): void => {
    if (settle.current !== null) clearTimeout(settle.current);
    settle.current = null;
  };
  useEffect(() => stopSettling, []);
  useEffect(() => {
    if (committed && draft !== null && !current.mixed && current.value === draft) {
      stopSettling();
      setDraft(null);
      setCommitted(false);
    }
  }, [committed, draft, current.mixed, current.value]);
  const value = draft ?? current.value;
  const mixed = current.mixed && draft === null;
  // What the control shows right now. A ref, because the slider calls these handlers from its own
  // effects, with whatever closure it kept: the echo it sends must see the latest value.
  const shown = useRef({ value, drafted: draft !== null, mixed: current.mixed });
  shown.current = { value, drafted: draft !== null, mixed: current.mixed };
  const onChange = (next: number): void => {
    // A controlled slider echoes the value it shows whenever its prop changes: not an edit.
    const now = shown.current;
    if (next === now.value && (now.drafted || !now.mixed)) return;
    shown.current = { value: next, drafted: true, mixed: now.mixed };
    stopSettling();
    setCommitted(false);
    setDraft(next);
    editor.live(field, clips, next);
  };
  const onCommit = (next: number): void => {
    // The slider reports a key press's commit before its change: show the value now, so the
    // change that follows is recognised as an echo and does not start another edit.
    shown.current = { value: next, drafted: true, mixed: shown.current.mixed };
    stopSettling();
    setDraft(next);
    void editor.commit(field, clips, next).finally(() => {
      setCommitted(true);
      settle.current = setTimeout(() => {
        setDraft(null);
        setCommitted(false);
      }, COMMIT_SETTLE_MS);
    });
  };
  if (field.control === "slider") {
    return (
      <Slider
        label={t(field.label)}
        value={value}
        min={field.min}
        max={field.max}
        step={field.step}
        disabled={disabled}
        format={(v) =>
          mixed ? t("inspector.mixed") : field.unit === undefined ? `${v}` : withUnit(v, field.unit)
        }
        onChange={onChange}
        onCommit={onCommit}
      />
    );
  }
  return (
    <InspectorRow label={t(field.label)}>
      <NumberScrubber
        aria-label={t(field.label)}
        value={value}
        mixed={mixed}
        min={field.min}
        max={field.max}
        step={field.step}
        {...(field.unit !== undefined && { unit: field.unit })}
        {...(field.precision !== undefined && { precision: field.precision })}
        disabled={disabled}
        onChange={onChange}
        onCommit={onCommit}
      />
    </InspectorRow>
  );
}

/** What "Copy value" copies for a row: the text, the timecode or the number with its unit. */
function rowText(field: FieldDef, clips: readonly SelectedClip[]): string {
  const only = clips.length === 1 ? clips[0] : undefined;
  if (field.control === "time") {
    const flicks = only === undefined ? null : field.read(only.item);
    return only === undefined || flicks === null
      ? ""
      : fieldTime(flicks, only.fps, prefsStore.getState().values);
  }
  const current = readField(clips, field.read as (item: SelectedClip["item"]) => string | number);
  if (current.mixed) return "";
  return "unit" in field && field.unit !== undefined
    ? withUnit(current.value, field.unit)
    : `${current.value}`;
}

function FieldRow({ field, ...rest }: RowProps<FieldDef>) {
  const { t } = useTranslation();
  const row =
    field.control === "text" ? (
      <NameRow field={field} {...rest} />
    ) : field.control === "time" ? (
      <TimeRow field={field} {...rest} />
    ) : (
      <NumberRow field={field} {...rest} />
    );
  // Right-click on the label (a field has the text menu): Copy value.
  return (
    <ContextSurface
      surface="inspector.row"
      className="cw-context-surface"
      target={() => ({ name: t(field.label), data: { text: rowText(field, rest.clips) } })}
    >
      {row}
    </ContextSurface>
  );
}

/** Where the clip's picture comes from, and whether a proxy stands in for it. */
function SourceRows({ clip }: { readonly clip: SelectedClip }) {
  const { t } = useTranslation();
  // The asset, not the document: a clip dragged on the timeline changes the document on every
  // update (issue #244).
  const media = useDocStore((s) => s.project?.media[clip.item.media as MediaId]);
  const rpc = useStore(engineStore, (s) => (s.blocked === null ? s.rpc : null));
  const [proxy, setProxy] = useState<ProxyStatus | null>(null);
  const mediaId = clip.item.media;
  const isVideo = isMovingPicture(media?.kind);
  useEffect(() => {
    setProxy(null);
    if (rpc === null || !isVideo) return;
    let live = true;
    rpc
      .call("media.proxy_status", { media: [mediaId] })
      .then((out) => {
        if (live) setProxy(out.proxies[0]?.status ?? null);
      })
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, [rpc, mediaId, isVideo]);
  const name = fileName(media?.path_abs ?? media?.path_rel ?? null);
  return (
    <>
      <InspectorRow label={t("inspector.clipInfo.source")}>
        <span className="numeric" data-testid="clip-source">
          {name ?? t("inspector.clipInfo.unknownSource")}
        </span>
      </InspectorRow>
      {proxy === null ? null : (
        <InspectorRow label={t("inspector.clipInfo.proxy")}>
          <span className="body" data-testid="clip-proxy">
            {t(PROXY_STATES[proxy])}
          </span>
        </InspectorRow>
      )}
    </>
  );
}

/**
 * One section of hand-built rows. Memoized on plain values, so a drag that only moves the clip
 * (issue #244) draws just the section that shows its timing.
 */
const FieldsSection = memo(function FieldsSection({
  section,
  clips,
  editor,
  locked,
}: {
  readonly section: (typeof SECTIONS)[number];
  readonly clips: readonly SelectedClip[];
  readonly editor: InspectorEditor;
  readonly locked: boolean;
}) {
  const { t } = useTranslation();
  const ids = clips.map((c) => c.item.id);
  const only = clips.length === 1 ? clips[0] : undefined;
  return (
    <Section id={section.id} label={t(section.label)} ids={ids}>
      <div className="cw-inspector__rows">
        {FIELDS.filter((f) => f.section === section.id).map((field) => (
          <FieldRow key={field.id} field={field} clips={clips} editor={editor} disabled={locked} />
        ))}
        {section.id === "clip" && only !== undefined ? <SourceRows clip={only} /> : null}
        {section.id === "timing" && clips.length > 1 ? (
          <p className="cw-inspector__note label">{t("inspector.multipleTime")}</p>
        ) : null}
      </div>
    </Section>
  );
});

const MemoVideoSections = memo(VideoSections);
const MemoSpeedSection = memo(SpeedSection);
const MemoAudioSection = memo(AudioSection);
const MemoLayoutSection = memo(LayoutSection);
const MemoTrackSection = memo(TrackSection);

/**
 * The inspector of one or more selected clips. While a clip is dragged only its timing changes:
 * the Timing section gets the clips as they are, every other part the clips and project it last
 * drew (`stable.ts`), so a drag update draws one section, not the whole panel (issue #244).
 */
function ClipInspector({
  clips,
  editor,
}: {
  readonly clips: readonly SelectedClip[];
  readonly editor: InspectorEditor;
}) {
  const { t } = useTranslation();
  const rest = useClipsWithoutTiming(clips);
  const project = useProjectWithoutItems(
    useDocStore((s) => s.project),
    rest,
  );
  const locked = rest.some((c) => c.locked);
  return (
    <div className="cw-inspector" data-testid="clip-inspector">
      {rest.length > 1 ? (
        <p className="cw-inspector__note body">{t("inspector.multiple", { count: rest.length })}</p>
      ) : null}
      {locked ? <p className="cw-inspector__note body">{t("timeline.reason.locked")}</p> : null}
      {SECTIONS.map((section) => (
        <Fragment key={section.id}>
          <FieldsSection
            section={section}
            clips={section.id === "timing" ? clips : rest}
            editor={editor}
            locked={locked}
          />
          {section.id === "timing" ? (
            <>
              <MemoVideoSections clips={rest} editor={editor} locked={locked} />
              <MemoSpeedSection project={project} clips={rest} editor={editor} locked={locked} />
              <MemoAudioSection project={project} clips={rest} editor={editor} locked={locked} />
              <MemoLayoutSection clips={rest} locked={locked} />
            </>
          ) : null}
        </Fragment>
      ))}
      <MemoTrackSection project={project} clips={rest} editor={editor} />
    </div>
  );
}

function fileName(path: string | null): string | null {
  return path === null ? null : (path.split(/[\\/]/).filter(Boolean).at(-1) ?? path);
}

/** Probe facts of a media asset selected in the bin. */
function MediaInfo({ media }: { readonly media: MediaAsset }) {
  const { t } = useTranslation();
  const video = media.probe.streams.find((s) => s.kind === "video");
  const fps = media.probe.fps;
  const timeBase = fps ?? { num: 30, den: 1 };
  const rate = fps === null ? null : Math.round((fps.num / fps.den) * 1000) / 1000;
  const audio = media.probe.audio;
  const stub = media.probe.stub === true;
  const name = fileName(media.path_abs ?? media.path_rel);
  return (
    <div className="cw-inspector" data-testid="media-inspector">
      <Section id="media" label={t("inspector.media.title")}>
        <ContextSurface
          surface="inspector.picture"
          className="cw-context-surface"
          target={() => ({ ids: [media.id] })}
        >
          <MediaPreview key={media.id} media={media} />
        </ContextSurface>
        <div className="cw-inspector__rows">
          {name === null ? null : (
            <ContextSurface
              surface="inspector.path"
              className="cw-context-surface"
              target={() => ({ ids: [media.id] })}
            >
              <InspectorRow label={t("inspector.media.path")}>
                <span className="numeric">{name}</span>
              </InspectorRow>
            </ContextSurface>
          )}
          <InspectorRow label={t("inspector.media.kind")}>
            <span className="body">{t(MEDIA_KIND[media.kind])}</span>
          </InspectorRow>
          {media.probe.duration === null ? null : (
            <InspectorRow label={t("inspector.media.duration")}>
              <span className="numeric">{formatTimecode(media.probe.duration, timeBase)}</span>
            </InspectorRow>
          )}
          {video?.width == null || video.height == null ? null : (
            <InspectorRow label={t("inspector.media.resolution")}>
              <span className="numeric">{withSize(video.width, video.height)}</span>
            </InspectorRow>
          )}
          {rate === null ? null : (
            <InspectorRow label={t("inspector.media.frameRate")}>
              <span className="numeric">{withUnit(rate, "fps")}</span>
            </InspectorRow>
          )}
          {video?.codec == null ? null : (
            <InspectorRow label={t("inspector.media.video")}>
              <span className="numeric">{video.codec}</span>
            </InspectorRow>
          )}
          {audio === null ? null : (
            <InspectorRow label={t("inspector.media.audioStream")}>
              <span className="numeric">
                {t("inspector.media.audioValue", {
                  rate: String(audio.rate),
                  channels: String(audio.channels),
                })}
              </span>
            </InspectorRow>
          )}
          {stub ? (
            <p className="cw-inspector__note label">{t("inspector.media.placeholder")}</p>
          ) : null}
        </div>
      </Section>
      {/* Rating, tags and note (WP-2F.06b): what the person says about the asset. */}
      <Section id="organize" label={t("inspector.media.organize")}>
        <MediaOrganize media={media} />
      </Section>
    </div>
  );
}

/** Nothing selected: the empty state, the active sequence's format and the project's length. */
function ProjectInspector({ editor }: { readonly editor: InspectorEditor }) {
  const { t } = useTranslation();
  const project = useDocStore((s) => s.project);
  const summary = useMemo(() => selectSequenceSummary(project), [project]);
  const sequenceId = selectActiveSequenceId(project);
  const sequence = sequenceId === null ? undefined : project?.sequences[sequenceId];
  return (
    <div className="cw-inspector">
      <EmptyState
        icon="sliders-horizontal"
        title={t("inspector.emptyTitle")}
        body={t("inspector.emptyBody")}
      />
      {sequenceId === null || sequence === undefined ? null : (
        <SequenceSection
          key={sequenceId}
          sequence={sequenceId}
          format={sequence.format}
          editor={editor}
        />
      )}
      {summary === null ? null : (
        <Section id="project" label={t("inspector.project")}>
          <InspectorRow label={t("inspector.duration")}>
            <span className="numeric" data-testid="project-duration">
              {formatTimecode(summary.duration, summary.frameRate)}
            </span>
          </InspectorRow>
          <Button
            variant="ghost"
            size="sm"
            icon="sliders-horizontal"
            onClick={() => openProjectSettings()}
            data-testid="inspector-project-settings"
          >
            {t("inspector.projectSettings")}
          </Button>
        </Section>
      )}
    </div>
  );
}

/**
 * Right dock panel (WP-1M.07): the selected clip's properties, a media asset's probe info, or the
 * project when nothing is selected. Every edit is an engine command: sliders and scrubbers send
 * `item.set_props` in a gesture, start and duration send `item.move` and `clip.trim`.
 */
export function InspectorPanel() {
  const selection = useViewStore((s) => s.selection);
  const project = useDocStore((s) => s.project);
  const editor = useInspectorEditor();
  const clips = useMemo(() => selectInspectedClips(project, selection), [project, selection]);
  const media = useMemo(() => selectSelectedMedia(project, selection), [project, selection]);
  if (clips.length > 0) return <ClipInspector clips={clips} editor={editor} />;
  if (media !== null) return <MediaInfo media={media} />;
  return <ProjectInspector editor={editor} />;
}
