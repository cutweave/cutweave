// SPDX-License-Identifier: GPL-3.0-or-later
// A fader or pan control of the mixer (WP-2E.05): a track you drag along, with the keys of a
// slider. It does not know decibels: it works in positions 0..1 and says them back in text the
// caller made, so one control serves a level, a pan and the master. While it is dragged it shows
// where the pointer is (the document answers a frame later); the drag itself, one undo step and
// nothing if it ends where it began, is the caller's (`audioEdits.ts`). Double-click puts it back
// to its default, and Esc during a drag rolls it back.
import {
  type CSSProperties,
  type KeyboardEvent,
  type RefCallback,
  useCallback,
  useRef,
  useState,
} from "react";
import { usePointerDrag } from "./usePointerDrag.ts";

export interface FaderDrag {
  /** The pointer is at `position` (0..1). */
  set(position: number): void;
  end(commit: boolean): void;
}

export interface FaderProps {
  readonly label: string;
  /** Where it sits now, 0..1. */
  readonly position: number;
  /** What it says in words (`-6.0 dB`). */
  readonly valueText: string;
  readonly orientation: "vertical" | "horizontal";
  readonly disabled?: boolean;
  /** A drag began: returns where it reports to, or null when it may not start. */
  readonly begin: () => FaderDrag | null;
  /** A key moved it to `position`. */
  readonly step: (position: number) => void;
  /** A double-click, or Home. */
  readonly reset: () => void;
  /** One key press, in positions (Shift takes five). */
  readonly keyStep?: number;
  /** Makes the fader a context-menu surface (`useContextMenu`). */
  readonly menuRef?: RefCallback<HTMLDivElement>;
}

const clamp01 = (v: number): number => Math.min(1, Math.max(0, v));

export function Fader({
  label,
  position,
  valueText,
  orientation,
  disabled,
  begin,
  step,
  reset,
  keyStep = 0.01,
  menuRef,
}: FaderProps) {
  const track = useRef<HTMLDivElement | null>(null);
  const both = useCallback(
    (element: HTMLDivElement | null) => {
      track.current = element;
      return menuRef?.(element);
    },
    [menuRef],
  );
  const [dragging, setDragging] = useState<number | null>(null);
  const drag = usePointerDrag();
  const shown = dragging ?? position;
  const vertical = orientation === "vertical";
  const props = drag(() => {
    if (disabled) return null;
    const sink = begin();
    if (sink === null) return null;
    const box = track.current?.getBoundingClientRect();
    const length = (vertical ? box?.height : box?.width) || 1;
    const from = position;
    setDragging(from);
    return {
      move: (dx, dy) => {
        // Up (or right) raises it; the track's whole length is the whole travel.
        const to = clamp01(from + (vertical ? -dy : dx) / length);
        setDragging(to);
        sink.set(to);
      },
      end: (commit) => {
        setDragging(null);
        sink.end(commit);
      },
    };
  });
  const onKeyDown = (e: KeyboardEvent<Element>): void => {
    if (props.onKeyDown(e) || disabled) return;
    const unit = e.shiftKey ? keyStep * 5 : keyStep;
    if (e.key === "ArrowUp" || e.key === "ArrowRight") step(clamp01(position + unit));
    else if (e.key === "ArrowDown" || e.key === "ArrowLeft") step(clamp01(position - unit));
    else if (e.key === "Home") reset();
    else return;
    e.preventDefault();
  };
  const style = { "--at": `${shown * 100}%` } as CSSProperties;
  return (
    <div
      className="cw-fader"
      data-orientation={orientation}
      ref={both}
      style={style}
      role="slider"
      tabIndex={disabled ? -1 : 0}
      aria-label={label}
      aria-orientation={orientation}
      aria-disabled={disabled || undefined}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(shown * 100)}
      aria-valuetext={valueText}
      {...props}
      onKeyDown={onKeyDown}
      onDoubleClick={(e) => {
        e.preventDefault();
        if (!disabled) reset();
      }}
    >
      <span className="cw-fader__rail" aria-hidden="true" />
      <span className="cw-fader__thumb" aria-hidden="true" />
    </div>
  );
}
