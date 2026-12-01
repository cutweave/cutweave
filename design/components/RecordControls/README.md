RecordControls is the Timeline toolbar's voiceover recorder: a record button, then a 3-2-1 count-in, then the take's input level and length while it records.

**When to use**
- Recording a voiceover onto the timeline at the playhead, against the mix that plays while you speak.
- Only in the Timeline panel's toolbar. It follows the engine's take wherever it was started, so a take an agent starts shows here too.
- Not for watching levels during playback (that is the mixer) or for importing audio files.

**Anatomy**
- **Record button:** an `IconButton` with `mic` and the tooltip "Record a voiceover", between two toolbar separators after the marker and in/out buttons.
  - While a take runs it is pressed (`aria-pressed`): the pressed-toggle `marigold-subtle` fill and `marigold-text` icon.
  - Its name and tooltip become "Stop recording".
- `.cw-record__countdown`: during the count-in, the whole seconds still to wait (3, 2, 1).
  - `danger`, set in `timecode` (mono, tabular figures), at the toolbar's body size.
  - At least `control-md` wide.
- `.cw-record__status`: after the count-in, three parts `space-1-5` apart.
  - `.cw-bar.cw-record__meter`: a `ProgressBar` a third of `layer-width-sm` wide, drawn as a level meter: `meter-well` with a `border-default` edge, and a fill in `meter-safe` below -18 dBFS, `meter-hot` to -6 and `meter-over` above. It shows the louder input channel from -60 dBFS (empty) to full scale (full).
  - `.cw-record__clock`: how long the take is, as `m:ss` counting up, in `text-secondary`, set in `numeric`. It is not a timecode: a take has no frame grid of its own.
  - `.cw-record__lost`: "The microphone stopped" in `warning`, when the input was interrupted.
- Everything sits in the toolbar's row of buttons and wraps with them in a narrow Timeline.

**The consumer provides**
- The timeline host, which starts and stops the take, and whether an engine sequence is shown.
- The `audio.recording` events, kept in `recordingStore`: the take's state (count-in, recording, interrupted), the count-in left, the level of each channel and the take's length.
- Whether a start or a stop is still in flight.
- The count-in: three seconds. Settings > Audio will own the person's own value; until then the engine picks the input device and the latency compensation.

**States**
- Idle: the button alone.
- Disabled: no engine sequence is shown, or a start or a stop is in flight.
- Count-in:
  - Before the take starts, the playhead goes back by the count-in, so when the count ends the timeline is where the clip will begin.
  - Then the timeline plays and the button is pressed with the number beside it.
- Recording: pressed button, level bar and clock. A take locks the transport: a seek is refused until it stops.
- Interrupted: the level bar and the clock stay, followed by "The microphone stopped".
- Stopped: the take goes on its audio track and the status goes away.
  - Stopping during the count-in throws the take away: nothing has been written yet.
- Failed: when the engine refuses a start or a stop, a toast says "Voiceover not recorded". A refused start puts the playhead back where it was.
- Only the level bar and the clock change while a take runs, at the rate of the events (about thirty a second). The rest of the toolbar does not redraw for them.

**Keyboard & accessibility**
- The button is a toggle named "Record a voiceover" or "Stop recording", with the same words in its tooltip. Enter or Space presses it.
- The countdown is a polite live region (`role="status"`), so each number is read out.
- The level bar is a `progressbar` named "Input level", 0 to 100.
- The clock is a `timer` named "Recorded so far".
- "The microphone stopped" is an `alert`, read out at once.

**Command mapping**
- Record: the playhead goes back by the count-in, then `audio.record_start {sequence, at, count_in: "3s"}`, then the transport plays.
- Stop: `audio.record_stop {cancel: false}`. During the count-in: `audio.record_stop {cancel: true}`.
- The button goes through the timeline host like every toolbar button. An agent or the CLI sends the same commands, and the display follows their events the same way.

**Do**
- Keep the recorder with the other timeline tools, between separators.
- Count in before anything is written, so the person is ready to speak.
- Say in words when the input stops.

**Don't**
- Don't show the take's length as a timecode; `m:ss` says how long the person has been speaking.
- Don't keep an empty take when someone stops during the count-in.
- Don't drive the display from the button's own clicks: it follows the engine's events, so every take shows the same way.
