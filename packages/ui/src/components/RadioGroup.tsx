// SPDX-License-Identifier: GPL-3.0-or-later
// A choice of one from a list that stays on screen (where a clip goes, which media replaces it, a
// marker's colour), drawn by the design system instead of the browser's radio buttons. Each Radio
// is a real `<input type="radio">` lying invisibly over a token-drawn dot, all sharing one name,
// so Tab reaches the chosen one, the arrows move and choose, and a click on the row's text
// chooses, exactly as the platform's own. Chosen is a `marigold` dot with an `on-marigold`
// centre, the language of Checkbox. A short list of words on one line is a SegmentedControl, and a
// long one behind a trigger is a Select.
import {
  type CSSProperties,
  createContext,
  type ReactNode,
  useContext,
  useId,
  useMemo,
} from "react";
import { cx } from "./cx.ts";

interface RadioContextValue {
  readonly name: string;
  readonly value: string | null;
  readonly onValueChange: (value: string) => void;
  readonly disabled: boolean;
}

const RadioContext = createContext<RadioContextValue | null>(null);

export interface RadioGroupProps<V extends string = string> {
  /** The chosen value; `null` while nothing is chosen yet. */
  value: V | null;
  /** Called once with the newly chosen value; choosing the current one again calls nothing. */
  onValueChange: (value: V) => void;
  /** Names the group when no visible heading does (`aria-labelledby`). */
  "aria-label"?: string | undefined;
  "aria-labelledby"?: string | undefined;
  /** Every radio is disabled. */
  disabled?: boolean | undefined;
  /** The radios' shared `name`; a unique one by default. */
  name?: string | undefined;
  className?: string | undefined;
  /** The {@link Radio}s, in order. */
  children: ReactNode;
}

/** A `radiogroup` of {@link Radio}s. */
export function RadioGroup<V extends string = string>({
  value,
  onValueChange,
  "aria-label": ariaLabel,
  "aria-labelledby": ariaLabelledBy,
  disabled = false,
  name,
  className,
  children,
}: RadioGroupProps<V>) {
  const fallback = useId();
  const context = useMemo<RadioContextValue>(
    () => ({
      name: name ?? fallback,
      value,
      onValueChange: (next) => {
        if (next !== value) onValueChange(next as V);
      },
      disabled,
    }),
    [name, fallback, value, onValueChange, disabled],
  );
  return (
    <RadioContext.Provider value={context}>
      <div
        role="radiogroup"
        aria-label={ariaLabel}
        aria-labelledby={ariaLabelledBy}
        aria-disabled={disabled ? "true" : undefined}
        className={cx("cw-radiogroup", className)}
      >
        {children}
      </div>
    </RadioContext.Provider>
  );
}

export interface RadioProps {
  value: string;
  /** What the row shows after the dot (an icon and a name); a click on it chooses the radio. */
  children?: ReactNode;
  disabled?: boolean | undefined;
  /** Names the radio when its content has no text (a colour swatch). */
  "aria-label"?: string | undefined;
  /** A hint on hover, such as why the row cannot be chosen. */
  title?: string | undefined;
  /**
   * Drawn by its content alone, without the dot: a swatch whose look says chosen through
   * `[data-state="checked"]` on the row, or `.cw-radio__input:checked + …` on the first child.
   */
  bare?: boolean | undefined;
  className?: string | undefined;
  style?: CSSProperties | undefined;
}

/** One choice of a {@link RadioGroup}: a `<label>` row of the input, the dot and the content. */
export function Radio({
  value,
  children,
  disabled,
  "aria-label": ariaLabel,
  title,
  bare,
  className,
  style,
}: RadioProps) {
  const group = useContext(RadioContext);
  if (group === null) throw new Error("Radio outside a RadioGroup");
  const checked = group.value === value;
  const off = group.disabled || disabled === true;
  const input = (
    <input
      type="radio"
      className="cw-radio__input"
      name={group.name}
      value={value}
      checked={checked}
      disabled={off}
      aria-label={ariaLabel}
      onChange={(event) => {
        if (event.target.checked) group.onValueChange(value);
      }}
    />
  );
  return (
    // biome-ignore lint/a11y/noLabelWithoutControl: the radio input is inside it, in `input`
    <label
      className={cx("cw-radio", bare ? "cw-radio--bare" : undefined, className)}
      data-state={checked ? "checked" : "unchecked"}
      data-disabled={off ? "true" : undefined}
      title={title}
      style={style}
    >
      {bare ? (
        input
      ) : (
        <span className="cw-radio__control">
          {input}
          <span className="cw-radio__dot" aria-hidden="true" />
        </span>
      )}
      {children}
    </label>
  );
}
