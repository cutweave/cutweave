TextArea is plain text over several lines, such as an asset's note: the TextField's look, taller, and Enter makes a new line.

**When to use**
- The note of a media asset in the Inspector's media info.
- Any free text of more than one line that is stored as it is typed (no formatting).
- Not for one line (TextField), tags (TagInput) or text that goes into the video (caption and text clips have their own editors).

**Anatomy**
`textarea.cw-field.cw-field--multiline` (`body`, full width, at least two `control-sm` tall, three rows by default, `space-1` / `space-2` padding, `surface-2`, `border-control`, `radius-sm`; placeholder `text-muted`). It grows only when the person drags its corner (`resize: vertical`). The label sits above it in `label` and `text-secondary`; a count or a reason sits under it in `caption`.

**The consumer provides**
`value` and `onChange` (every keystroke; the host commits on blur or Ctrl+Enter), a name (`<label htmlFor>` or `aria-label`), and optionally `invalid`, `rows`, `placeholder` ("Add a note") and `disabled`. Spell check and autocomplete are off.

**States**
Empty (placeholder); with text; hover (`surface-3`); focus-visible (marigold edge and `focus-ring`); invalid (`danger` edge and `aria-invalid`, with the reason under it); disabled (`border-subtle`, `text-disabled`: the media info disables the note while the engine is not running).

**Keyboard & accessibility**
A native textarea: Enter is a new line, so it never submits a dialog. The media info commits on Ctrl+Enter or when the focus leaves, and Escape puts the stored note back. An invalid field carries `aria-invalid`, and the host links the reason (a character count, "too long") with `aria-describedby` as a status line.

**Command mapping**
None by itself. The media info commits the note as one `media.set_note {media, note}`, one undo step; an unchanged note sends nothing.

**Do**
- Commit when the person is done (blur, Ctrl+Enter), not per keystroke.
- Show a count only as the text nears the limit, and say the limit when it is passed.
- Keep it plain: what is typed is what is stored.

**Don't**
- Don't make Enter submit; people expect a new line.
- Don't grow the field by itself as text is typed; the person sizes it.
- Don't use it for a single value that fits on one line.
