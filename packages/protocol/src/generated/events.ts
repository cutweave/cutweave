// @generated — do not edit; run cargo xtask gen
import type { AgentConnection, AudioOutputMoved, AudioRecording, AutosaveFailed, CommandPanicked, DocPatched, DocReset, GestureCancelled, HistoryChanged, JobInfo, MediaAnalysisFailed, MediaImportProgress, MediaIndexed, MissingPlugin, PlaybackMeters, PluginChange, ProjectClosed, ProjectDirty, ProjectOpenFailed, ProjectOpening, ProjectSaved, ProjectStatus, RecoveryPayload, TxActivity, TxEnded } from "./types.ts";

/** Event name to payload (document events and engine events). */
export type EventMap = {
  "audio.output_moved": AudioOutputMoved;
  "audio.recording": AudioRecording;
  "doc.command_panicked": CommandPanicked;
  "doc.patched": DocPatched;
  "doc.reset": DocReset;
  "edit.history_changed": HistoryChanged;
  "gesture.cancelled": GestureCancelled;
  "job.progress": JobInfo;
  "media.analysis_failed": MediaAnalysisFailed;
  "media.import_progress": MediaImportProgress;
  "media.indexed": MediaIndexed;
  "playback.meters": PlaybackMeters;
  "plugin.changed": PluginChange;
  "plugin.missing": MissingPlugin;
  "project.autosave_failed": AutosaveFailed;
  "project.closed": ProjectClosed;
  "project.connection_closed": AgentConnection;
  "project.connection_opened": AgentConnection;
  "project.dirty": ProjectDirty;
  "project.open_failed": ProjectOpenFailed;
  "project.opened": ProjectStatus;
  "project.opening": ProjectOpening;
  "project.recovery_available": RecoveryPayload;
  "project.saved": ProjectSaved;
  "tx.closed": TxEnded;
  "tx.locked": TxActivity;
  "tx.opened": TxActivity;
};
