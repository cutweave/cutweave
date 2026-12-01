// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createElement as h, useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Select, type SelectOption } from "./Select.tsx";

afterEach(cleanup);

const ROLES: SelectOption[] = [
  { value: "none", label: "No role" },
  { value: "voice", label: "Voice" },
  { value: "music", label: "Music" },
  { value: "sfx", label: "Effects", disabled: true },
];

function Harness({ onValueChange }: { onValueChange: (v: string) => void }) {
  const [value, setValue] = useState("music");
  return h(Select, {
    value,
    options: ROLES,
    "aria-label": "A1 role",
    size: "sm",
    onValueChange: (v: string) => {
      setValue(v);
      onValueChange(v);
    },
  });
}

describe("Select", () => {
  it("is a button named by its label and its value", () => {
    render(h(Harness, { onValueChange: () => {} }));
    const trigger = screen.getByRole("button", { name: "A1 role Music" });
    expect(trigger.getAttribute("aria-haspopup")).toBe("menu");
    expect(trigger.className).toContain("cw-select--sm");
  });

  it("lists the options with the current one checked", async () => {
    const user = userEvent.setup();
    render(h(Harness, { onValueChange: () => {} }));
    await user.click(screen.getByRole("button", { name: /^A1 role/ }));
    const list = screen.getByRole("menu", { name: "A1 role" });
    const items = [...list.querySelectorAll('[role="menuitemradio"]')];
    expect(items.map((i) => i.textContent)).toEqual(["No role", "Voice", "Music", "Effects"]);
    expect(screen.getByRole("menuitemradio", { name: "Music" }).getAttribute("aria-checked")).toBe(
      "true",
    );
    expect(
      screen.getByRole("menuitemradio", { name: "Effects" }).getAttribute("data-disabled"),
    ).not.toBeNull();
  });

  it("chooses a value once and closes", async () => {
    const onValueChange = vi.fn();
    const user = userEvent.setup();
    render(h(Harness, { onValueChange }));
    await user.click(screen.getByRole("button", { name: /^A1 role/ }));
    await user.click(screen.getByRole("menuitemradio", { name: "Voice" }));
    expect(onValueChange).toHaveBeenCalledExactlyOnceWith("voice");
    expect(screen.queryByRole("menu")).toBeNull();
    expect(screen.getByRole("button", { name: "A1 role Voice" })).toBeTruthy();
  });

  it("calls nothing when the current value is chosen again", async () => {
    const onValueChange = vi.fn();
    const user = userEvent.setup();
    render(h(Harness, { onValueChange }));
    await user.click(screen.getByRole("button", { name: /^A1 role/ }));
    await user.click(screen.getByRole("menuitemradio", { name: "Music" }));
    expect(onValueChange).not.toHaveBeenCalled();
  });

  it("opens and chooses from the keyboard", async () => {
    const onValueChange = vi.fn();
    const user = userEvent.setup();
    render(h(Harness, { onValueChange }));
    screen.getByRole("button", { name: /^A1 role/ }).focus();
    await user.keyboard("{Enter}");
    expect(screen.getByRole("menu", { name: "A1 role" })).toBeTruthy();
    await user.keyboard("{Home}{ArrowDown}{Enter}");
    expect(onValueChange).toHaveBeenCalledExactlyOnceWith("voice");
  });

  it("does not open while disabled", async () => {
    const user = userEvent.setup();
    render(
      h(Select, {
        value: "none",
        options: ROLES,
        "aria-label": "A1 role",
        disabled: true,
        onValueChange: () => {},
      }),
    );
    const trigger = screen.getByRole("button", { name: "A1 role No role" });
    expect((trigger as HTMLButtonElement).disabled).toBe(true);
    await user.click(trigger);
    expect(screen.queryByRole("menu")).toBeNull();
  });
});
