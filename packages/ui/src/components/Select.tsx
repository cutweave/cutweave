// SPDX-License-Identifier: GPL-3.0-or-later
// A choice of one value from a short list, drawn by the design system instead of the browser's
// `<select>`: a trigger that shows the current value, and a menu of the options with the current
// one ticked. Built on the Radix dropdown the library's Menu uses, so it opens in a detached
// panel's own window (`PortalContainerProvider`), traps and restores focus, and supports arrows,
// Home/End and typing a letter to jump.
import * as RadixDropdownMenu from "@radix-ui/react-dropdown-menu";
import { useId } from "react";
import { Icon } from "../icons/index.ts";
import { cx } from "./cx.ts";
import { usePortalContainer } from "./PortalContainer.ts";

export interface SelectOption<V extends string = string> {
  readonly value: V;
  /** What the option is called, in sentence case ("No role", "Voice"). */
  readonly label: string;
  readonly disabled?: boolean | undefined;
}

export interface SelectProps<V extends string = string> {
  readonly value: V;
  readonly options: readonly SelectOption<V>[];
  /** Called with the chosen value; choosing the current one again calls nothing. */
  readonly onValueChange: (value: V) => void;
  /** Names the choice ("A1 role"). The trigger is announced as the name, then the value. */
  readonly "aria-label": string;
  /** `sm` (`control-sm`, `label` type) in dense rows and mixer strips; `md` (`control-md`) elsewhere. */
  readonly size?: "sm" | "md" | undefined;
  readonly disabled?: boolean | undefined;
  readonly className?: string | undefined;
  /** Controlled open state; stories and tests open it with `defaultOpen`. */
  readonly open?: boolean | undefined;
  readonly defaultOpen?: boolean | undefined;
  readonly onOpenChange?: ((open: boolean) => void) | undefined;
}

export function Select<V extends string = string>({
  value,
  options,
  onValueChange,
  "aria-label": ariaLabel,
  size = "md",
  disabled,
  className,
  open,
  defaultOpen,
  onOpenChange,
}: SelectProps<V>) {
  const container = usePortalContainer();
  const nameId = useId();
  const valueId = useId();
  const current = options.find((o) => o.value === value);
  return (
    <RadixDropdownMenu.Root
      open={open}
      defaultOpen={defaultOpen}
      {...(onOpenChange ? { onOpenChange } : {})}
    >
      <RadixDropdownMenu.Trigger asChild disabled={disabled}>
        <button
          type="button"
          className={cx("cw-select", size === "sm" ? "cw-select--sm label" : "body", className)}
          aria-labelledby={`${nameId} ${valueId}`}
          disabled={disabled}
        >
          <span id={nameId} hidden>
            {ariaLabel}
          </span>
          <span id={valueId} className="cw-select__value">
            {current?.label ?? ""}
          </span>
          <Icon name="chevron-down" size="sm" />
        </button>
      </RadixDropdownMenu.Trigger>
      <RadixDropdownMenu.Portal container={container ?? undefined}>
        <RadixDropdownMenu.Content
          aria-label={ariaLabel}
          aria-labelledby={undefined}
          className="cw-menu cw-select__menu"
          align="start"
          sideOffset={4}
          collisionPadding={8}
          loop
        >
          <RadixDropdownMenu.RadioGroup
            value={value}
            onValueChange={(next) => {
              if (next !== value) onValueChange(next as V);
            }}
          >
            {options.map((option) => (
              <RadixDropdownMenu.RadioItem
                key={option.value}
                value={option.value}
                disabled={option.disabled}
                textValue={option.label}
                className={cx(
                  "cw-menu__item cw-menu__item--check",
                  size === "sm" ? "label" : "body",
                )}
              >
                <span className="cw-menu__check" aria-hidden="true">
                  <RadixDropdownMenu.ItemIndicator>
                    <Icon name="check" size="md" />
                  </RadixDropdownMenu.ItemIndicator>
                </span>
                <span className="cw-menu__label">{option.label}</span>
              </RadixDropdownMenu.RadioItem>
            ))}
          </RadixDropdownMenu.RadioGroup>
        </RadixDropdownMenu.Content>
      </RadixDropdownMenu.Portal>
    </RadixDropdownMenu.Root>
  );
}
