// SPDX-License-Identifier: GPL-3.0-or-later
// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { createRef, createElement as h, useState } from "react";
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

  it("lists grouped options under their headings, after the ungrouped ones", async () => {
    const onValueChange = vi.fn();
    const user = userEvent.setup();
    render(
      h(Select, {
        value: "",
        "aria-label": "Preset",
        options: [{ value: "", label: "The last one used" }],
        groups: [
          { label: "Social", options: [{ value: "tiktok", label: "TikTok" }] },
          {
            label: "General",
            options: [
              { value: "h264", label: "H.264 1080p" },
              { value: "gif", label: "GIF (not in this build)", disabled: true },
            ],
          },
        ],
        onValueChange,
      }),
    );
    await user.click(screen.getByRole("button", { name: "Preset The last one used" }));
    const social = screen.getByRole("group", { name: "Social" });
    expect(social.querySelectorAll('[role="menuitemradio"]')).toHaveLength(1);
    const general = screen.getByRole("group", { name: "General" });
    const items = [...general.querySelectorAll('[role="menuitemradio"]')];
    expect(items.map((i) => i.textContent)).toEqual(["H.264 1080p", "GIF (not in this build)"]);
    expect(screen.getAllByRole("separator")).toHaveLength(2);
    await user.click(screen.getByRole("menuitemradio", { name: "H.264 1080p" }));
    expect(onValueChange).toHaveBeenCalledExactlyOnceWith("h264");
  });

  it("shows the placeholder while no option has the value, and ticks nothing", async () => {
    const user = userEvent.setup();
    render(
      h(Select, {
        value: "__mixed",
        placeholder: "Mixed",
        options: ROLES,
        "aria-label": "A1 role",
        onValueChange: () => {},
      }),
    );
    const trigger = screen.getByRole("button", { name: "A1 role Mixed" });
    expect(trigger.querySelector(".cw-select__value")?.getAttribute("data-placeholder")).toBe(
      "true",
    );
    await user.click(trigger);
    for (const item of screen.getAllByRole("menuitemradio"))
      expect(item.getAttribute("aria-checked")).toBe("false");
  });

  it("opens from a click on its row's label, as a native select would focus", async () => {
    const user = userEvent.setup();
    render(
      h(
        "div",
        null,
        h("label", { htmlFor: "role" }, "Role"),
        h(Select, {
          id: "role",
          value: "voice",
          options: ROLES,
          "aria-label": "A1 role",
          onValueChange: () => {},
        }),
      ),
    );
    await user.click(screen.getByText("Role"));
    expect(screen.getByRole("menu", { name: "A1 role" })).toBeTruthy();
  });

  it("takes an id for a label, a description and a ref to focus it", () => {
    const ref = createRef<HTMLButtonElement>();
    render(
      h(
        "div",
        null,
        h("label", { htmlFor: "role" }, "Role"),
        h(Select, {
          id: "role",
          ref,
          value: "voice",
          options: ROLES,
          "aria-label": "A1 role",
          "aria-describedby": "role-help",
          onValueChange: () => {},
        }),
        h("p", { id: "role-help" }, "Ducks under the voice."),
      ),
    );
    const trigger = screen.getByRole("button", { name: "A1 role Voice" });
    expect(trigger.id).toBe("role");
    expect(trigger.getAttribute("aria-describedby")).toBe("role-help");
    expect(ref.current).toBe(trigger);
    ref.current?.focus();
    expect(document.activeElement).toBe(trigger);
  });

  it("passes data-testid to the trigger", () => {
    render(
      h(Select, {
        value: "a",
        options: [{ value: "a", label: "A" }],
        "aria-label": "Pick",
        "data-testid": "pick",
        onValueChange: () => {},
      }),
    );
    expect(screen.getByRole("button", { name: "Pick A" }).getAttribute("data-testid")).toBe("pick");
  });
});
