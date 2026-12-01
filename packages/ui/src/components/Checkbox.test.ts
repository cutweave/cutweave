// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { createElement as h, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Checkbox, type CheckboxProps } from "./Checkbox.tsx";

afterEach(cleanup);

function Harness({
  initial = false,
  onChange,
  ...rest
}: Partial<CheckboxProps> & {
  initial?: CheckboxProps["checked"];
  onChange: (on: boolean) => void;
}) {
  const [checked, setChecked] = useState<CheckboxProps["checked"]>(initial);
  return h(Checkbox, {
    label: "Crop",
    ...rest,
    checked,
    onCheckedChange: (on: boolean) => {
      setChecked(on);
      onChange(on);
    },
  });
}

describe("Checkbox", () => {
  it("is a native checkbox named by its label, drawn by the design system", () => {
    render(h(Harness, { onChange: () => {} }));
    const box = screen.getByRole("checkbox", { name: "Crop" }) as HTMLInputElement;
    expect(box.type).toBe("checkbox");
    expect(box.checked).toBe(false);
    const root = box.closest(".cw-checkbox");
    expect(root?.tagName).toBe("LABEL");
    expect(root?.getAttribute("data-state")).toBe("unchecked");
    expect(root?.querySelector(".cw-checkbox__box svg")).toBeNull();
  });

  it("ticks once per click, on the box or on its text", async () => {
    const onChange = vi.fn();
    const user = userEvent.setup();
    render(h(Harness, { onChange }));
    await user.click(screen.getByRole("checkbox", { name: "Crop" }));
    expect(onChange).toHaveBeenCalledExactlyOnceWith(true);
    const box = screen.getByRole("checkbox", { name: "Crop" }) as HTMLInputElement;
    expect(box.checked).toBe(true);
    expect(box.closest(".cw-checkbox")?.getAttribute("data-state")).toBe("checked");
    expect(box.closest(".cw-checkbox")?.querySelector('[data-icon="check"]')).not.toBeNull();
    await user.click(screen.getByText("Crop"));
    expect(onChange).toHaveBeenLastCalledWith(false);
    expect(onChange).toHaveBeenCalledTimes(2);
  });

  it("toggles with Space from the keyboard", async () => {
    const onChange = vi.fn();
    const user = userEvent.setup();
    render(h(Harness, { onChange }));
    await user.tab();
    expect(document.activeElement).toBe(screen.getByRole("checkbox", { name: "Crop" }));
    await user.keyboard(" ");
    expect(onChange).toHaveBeenLastCalledWith(true);
    await user.keyboard(" ");
    expect(onChange).toHaveBeenLastCalledWith(false);
  });

  it("shows indeterminate as a dash, and a click ticks it", async () => {
    const onChange = vi.fn();
    const user = userEvent.setup();
    render(h(Harness, { initial: "indeterminate", onChange }));
    const box = screen.getByRole("checkbox", { name: "Crop" }) as HTMLInputElement;
    expect(box.indeterminate).toBe(true);
    const root = box.closest(".cw-checkbox");
    expect(root?.getAttribute("data-state")).toBe("indeterminate");
    expect(root?.querySelector('[data-icon="minus"]')).not.toBeNull();
    await user.click(box);
    expect(onChange).toHaveBeenCalledExactlyOnceWith(true);
    expect(box.indeterminate).toBe(false);
  });

  it("does nothing when disabled and is skipped by Tab", async () => {
    const onCheckedChange = vi.fn();
    const user = userEvent.setup();
    render(h(Checkbox, { label: "Audio", checked: false, disabled: true, onCheckedChange }));
    await user.tab();
    expect(document.activeElement).toBe(document.body);
    await user.click(screen.getByText("Audio"));
    expect(onCheckedChange).not.toHaveBeenCalled();
    const root = screen.getByRole("checkbox", { name: "Audio" }).closest(".cw-checkbox");
    expect(root?.getAttribute("data-disabled")).toBe("true");
  });

  it("takes an aria-label when it has no visible text", () => {
    render(
      h(Checkbox, {
        "aria-label": "Duck A1",
        id: "duck",
        checked: true,
        onCheckedChange: () => {},
      }),
    );
    const box = screen.getByRole("checkbox", { name: "Duck A1" });
    expect(box.id).toBe("duck");
    expect(box.closest(".cw-checkbox")?.tagName).toBe("SPAN");
  });

  it("passes axe", async () => {
    const { container } = render(
      h("div", null, [
        h(Checkbox, { key: "a", label: "Transform", checked: true, onCheckedChange: () => {} }),
        h(Checkbox, {
          key: "b",
          label: "Crop",
          checked: "indeterminate",
          onCheckedChange: () => {},
        }),
        h(Checkbox, { key: "c", "aria-label": "Flip", checked: false, onCheckedChange: () => {} }),
      ]),
    );
    const results = await axe.run(container, {
      rules: { "color-contrast": { enabled: false } },
    });
    expect(results.violations.map((v) => `${v.id}: ${v.help}`)).toEqual([]);
  });
});
