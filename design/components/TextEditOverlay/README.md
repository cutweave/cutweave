TextEditOverlay is how you work on a text item in the Preview: a selected item shows its box and handles, and a double-click puts a caret where the engine laid out the glyphs, so the words change in the frame as you type.

**When to use**
- A text item selected in the Preview (WP-3A.07). Captions will reuse the caret and selection (WP-3E).
- Not for clips: their box and handles are the TransformOverlay's. Not for the inspector's Text field, which is a plain TextArea.

**Anatomy**
Everything is DOM in the Preview frame's overlay layer, like the TransformOverlay. It is placed from `text.layout{item}` (the text box, each line and each glyph in canvas pixels), mapped into the frame through the item's transform. The engine draws the words; the overlay draws only what it adds to them.
- **Box** `.cw-textedit__box`: the text box, a `border-thick` `marigold` line with a 1px `overlay-guide-shadow` edge, so it reads on any footage.
- **Handles**, while the item is selected and not being edited:
  - Corners: `space-3` marigold squares. Dragging one scales the item (`transform.scale`, keeping its shape; Shift frees it), as for a clip.
  - Left and right: bars, `space-1-5` × `space-6`, that set the **wrap width**. The words rewrap and their size stays.
  - Top and bottom: bars that set the box's **height**, which vertical alignment and auto-fit work in.
  - Rotate: a round handle on a stalk above the top edge. The anchor point is drawn as for a clip.
  - Bars, not squares, on the sides say "this reshapes the box"; the same shapes as a clip's crop edges.
- **While editing,** the box drops to `border-thin` and the handles hide.
  - **Caret** `.cw-textedit__caret`: `border-thick` wide, `marigold`, as tall as its line (ascent plus descent from the layout), with the same 1px edge.
  - **Selection** `.cw-textedit__sel`: one rectangle per line it covers, `marigold-subtle` with a `border-thick` marigold underline, so it reads on bright and dark footage.
  - **Composition** `.cw-textedit__ime`: a dotted `border-thick` marigold underline under the text an input method is composing.
  - **Input** `.cw-textedit__input`: a hidden textarea that receives the keys and the input method. It stays at the caret, so the system's candidate window opens beside the line.
- **Agents**, in agent blue only:
  - **In use** `.cw-textedit__inuse`: a dashed `border-thick` `agent` outline around a text item that another actor's open transaction holds, with a lock badge (`agent` fill, `on-agent` icon) whose tooltip says who: "In use by Copilot". It is the timeline's in-use mark.
  - **Proposed** `.cw-textedit__proposal`: a text item an agent proposes, dashed and hatched in `agent` and `agent-subtle` until you accept it in the ProposalBar.

**Entering and leaving**

| To | Do |
|---|---|
| Select the item | Click its words. A click on empty frame clears it. |
| Start editing | Double-click the words (the caret lands where you clicked), press Enter on the selected item, or choose Edit text in its context menu. A new item from Add text starts in editing with its words selected, so typing replaces them. |
| Break a line | Enter, or Shift+Enter. |
| Commit and stop editing | Escape, a click outside the box, or Ctrl+Enter (Cmd+Enter on macOS). The item stays selected; a second Escape clears the selection. |
| Move the caret | Arrows; Home and End for the line; Ctrl+Home and Ctrl+End for the text; Ctrl with Left or Right for a word (the layout's words). |
| Select characters | Shift with any of the above, a drag, a double-click on a word, a triple-click on a line, or Ctrl+A for all of this item's words. |
| Undo while editing | Ctrl+Z undoes typing inside the session. Once you stop editing, the whole session is one step in History. |

- Playback is off while you edit: Space types a space. Stop editing to play.
- While characters are selected, the inspector's font, color and case rows style them; every other row applies to the whole text ([TextInspector](../TextInspector/README.md)).

**Input methods (IME)**
- The hidden input follows the caret, so the system puts its candidate window under the line you are typing.
- The text being composed goes into the item as you compose, so the engine draws it in the item's own font and style. The overlay underlines it with a dotted line.
- Escape first cancels the composition (the input method's own), and only a second Escape commits the edit.

**An agent's edit while you type**
- Your editing session holds the item: an open `gesture` transaction locks what it touches (arch §5.2). An agent's change to that item is refused with `Conflict{item_in_gesture}` naming you as the holder, and the agent can try again once you stop editing. The words never change under your caret.
- Agents can change other items meanwhile. An item an agent is working on shows the In use mark until it commits or cancels, and its words change in the frame as it works. You cannot start editing an item another actor holds: a double-click says "In use by Copilot. Try again when they finish."
- A text item an agent proposes shows as proposed, with Accept and Reject in the ProposalBar. Accepting it is one step in History, named for the agent.
- History names who made each step (ADR-0019), so "Edit text, you" and "Change text, Copilot" read apart.

**The consumer provides**
- The item and its `text.layout` answer, the frame's mapping from canvas pixels to frame pixels with the item's transform, and the mode (selected or editing).
- The open transactions and who holds them (`edit.locks` and the `tx.*` events), for the In use marks.
- The commands below.

**States**
- Selected (box and handles), editing (caret), editing with a selection, composing.
- Locked track: no handles and no editing; the box is `border-thin` and its tooltip says "Track is locked".
- Held by another actor (In use); proposed by an agent.
- Several items selected: one dashed bounding box, as for clips, and no editing.

**Keyboard & accessibility**
- The hidden input is a real `textarea` named for the item ("Text of How I edit") with `aria-multiline`, so a screen reader reads and edits the words through it.
- The box and its handles are reached and nudged from the keyboard as a clip's are; Alt with Left or Right changes the wrap width.
- The caret blinks at the system's rate only while you edit and is steady under reduced motion. Nothing in the Preview animates during playback, and nothing plays while you edit.
- The In use badge can take focus, and its tooltip says who holds the item.

**Command mapping**
- **Typing:** one `gesture` transaction for the whole editing session. Each change sends `text.set_content{item, runs}` with `_meta.replace`, and the frame redraws. Stopping commits it as one undo step, "Edit text". Once the item has run overrides, the edit is applied inside the runs and sent as `runs`, never as plain `text`, so the overrides survive.
- **Keeping the session alive:** a gesture is cancelled after 30 s without an update, so the overlay sends its last update again while you pause. It commits before a save, when the window loses focus and when playback starts.
- **Caret and selection:** `text.layout{item}` after each update, at most once per frame. The last layout stays on screen until the next one arrives.
- **Handles:** corners send `item.set_props` (`transform.scale`); the side bars and the top and bottom bars send `text.set_box{item, box:{width, height}}` with **both** sides, because a side left out becomes automatic; rotate and move send `item.set_props`, as for clips. Each drag is one `gesture`, so one undo step.
- **Edit text, Copy style, Paste style:** the text item's context menu (WP-2H.12), in the Preview and on the timeline.

**Do**
- Place the caret from the layout's glyph boxes; it must match the drawn glyph within 1 px at 100% zoom.
- Keep the words the engine's: the overlay never draws its own copy of the text.
- Show who holds an item before someone tries to edit it.

**Don't**
- Don't let typing reach the timeline's shortcuts (Space, S, Delete) while editing.
- Don't change an item's words under someone's caret, whoever asks.
- Don't use agent blue for your own editing, or marigold for an agent's.

**Preview**
The frames draw the words with HTML text as a stand-in for the engine's pixels; the caret, selection and underline are placed inline instead of from a layout.
