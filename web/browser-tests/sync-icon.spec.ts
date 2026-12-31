// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The sync icon and its popover in a real page: one path through them, and, at
// a release only, what a browser alone shows. Each state, wording and decision
// is a Node test (`tests/`): add none here for one.

import { expect, test, type Page } from "@playwright/test";

import type { Failure, SyncIcons } from "../src/index.ts";
import type { MadeUpHost } from "../tests/made-up-host.ts";

/** What is here, changed as by another window. The page reads it as the popover opens. */
const set = (page: Page, facts: Partial<MadeUpHost>) => page.evaluate((facts) => void Object.assign((window as unknown as { host: MadeUpHost }).host, facts), facts);
const calls = (page: Page) => page.evaluate(() => (window as unknown as { host: MadeUpHost }).host.calls);
/** The page is told of the sign-in, or, with nothing, to draw the icon again. */
const tell = (page: Page, why?: Failure | null) =>
  page.evaluate((why) => {
    const { icons } = window as unknown as { icons: SyncIcons };
    return why === undefined ? icons.knows({}) : icons.heard(why);
  }, why);
/** Whatever was opening or closing has done so. */
const still = (page: Page) => expect(page.locator("body")).toHaveAttribute("data-moving", "0");
const dialog = (page: Page) => page.getByRole("dialog");
// What is in it, by the popover: the dialog is an element inside that, from Ionic 9.1 on.
const says = (page: Page) => page.locator("ion-popover").getByRole("paragraph");
const heard = (page: Page) => page.locator("ion-popover").getByRole("status");
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const QUESTION = "Replace the damaged copy of your notes?";

test("a change waits, and Sync now finds the copy damaged; Refresh asks before it takes a new one, and then all is synced", async ({ page }) => {
  await page.goto("/");
  await expect(button(page, "Synced")).toBeVisible();
  await set(page, { saves: ["1"] });
  await button(page, "Synced").click();
  await expect(dialog(page)).toHaveAccessibleName("1 change not synced yet");
  await still(page);
  await set(page, { damaged: true });
  await button(page, "Sync now").click();
  await expect(dialog(page)).toHaveAccessibleName("Sync needs you. 1 change not synced yet");
  await expect(says(page).first()).toHaveText(/^The copy of your notes on this device is damaged\./);
  for (const answer of ["Cancel", "Refresh"]) {
    await button(page, "Refresh").click();
    const question = page.getByRole("alertdialog", { name: QUESTION });
    await expect(question).toContainText("anything else on this device that isn’t on GitHub will no longer be in your notes. The damaged copy is kept on this device");
    await still(page);
    await question.getByRole("button", { name: answer }).click();
    await expect(question).toHaveCount(0);
    await still(page);
    if (answer === "Cancel") expect(await calls(page)).toEqual(["sync"]);
  }
  await expect(dialog(page)).toHaveAccessibleName("Synced");
  await expect(says(page).first()).toHaveText(/a new one from GitHub was put in its place\. The damaged one is kept/);
  expect(await calls(page)).toEqual(["sync", "replaceDamaged"]);
  await page.keyboard.press("Escape");
  await expect(dialog(page)).toHaveCount(0);
  await expect(button(page, "Synced")).toBeVisible();
  // While other records come to be shown, there is no icon: by the package's own styles, as this page has none for `hidden`.
  await set(page, { shown: false });
  await tell(page);
  await expect(page.locator(".gds-sync")).toBeHidden();
  // Two toolbars given the icon before either is on the page, as of two pages just made: both are drawn once they are.
  await page.evaluate(() => {
    const { host, icons } = window as unknown as { host: MadeUpHost; icons: SyncIcons };
    const toolbars = [0, 1].map(() => document.createElement("ion-toolbar"));
    for (const toolbar of toolbars) icons.addTo(toolbar);
    document.querySelector("ion-header")!.append(...toolbars);
    host.shown = true;
    icons.knows({});
  });
  await expect(button(page, "Synced")).toHaveCount(3);
});

test("by the keyboard alone, the focus is never lost", { tag: "@release" }, async ({ page }) => {
  await page.goto("/");
  await set(page, { saves: ["1"] });
  await page.keyboard.press("Tab");
  await expect(button(page, "Synced")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(dialog(page)).toHaveAccessibleName("1 change not synced yet");
  await still(page);
  // Its button is disabled while it syncs, and has the focus again.
  await page.keyboard.press("Tab");
  await expect(button(page, "Sync now")).toBeFocused();
  // Taken away under it, or the link that it then has, what there is to press has it.
  await tell(page, { kind: "sign_in_ended", why: "made up" });
  await expect(page.getByRole("link", { name: "Profile" })).toBeFocused();
  await tell(page, null);
  await expect(button(page, "Sync now")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(heard(page)).toHaveText("Synced");
  await expect(button(page, "Refresh")).toBeFocused();
  // The button gone, as what it came to be would start again unwarned, the popover has it.
  await set(page, { saves: ["2"], disagreement: "made up" });
  await page.keyboard.press("Enter");
  await expect(says(page).last()).toHaveText("To start again, close this and open it again.");
  await expect(dialog(page)).toBeFocused();
  await page.keyboard.press("Enter");
  expect(await calls(page)).toEqual(["sync", "sync"]);
  // Closed, the icon has it.
  await page.keyboard.press("Escape");
  await expect(dialog(page)).toHaveCount(0);
  await still(page);
  await expect(button(page, "Sync needs you. 1 change not synced yet")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(button(page, "Start again")).toBeVisible();
  await still(page);
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect(button(page, "Refresh")).toBeFocused();
  // So has the button once a question over it is answered.
  await set(page, { damaged: true });
  await page.keyboard.press("Enter");
  await expect(heard(page)).toHaveText(/is damaged/);
  await expect(button(page, "Refresh")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("alertdialog", { name: QUESTION })).toBeVisible();
  await still(page);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("alertdialog")).toHaveCount(0);
  await still(page);
  await expect(heard(page)).toHaveText(/^Not refreshed/);
  await expect(button(page, "Refresh")).toBeFocused();
  expect(await calls(page)).toEqual(["sync", "sync", "startAgain", "sync"]);
});

test("on a small phone, with text twice as large, all of it is on the screen, and the mark and the badge are apart", { tag: "@release" }, async ({ page }) => {
  await page.setViewportSize({ width: 320, height: 640 });
  await page.goto("/");
  await page.addStyleTag({ content: "html { font-size: 200% }" });
  await set(page, { saves: ["1"], damaged: true });
  await button(page, "Synced").click();
  await expect(button(page, "Refresh")).toBeVisible();
  await still(page);
  for (const part of [button(page, "Refresh"), says(page).first()]) {
    const box = (await part.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(320);
  }
  const [mark, badge] = [(await page.locator(".gds-sync-mark").boundingBox())!, (await page.locator(".gds-sync-badge").boundingBox())!];
  expect(mark.x + mark.width <= badge.x || mark.y >= badge.y + badge.height).toBe(true);
});
