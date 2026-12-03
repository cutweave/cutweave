// SPDX-License-Identifier: GPL-3.0-or-later
// Ends every gesture in progress, from outside the panel that holds it (issue #409).
//
// A drag holds the pointer: the timeline captures it on the press, so until the button comes up
// every pointer event goes to the timeline's canvas, wherever the pointer is. Asked to close the
// window (or to quit) mid-drag, the editor showed "Save changes to …?", and the click meant for
// Discard went to the canvas instead: it ended the drag, and the prompt took it for a click
// outside, which is Cancel. The quit was cancelled, nothing asked again, and the window stayed.
//
// So before the editor asks anything on its way out, it ends the gestures the way losing the
// window does: each rolls back (`edit.cancel_tx`, which is also what the engine does when a
// connection closes with a gesture open) and gives the pointer back. A panel that can hold one
// registers how to end it here.

const enders = new Set<() => void>();

/** Registers how to end this panel's gesture; returns the unregister function. */
export function onEndGestures(end: () => void): () => void {
  enders.add(end);
  return () => {
    enders.delete(end);
  };
}

/** Ends every gesture in progress: rolled back, and the pointer released. */
export function endGestures(): void {
  for (const end of [...enders]) {
    try {
      end();
    } catch {
      // One panel that cannot end its gesture must not keep the others from ending theirs.
    }
  }
}
