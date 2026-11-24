// Studio's own controls, driven the way a user drives them.
import type { Locator, Page } from "@playwright/test";

/** Opens a Studio drop-down and picks the option named `name`. */
export async function choose(select: Locator, name: string): Promise<void> {
  await select.click();
  await select.page().getByRole("listbox").getByRole("option", { name, exact: true }).click();
}

/** Opens a new tab with the tab bar's + menu, of `kind` (XQuery, XPath or
 * XSLT stylesheet), as a user does. */
export async function newTab(page: Page, kind = "XQuery"): Promise<void> {
  await page.locator(".page:not([hidden])").getByRole("button", { name: "New tab" }).click();
  await page.getByRole("menu", { name: "New tab" }).getByRole("menuitem", { name: kind, exact: true }).click();
}

/** Opens a new tab with the tab bar's + and makes it a stylesheet with
 * the status line's language picker, as a user does. */
export async function newStylesheetTab(page: Page): Promise<void> {
  await newTab(page);
  await choose(page.locator(".statusline").getByRole("combobox", { name: "Language" }), "XSLT 3.0");
}
