// SPDX-License-Identifier: GPL-3.0-or-later
// A pointer drag on one element, for the audio controls (WP-2E.05): the element takes the pointer
// when pressed (so the drag follows it out of the element, and out of the window a panel was
// detached into), reports how far it has moved from where it was pressed, and ends on release
// (commit) or on Esc, a cancelled pointer or a lost capture (rolled back). The engine work behind
// it is a `ValueDrag`, which opens nothing for a press that never moved.
import { type KeyboardEvent, type PointerEvent, useCallback, useEffect, useRef } from "react";

/** What a drag does; `begin` is called on the press and returns the move and the end. */
export interface DragHandlers {
  /** The pointer is `dx`, `dy` CSS pixels from where it was pressed. */
  move(dx: number, dy: number, event: PointerEvent): void;
  /** The drag is over; `commit` false rolls it back. */
  end(commit: boolean): void;
}

interface Active {
  readonly id: number;
  readonly x: number;
  readonly y: number;
  readonly handlers: DragHandlers;
}

export interface PointerDragProps {
  onPointerDown(event: PointerEvent<Element>): void;
  onPointerMove(event: PointerEvent<Element>): void;
  onPointerUp(event: PointerEvent<Element>): void;
  onPointerCancel(event: PointerEvent<Element>): void;
  onLostPointerCapture(event: PointerEvent<Element>): void;
  onKeyDown(event: KeyboardEvent<Element>): boolean;
}

/**
 * Props that make an element draggable: `begin` runs on a primary-button press. `onKeyDown`
 * returns true when it took the key (Esc while a drag is open), so a caller's own keys can go on
 * from there.
 */
export function usePointerDrag(): (begin: () => DragHandlers | null) => PointerDragProps {
  const active = useRef<Active | null>(null);
  const finish = useCallback((commit: boolean): void => {
    const drag = active.current;
    active.current = null;
    drag?.handlers.end(commit);
  }, []);
  // A drag still open when the element goes (the panel closed, the clip deleted) rolls back.
  useEffect(() => () => finish(false), [finish]);
  return useCallback(
    (begin) => ({
      onPointerDown(event) {
        if (event.button !== 0 || active.current !== null) return;
        const handlers = begin();
        if (handlers === null) return;
        event.preventDefault();
        event.stopPropagation();
        try {
          event.currentTarget.setPointerCapture(event.pointerId);
        } catch {
          // A pointer the browser no longer has: the drag still follows moves over the element.
        }
        (event.currentTarget as HTMLElement | SVGElement).focus?.();
        active.current = { id: event.pointerId, x: event.clientX, y: event.clientY, handlers };
      },
      onPointerMove(event) {
        const drag = active.current;
        if (drag === null || drag.id !== event.pointerId) return;
        drag.handlers.move(event.clientX - drag.x, event.clientY - drag.y, event);
      },
      onPointerUp(event) {
        if (active.current?.id === event.pointerId) finish(true);
      },
      onPointerCancel(event) {
        if (active.current?.id === event.pointerId) finish(false);
      },
      onLostPointerCapture(event) {
        // After a release the drag is already over; this is the capture taken away mid-drag.
        if (active.current?.id === event.pointerId) finish(false);
      },
      onKeyDown(event) {
        if (event.key !== "Escape" || active.current === null) return false;
        event.stopPropagation();
        finish(false);
        return true;
      },
    }),
    [finish],
  );
}
