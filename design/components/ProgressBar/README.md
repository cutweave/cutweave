ProgressBar shows how far a job has got: a `marigold-fill` fill on a thin `border-control` track, from 0 to 100.

**When to use**
- Inside a JobProgress row (export, generation, transcription, proxy render) and a job Toast.
- Any task that reports a percentage and that the person may wait for.
- Not for a task that cannot say how far it is (say what is happening in words instead), a value the person sets (Slider) or a level meter (the mixer's meters have their own zones).

**Anatomy**
`.cw-bar` (`space-1` tall, `border-control` track, `radius-full`, clips its fill) > `.cw-bar__fill` (`marigold-fill`, as wide as `--value`). The bar fills the width it is given; the percent and the time left are text beside it, owned by the host (JobProgress puts the percent in `numeric`).

**The consumer provides**
`value` (0 to 100; anything outside is clamped and a non-number shows as 0) and `label` (names the bar, usually the job: "Exporting Shorts_final.mp4"). JobProgress turns the fill `danger` for a failed job, with an icon and words beside it.

**States**
Empty (0: the track alone); partway (the fill grows with `--value`); done (100: full track). The bar has no hover, focus or disabled state; it is not interactive. Width changes are not animated, so nothing moves on its own during playback.

**Keyboard & accessibility**
`role="progressbar"` with `aria-valuemin` 0, `aria-valuemax` 100 and `aria-valuenow` rounded to a whole percent, named by `label`. The percent is also shown as text by the host, so the fill is never the only way to read progress.

**Command mapping**
None. Progress comes from engine events (`job.progress`), so a job started by an agent over MCP fills the same bar.

**Do**
- Name the bar after the real job and file.
- Show the percent as text beside it, in `numeric`.
- Keep the fill `marigold-fill` while the job runs.

**Don't**
- Don't use agent blue for jobs an agent started; the ActorBadge says who.
- Don't animate the fill between updates or loop it while waiting.
- Don't use it for anything the person can drag.
