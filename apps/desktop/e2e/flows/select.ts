// SPDX-License-Identifier: GPL-3.0-or-later
// The design system's Select (packages/ui `Select.tsx`), driven like a person. The app has no
// browser `<select>`: a Select's trigger is a button named by its choice and the value it shows
// ("Preset TikTok"); a click opens its list (a `menu` with the same name) in the trigger's own
// window, and a click on an option (a `menuitemradio`) chooses it and closes the list.
import type { Locator } from "@playwright/test";
import { expect } from "../fixtures.ts";

const escapeRegExp = (text: string): string => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** The trigger of the Select named `name` ("Preset", "Limit for Proxies") inside `scope`. */
export const selectTrigger = (scope: Locator, name: string): Locator =>
  scope.getByRole("button", { name: new RegExp(`^${escapeRegExp(name)} `) });

/** The open list of the Select named `name`, in the window `scope` is in. */
export const selectList = (scope: Locator, name: string): Locator =>
  scope.page().getByRole("menu", { name, exact: true });

/** Opens the Select named `name` with a click and waits for its list. */
export async function openSelect(scope: Locator, name: string): Promise<Locator> {
  await selectTrigger(scope, name).click();
  const list = selectList(scope, name);
  await expect(list).toBeVisible();
  return list;
}

/**
 * Chooses `option` of the Select named `name` as a person does: a click on the trigger, a click
 * on the option. Waits until the list has closed and the trigger shows the option.
 */
export async function chooseOption(scope: Locator, name: string, option: string): Promise<void> {
  const list = await openSelect(scope, name);
  await list.getByRole("menuitemradio", { name: option, exact: true }).click();
  await expect(list).toBeHidden();
  await expectSelected(scope, name, option);
}

/** The Select named `name` shows `value` (and is announced as "name value"). */
export async function expectSelected(
  scope: Locator,
  name: string,
  value: string,
  options?: { readonly timeout?: number },
): Promise<void> {
  await expect(scope.getByRole("button", { name: `${name} ${value}`, exact: true })).toBeVisible(
    options,
  );
}
