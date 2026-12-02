// SPDX-License-Identifier: GPL-3.0-or-later
// The window-close guard (WP-1M.07): closing the editor window (or quitting) with unsaved
// changes asks the editor first. The editor reports its dirty flag (`window:setDirty`); while it
// is set, main holds the first close, tells the editor (`window:closeRequested`) and closes only
// once the editor answers `window:confirmClose` (saved, or the person chose to discard).
// A renderer that is gone or hung cannot answer, so it never holds the window.
//
// The editor always answers (issue #367): `window:cancelClose` carries the reason when it did not
// settle them, so a close this guard holds cannot end in silence. A refusal means the window stays
// open — the guard is unchanged by it, and the editor has told the person why. With no engine to
// save or discard anything the editor says so and closes on the person's word, so that state ends
// in `window:confirmClose` like any other settled close and this guard needs to know nothing about
// the engine.

export class CloseGuard {
  #dirty = false;
  #confirmed = false;
  #released = false;

  /** Whether the editor last reported unsaved changes. */
  get dirty(): boolean {
    return this.#dirty;
  }

  setDirty(dirty: boolean): void {
    this.#dirty = dirty;
    // New unsaved work after a confirmation (a window that stayed open) asks again.
    if (dirty) this.#confirmed = false;
  }

  /** The editor settled its unsaved changes: the next close goes through. */
  confirm(): void {
    this.#confirmed = true;
  }

  /** A new window starts clean. */
  reset(): void {
    this.#dirty = false;
    this.#confirmed = false;
    // `#released` is deliberately not cleared: a quit that is past its point of no return stays
    // past it, whatever window state follows.
  }

  /**
   * Quitting has passed its point of no return (issue #343): the engine is on its way out and
   * the windows are closing. The guard holds nothing from here, because an answer is no longer
   * possible: settling unsaved changes means a `project.close` on the engine, and an editor
   * asked after the engine has stopped waits for an answer that never comes — the window stays
   * open, the quit stays cancelled, and the app hangs until something kills it. Whether the
   * editor's dirty flag arrives before or after this moment is a race the editor cannot win
   * (the engine announces it from its autosave poll), so the decision is taken once, while
   * there is still an engine to settle against, and never revisited.
   */
  releaseForQuit(): void {
    this.#released = true;
  }

  /**
   * Whether a close request must wait for the editor's answer. `rendererAlive` is false for a
   * crashed or destroyed renderer.
   */
  holds(rendererAlive: boolean): boolean {
    return this.#dirty && !this.#confirmed && rendererAlive && !this.#released;
  }
}
