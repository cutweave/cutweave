// SPDX-License-Identifier: GPL-3.0-or-later
import { forwardRef, type InputHTMLAttributes, useId } from "react";
import { cx } from "./cx.ts";

export interface TextFieldProps
  extends Omit<InputHTMLAttributes<HTMLInputElement>, "value" | "onChange" | "size"> {
  value: string;
  /** Every keystroke. The host decides when a value is committed (Enter or blur). */
  onChange: (value: string) => void;
  /** Names the field when no `<label htmlFor>` does. */
  "aria-label"?: string | undefined;
  /** The text is not valid (a timecode that does not parse): red edge, `aria-invalid`. */
  invalid?: boolean | undefined;
  /** Timecodes and other numbers: mono, tabular digits, right-aligned. */
  numeric?: boolean | undefined;
  /**
   * A unit shown inside the field after the value ("GB", "ms"), so a column of fields keeps one
   * width; it is part of the field's description. `className` then styles the field's frame.
   */
  unit?: string | undefined;
}

/**
 * Single-line text input on `surface-2`, `control-sm` tall, with the marigold edge while
 * focused. A mixed selection shows an empty field with a placeholder ("Mixed").
 */
export const TextField = forwardRef<HTMLInputElement, TextFieldProps>(function TextField(
  { value, onChange, invalid, numeric, unit, className, type = "text", ...rest },
  ref,
) {
  const unitId = useId();
  const textClass = numeric ? "numeric cw-field--numeric" : "body";
  if (unit === undefined || unit === "") {
    return (
      <input
        ref={ref}
        type={type}
        value={value}
        spellCheck={false}
        autoComplete="off"
        aria-invalid={invalid ? "true" : undefined}
        className={cx("cw-field", textClass, className)}
        onChange={(event) => onChange(event.target.value)}
        {...rest}
      />
    );
  }
  const describedBy = [rest["aria-describedby"], unitId].filter(Boolean).join(" ");
  return (
    <span
      className={cx("cw-field cw-field--unit", className)}
      data-invalid={invalid ? "true" : undefined}
      data-disabled={rest.disabled ? "true" : undefined}
      data-readonly={rest.readOnly ? "true" : undefined}
    >
      <input
        ref={ref}
        type={type}
        value={value}
        spellCheck={false}
        autoComplete="off"
        aria-invalid={invalid ? "true" : undefined}
        className={cx("cw-field__input", textClass)}
        onChange={(event) => onChange(event.target.value)}
        {...rest}
        aria-describedby={describedBy}
      />
      <span id={unitId} className="cw-field__unit caption">
        {unit}
      </span>
    </span>
  );
});
