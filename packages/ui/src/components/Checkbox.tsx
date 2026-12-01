// SPDX-License-Identifier: GPL-3.0-or-later
// A box that is ticked or not, drawn by the design system instead of the browser's checkbox. A
// real `<input type="checkbox">` lies invisibly over the token-drawn box, so Space, Tab, a click
// on the label and screen readers behave as the platform's own, with no dependency. Ticked is a
// `marigold` box with an `on-marigold` tick; indeterminate (part of a selection) the same box with
// a dash. A Checkbox picks things to act on (which groups to paste); a setting that takes effect
// at once is a Switch.
import { type ReactNode, useLayoutEffect, useRef } from "react";
import { Icon } from "../icons/index.ts";
import { cx } from "./cx.ts";

export interface CheckboxProps {
  /** Ticked, not ticked, or `"indeterminate"` (part of a selection); a click then ticks it. */
  checked: boolean | "indeterminate";
  /** The new state after a click, Space or a click on the label. */
  onCheckedChange: (checked: boolean) => void;
  /** Visible text beside the box, inside the same `<label>`, so a click on it toggles too. */
  label?: ReactNode;
  disabled?: boolean | undefined;
  /** Id of the input, for a `<label htmlFor>` elsewhere. */
  id?: string | undefined;
  /** Names the box when there is no visible `label`, `<label htmlFor>` or `aria-labelledby`. */
  "aria-label"?: string | undefined;
  "aria-labelledby"?: string | undefined;
  "aria-describedby"?: string | undefined;
  className?: string | undefined;
}

export function Checkbox({
  checked,
  onCheckedChange,
  label,
  disabled,
  id,
  "aria-label": ariaLabel,
  "aria-labelledby": ariaLabelledBy,
  "aria-describedby": ariaDescribedBy,
  className,
}: CheckboxProps) {
  const input = useRef<HTMLInputElement>(null);
  const mixed = checked === "indeterminate";
  // `indeterminate` is a property, not an attribute; set it after every render, so the box says
  // "mixed" to a screen reader again when the host keeps the selection partial after a click.
  useLayoutEffect(() => {
    if (input.current) input.current.indeterminate = mixed;
  });
  const state = mixed ? "indeterminate" : checked ? "checked" : "unchecked";
  const box = (
    <span className="cw-checkbox__control">
      <input
        ref={input}
        type="checkbox"
        className="cw-checkbox__input"
        id={id}
        checked={checked === true}
        disabled={disabled}
        aria-label={ariaLabel}
        aria-labelledby={ariaLabelledBy}
        aria-describedby={ariaDescribedBy}
        onChange={(event) => onCheckedChange(event.target.checked)}
      />
      <span className="cw-checkbox__box" aria-hidden="true">
        {mixed ? <Icon name="minus" size="sm" /> : checked ? <Icon name="check" size="sm" /> : null}
      </span>
    </span>
  );
  const rootProps = {
    className: cx("cw-checkbox", className),
    "data-state": state,
    "data-disabled": disabled ? "true" : undefined,
  };
  if (label === undefined || label === null) return <span {...rootProps}>{box}</span>;
  return (
    // biome-ignore lint/a11y/noLabelWithoutControl: the checkbox input is inside it, in `box`
    <label {...rootProps}>
      {box}
      <span className="cw-checkbox__label body">{label}</span>
    </label>
  );
}
