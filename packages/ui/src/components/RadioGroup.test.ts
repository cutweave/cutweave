// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { createElement as h, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Radio, RadioGroup } from "./RadioGroup.tsx";

afterEach(cleanup);

const MODES = [
  { value: "keep", label: "Keep the clip's length" },
  { value: "fit", label: "Fit to the new media" },
  { value: "in", label: "Keep the source in point", disabled: true },
  { value: "out", label: "Keep the source out point" },
];

function Harness({
  initial = null,
  onValueChange,
}: {
  initial?: string | null;
  onValueChange: (v: string) => void;
}) {
  const [value, setValue] = useState<string | null>(initial);
  return h(RadioGroup, {
    "aria-label": "Length",
    value,
    onValueChange: (v: string) => {
      setValue(v);
      onValueChange(v);
    },
    children: MODES.map((m) =>
      h(Radio, { key: m.value, value: m.value, disabled: m.disabled }, h("span", null, m.label)),
    ),
  });
}

const radio = (name: string) => screen.getByRole("radio", { name }) as HTMLInputElement;

describe("RadioGroup", () => {
  it("is a named radiogroup of native radios sharing one name", () => {
    render(h(Harness, { initial: "fit", onValueChange: () => {} }));
    const group = screen.getByRole("radiogroup", { name: "Length" });
    const radios = [...group.querySelectorAll<HTMLInputElement>('input[type="radio"]')];
    expect(radios).toHaveLength(4);
    expect(new Set(radios.map((r) => r.name)).size).toBe(1);
    expect(radio("Fit to the new media").checked).toBe(true);
    expect(radio("Keep the clip's length").checked).toBe(false);
    expect(radio("Fit to the new media").closest(".cw-radio")?.getAttribute("data-state")).toBe(
      "checked",
    );
  });

  it("chooses once per click, on the dot or on the row's text", async () => {
    const onValueChange = vi.fn();
    const user = userEvent.setup();
    render(h(Harness, { onValueChange }));
    await user.click(radio("Keep the clip's length"));
    expect(onValueChange).toHaveBeenCalledExactlyOnceWith("keep");
    await user.click(screen.getByText("Fit to the new media"));
    expect(onValueChange).toHaveBeenLastCalledWith("fit");
    expect(radio("Fit to the new media").checked).toBe(true);
    expect(radio("Keep the clip's length").checked).toBe(false);
    // Choosing the current one again changes nothing.
    await user.click(screen.getByText("Fit to the new media"));
    expect(onValueChange).toHaveBeenCalledTimes(2);
  });

  it("moves and chooses with the arrow keys, skipping a disabled radio", async () => {
    const onValueChange = vi.fn();
    const user = userEvent.setup();
    render(h(Harness, { initial: "fit", onValueChange }));
    await user.tab();
    expect(document.activeElement).toBe(radio("Fit to the new media"));
    await user.keyboard("{ArrowDown}");
    expect(onValueChange).toHaveBeenLastCalledWith("out");
    expect(document.activeElement).toBe(radio("Keep the source out point"));
  });

  it("does not choose a disabled radio", async () => {
    const onValueChange = vi.fn();
    const user = userEvent.setup();
    render(h(Harness, { onValueChange }));
    await user.click(screen.getByText("Keep the source in point"));
    expect(onValueChange).not.toHaveBeenCalled();
    expect(radio("Keep the source in point").disabled).toBe(true);
    const row = radio("Keep the source in point").closest(".cw-radio");
    expect(row?.getAttribute("data-disabled")).toBe("true");
  });

  it("a bare radio is named by its aria-label and drawn by its content", async () => {
    const onValueChange = vi.fn();
    const user = userEvent.setup();
    const chip = h("span", { className: "chip" });
    render(
      h(RadioGroup, {
        "aria-label": "Colour",
        value: "red",
        onValueChange,
        children: [
          h(Radio, { key: "red", value: "red", bare: true, "aria-label": "Red" }, chip),
          h(Radio, { key: "blue", value: "blue", bare: true, "aria-label": "Blue" }, chip),
        ],
      }),
    );
    const blue = radio("Blue");
    expect(blue.closest(".cw-radio")?.querySelector(".cw-radio__dot")).toBeNull();
    expect(blue.nextElementSibling?.className).toBe("chip");
    await user.click(blue);
    expect(onValueChange).toHaveBeenCalledExactlyOnceWith("blue");
  });

  it("passes axe", async () => {
    const { container } = render(h(Harness, { initial: "keep", onValueChange: () => {} }));
    const results = await axe.run(container, {
      rules: { "color-contrast": { enabled: false } },
    });
    expect(results.violations.map((v) => `${v.id}: ${v.help}`)).toEqual([]);
  });
});
