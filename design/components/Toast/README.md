Toast is a transient notification that reports the outcome of a command or the progress of a background job without blocking the editor.

**When to use**
- Export finished, media missing, generation failed, long job running.
- Outcomes that happened out of view or from an agent over MCP.
- Not for validation errors beside a field, or decisions (use Dialog or ProposalBar).
- **Tones:** `success`, `info` (info icon), `warning`, `danger`, `job` (progress) and `agent` (sparkles icon) for what an agent did or tried.

**Anatomy**
`.cw-toast` (`surface-2`, `radius-md`, `shadow-popover`, `space-3` padding, `z-toast`) > tone icon (`success`, `warning`, `danger`, `marigold-text` for jobs, `agent-text` for agent notes) > `__main`: `__title` (type: body-strong), `__text` (type: body, `text-secondary`), optional `.cw-bar` progress (marigold fill on `border-control`) and `__actions` (Button `--sm`) > dismiss IconButton `--sm`. Set tone via `data-tone`. An agent note also draws an `agent` stripe along its leading edge.

**The consumer provides**
Tone, title, message with real values (file names, timecodes), optional actions with their commands, progress and ETA for jobs, and auto-dismiss timing.

**States**
Success, info and agent notes auto-dismiss after 5 s (an agent note that needs a person passes its own duration); warning and error persist until dismissed; job toast updates in place and becomes success or error when done; hover/focus pauses dismissal. A toast that goes by itself and carries no action takes no pointer events (`data-actionable="false"`), so a click over it reaches the surface underneath; its Dismiss button keeps its own clicks. One that carries actions, cancels a job or waits to be dismissed keeps them all. Where the stack sits is the host's to choose: the default is the bottom-right corner, and the editor places it at the top right of the preview, clear of the timeline. Appears with `duration-slow` and `easing-enter`, disabled under reduced motion.

**Keyboard & accessibility**
`role="status"` for success, warning and job; `role="alert"` for errors. The icon is always paired with a title, so color is never alone. Actions are reachable via a landmark shortcut; Escape dismisses the focused toast. The progress bar has `role="progressbar"` and values.

**Command mapping**
Toasts are subscribed to engine events (`export.finished`, `ai.generate.failed`, `job.progress`). Actions dispatch commands: Retry -> `job.retry {id}`, Cancel -> `job.cancel {id}`, Show in folder -> `fs.reveal {path}`.

**Do**
- Use real file names and timecodes ("Exported 00:00:58 to Shorts_final.mp4").
- Keep one primary action; use ghost for secondary.
- Use `marigold` only for the job progress fill.
- Use the `agent` tone only for what an agent did or tried; a person's own outcomes keep their status tone.

**Don't**
- Don't stack more than three toasts; collapse into a job list.
- Don't auto-dismiss errors.
