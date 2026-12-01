// SPDX-License-Identifier: GPL-3.0-or-later
// A fader or pan control of the mixer (WP-2E.05): a track you drag along, or a knob you turn, with
// the keys of a slider. It does not know decibels: it works in positions 0..1 and says them back in
// text the caller made, so one control serves a level, a pan and the master. While it is dragged
// it shows where the pointer is (the document answers a frame later); the drag itself, one undo
// step and nothing if it ends where it began, is the caller's (`audioEdits.ts`). Double-click puts
// it back to its default, and Esc during a drag rolls it back.
//
// The rotary form is the strip's pan knob: it turns through three quarters of a circle, centre at
// the top, and an arc from the top shows how far it is off centre. It is dragged like a desk's
// knob, up or right to turn it clockwise, a long way of the pointer for the whole turn.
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
  readonly orientation: "vertical" | "horizontal" | "rotary";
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
  /** The rotary form's two end marks, in words the caller translated (`L`, `R`). */
  readonly marks?: readonly [string, string];
  readonly className?: string;
}

const clamp01 = (v: number): number => Math.min(1, Math.max(0, v));

/** How far the pointer travels for a knob's whole turn: this many times its own height. */
const KNOB_TRAVEL = 4;
/** A knob turns this far each side of centre, in degrees. */
const KNOB_SWEEP = 135;
// The knob's drawing, in its own 36-unit box: the body's centre and radius, the hand's length and
// the arc's radius (just outside the body).
const KNOB_CX = 18;
const KNOB_CY = 16;
const KNOB_BODY = 12;
const KNOB_HAND = 9;
const KNOB_ARC = 15;

const round1 = (v: number): number => Math.round(v * 10) / 10;

/** The arc from the top of the knob to where it points, or none at the centre. */
function knobArc(position: number): string {
  const turn = (position - 0.5) * 2 * KNOB_SWEEP;
  if (Math.abs(turn) < 0.5) return "";
  const rad = (turn * Math.PI) / 180;
  const x = round1(KNOB_CX + KNOB_ARC * Math.sin(rad));
  const y = round1(KNOB_CY - KNOB_ARC * Math.cos(rad));
  const large = Math.abs(turn) > 180 ? 1 : 0;
  return `M${KNOB_CX} ${KNOB_CY - KNOB_ARC} A${KNOB_ARC} ${KNOB_ARC} 0 ${large} ${turn > 0 ? 1 : 0} ${x} ${y}`;
}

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
  marks,
  className,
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
  const rotary = orientation === "rotary";
  const props = drag(() => {
    if (disabled) return null;
    const sink = begin();
    if (sink === null) return null;
    const box = track.current?.getBoundingClientRect();
    const length = rotary
      ? (box?.height || 1) * KNOB_TRAVEL
      : (vertical ? box?.height : box?.width) || 1;
    const from = position;
    setDragging(from);
    return {
      move: (dx, dy) => {
        const along = rotary ? dx - dy : vertical ? -dy : dx;
        const to = clamp01(from + along / length);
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
  const turn = (shown - 0.5) * 2 * KNOB_SWEEP;
  return (
    <div
      className={className === undefined ? "cw-fader" : `cw-fader ${className}`}
      data-orientation={orientation}
      ref={both}
      style={style}
      role="slider"
      tabIndex={disabled ? -1 : 0}
      aria-label={label}
      aria-orientation={orientation === "rotary" ? undefined : orientation}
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
      {rotary ? (
        <>
          <svg className="cw-fader__dial" viewBox="0 0 36 36" aria-hidden="true">
            <circle className="cw-fader__body" cx={KNOB_CX} cy={KNOB_CY} r={KNOB_BODY} />
            <path className="cw-fader__arc" d={knobArc(shown)} />
            <line
              className="cw-fader__hand"
              x1={KNOB_CX}
              y1={KNOB_CY}
              x2={KNOB_CX}
              y2={KNOB_CY - KNOB_HAND}
              transform={`rotate(${round1(turn)} ${KNOB_CX} ${KNOB_CY})`}
            />
          </svg>
          {marks === undefined ? null : (
            <>
              <span className="cw-fader__mark cw-fader__mark--start caption" aria-hidden="true">
                {marks[0]}
              </span>
              <span className="cw-fader__mark cw-fader__mark--end caption" aria-hidden="true">
                {marks[1]}
              </span>
            </>
          )}
        </>
      ) : (
        <>
          <span className="cw-fader__rail" aria-hidden="true" />
          <span className="cw-fader__thumb" aria-hidden="true" />
        </>
      )}
    </div>
  );
}
