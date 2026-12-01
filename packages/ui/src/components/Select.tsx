// SPDX-License-Identifier: GPL-3.0-or-later
// A choice of one value from a short list, drawn by the design system instead of the browser's
// `<select>`: a trigger that shows the current value, and a menu of the options with the current
// one ticked. Built on the Radix dropdown the library's Menu uses, so it opens in a detached
// panel's own window (`PortalContainerProvider`), traps and restores focus, and supports arrows,
// Home/End and typing a letter to jump. Options can sit under headings (`groups`), as the
// browser's `<optgroup>`.
import * as RadixDropdownMenu from "@radix-ui/react-dropdown-menu";
import { Fragment, type Ref, useEffect, useId, useRef, useState } from "react";
import { Icon } from "../icons/index.ts";
import { cx } from "./cx.ts";
import { usePortalContainer } from "./PortalContainer.ts";
import { Tooltip } from "./Tooltip.tsx";

export interface SelectOption<V extends string = string> {
  readonly value: V;
  /** What the option is called, in sentence case ("No role", "Voice"). */
  readonly label: string;
  readonly disabled?: boolean | undefined;
}

/** Options under a heading in the list ("Social", "Your presets"). The heading is not a choice. */
export interface SelectGroup<V extends string = string> {
  readonly label: string;
  readonly options: readonly SelectOption<V>[];
}

export interface SelectProps<V extends string = string> {
  readonly value: V;
  /** The options, in order. With `groups`, these come first, under no heading. */
  readonly options?: readonly SelectOption<V>[] | undefined;
  /** Options under headings, after `options`. */
  readonly groups?: readonly SelectGroup<V>[] | undefined;
  /** Called with the chosen value; choosing the current one again calls nothing. */
  readonly onValueChange: (value: V) => void;
  /** Names the choice ("A1 role"). The trigger is announced as the name, then the value. */
  readonly "aria-label": string;
  readonly "aria-describedby"?: string | undefined;
  /** What the trigger shows while no option has the value ("Mixed", "Custom"). */
  readonly placeholder?: string | undefined;
  /** Id of the trigger, for a `<label htmlFor>`. */
  readonly id?: string | undefined;
  /** Test id of the trigger. */
  readonly "data-testid"?: string | undefined;
  /** The trigger button, to focus it. */
  readonly ref?: Ref<HTMLButtonElement> | undefined;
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
  options = [],
  groups = [],
  onValueChange,
  "aria-label": ariaLabel,
  "aria-describedby": ariaDescribedBy,
  placeholder,
  id,
  "data-testid": testId,
  ref,
  size = "md",
  disabled,
  className,
  open,
  defaultOpen,
  onOpenChange,
}: SelectProps<V>) {
  const container = usePortalContainer();
  // Open state is kept here (or by the caller, with `open`) so a click that a `<label htmlFor>`
  // passes on can open the list: Radix opens on the pointer going down on the trigger, and a
  // label's click never has one.
  const [shown, setShown] = useState(defaultOpen ?? false);
  const isOpen = open ?? shown;
  const setOpen = (next: boolean): void => {
    setShown(next);
    onOpenChange?.(next);
  };
  const pressed = useRef(false);
  // The trigger is as wide as its field, so a long name ends in an ellipsis; the tooltip then
  // gives the whole of it. A name that fits has no tooltip (an empty one draws nothing).
  const valueRef = useRef<HTMLSpanElement>(null);
  const [clipped, setClipped] = useState(false);
  const nameId = useId();
  const valueId = useId();
  const groupId = useId();
  const current =
    options.find((o) => o.value === value) ??
    groups.flatMap((g) => g.options).find((o) => o.value === value);
  const shownLabel = current?.label ?? placeholder ?? "";
  // biome-ignore lint/correctness/useExhaustiveDependencies: the label is what is measured.
  useEffect(() => {
    const node = valueRef.current;
    if (node === null) return;
    const measure = (): void => setClipped(node.scrollWidth > node.clientWidth);
    measure();
    // The element's own window (a detached panel's), as the editor's `observeSize` does.
    const Observer = node.ownerDocument.defaultView?.ResizeObserver;
    if (Observer === undefined) return;
    const observer = new Observer(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [shownLabel]);
  const type = size === "sm" ? "label" : "body";
  const placeholderShown = current === undefined && placeholder !== undefined;
  const item = (option: SelectOption<V>) => (
    <RadixDropdownMenu.RadioItem
      key={option.value}
      value={option.value}
      disabled={option.disabled}
      textValue={option.label}
      className={cx("cw-menu__item cw-menu__item--check", type)}
    >
      <span className="cw-menu__check" aria-hidden="true">
        <RadixDropdownMenu.ItemIndicator>
          <Icon name="check" size="md" />
        </RadixDropdownMenu.ItemIndicator>
      </span>
      <span className="cw-menu__label">{option.label}</span>
    </RadixDropdownMenu.RadioItem>
  );
  return (
    <RadixDropdownMenu.Root open={isOpen} onOpenChange={setOpen}>
      <RadixDropdownMenu.Trigger asChild disabled={disabled}>
        <Tooltip label={clipped ? shownLabel : ""} side="top">
          <button
            ref={ref}
            id={id}
            data-testid={testId}
            type="button"
            className={cx("cw-select", size === "sm" ? "cw-select--sm label" : "body", className)}
            aria-labelledby={`${nameId} ${valueId}`}
            aria-describedby={ariaDescribedBy}
            disabled={disabled}
            onPointerDown={() => {
              pressed.current = true;
            }}
            onClick={() => {
              // A click with no press before it came from the row's label: open the list.
              if (!pressed.current && !isOpen) setOpen(true);
              pressed.current = false;
            }}
          >
            <span id={nameId} hidden>
              {ariaLabel}
            </span>
            <span
              id={valueId}
              ref={valueRef}
              className="cw-select__value"
              data-placeholder={placeholderShown ? "true" : undefined}
            >
              {shownLabel}
            </span>
            <Icon name="chevron-down" size="sm" />
          </button>
        </Tooltip>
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
            {options.map(item)}
            {groups.map((group, index) => {
              const headingId = `${groupId}-${index}`;
              return (
                <Fragment key={headingId}>
                  {index > 0 || options.length > 0 ? (
                    <RadixDropdownMenu.Separator className="cw-menu__sep" />
                  ) : null}
                  <RadixDropdownMenu.Group aria-labelledby={headingId}>
                    <RadixDropdownMenu.Label id={headingId} className="cw-menu__heading label">
                      {group.label}
                    </RadixDropdownMenu.Label>
                    {group.options.map(item)}
                  </RadixDropdownMenu.Group>
                </Fragment>
              );
            })}
          </RadixDropdownMenu.RadioGroup>
        </RadixDropdownMenu.Content>
      </RadixDropdownMenu.Portal>
    </RadixDropdownMenu.Root>
  );
}
