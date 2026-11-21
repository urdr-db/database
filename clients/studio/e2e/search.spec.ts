// The search in the title bar, Studio's command palette, and Studio's own
// right-click menu where nothing under the pointer has a menu of its own.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";

async function login(page: Page) {
  await page.goto("./");
  await page.evaluate(() => localStorage.removeItem("urdr-studio.tabs"));
  await page.reload();
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
}

const search = (page: Page) => page.getByRole("combobox", { name: "Search Studio" });
const results = (page: Page) => page.getByRole("listbox", { name: "Search results" });
const menu = (page: Page) => page.getByRole("menu");

test("Ctrl+K finds commands, guide pages, collections and documents", async ({ page }) => {
  const setup = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  await setup.createDatabase("larder");
  await setup.createCollection("larder", "jams");
  await setup.storeDocument("larder", "jams/plum.xml", "<jam>plum</jam>");
  await setup.storeDocument("larder", "jams/quince.xml", "<jam>quince</jam>");
  await setup.close();

  await login(page);
  await expect(page.getByRole("heading", { level: 1 })).toContainText("admin");
  await page.keyboard.press("ControlOrMeta+k");
  await expect(search(page)).toBeFocused();
  await expect(results(page)).toBeVisible();

  // A command.
  await page.keyboard.type("go to logs");
  await expect(results(page).getByRole("option").first()).toHaveText("Go to Logs");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "Logs" })).toBeVisible();
  await expect(results(page)).toHaveCount(0);

  // A guide page.
  await search(page).click();
  await page.keyboard.type("full-text");
  await results(page).getByRole("option", { name: "Full-text search" }).click();
  await expect(page.locator("article.guide-text").getByRole("heading", { level: 1 })).toHaveText("Full-text search");

  // A collection found by its name, then a document by its path.
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type("jams");
  await results(page).getByRole("option", { name: /larder\/jams/ }).click();
  await expect(page.getByRole("row", { name: /plum\.xml/ })).toBeVisible();

  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type("larder/jams/qu");
  await expect(results(page).getByRole("option")).toHaveText([/larder\/jams\/quince\.xml/]);
  await page.keyboard.press("Enter");
  await expect(page.getByRole("region", { name: "Preview" })).toContainText("quince");

  // Escape leaves the search.
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.press("Escape");
  await expect(results(page)).toHaveCount(0);
  await expect(search(page)).not.toBeFocused();
});

test("a right-click anywhere opens Studio's menu", async ({ page }) => {
  await login(page);
  // Empty space: the page's actions, then the browser's menu.
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Logs", exact: true }).click();
  await page.getByRole("region", { name: "Logs" }).click({ button: "right", position: { x: 400, y: 500 } });
  await expect(menu(page).getByRole("menuitem")).toHaveText([/^Search Studio/, "New query", /^Open browser menu/]);
  await menu(page).getByRole("menuitem", { name: /^Search Studio/ }).click();
  await expect(search(page)).toBeFocused();
  await page.keyboard.press("Escape");

  // A field: the text actions, which act on the field.
  await search(page).fill("plum jam");
  await search(page).click({ button: "right" });
  await expect(menu(page).getByRole("menuitem")).toHaveText([/^Cut/, /^Copy/, /^Paste/, /^Select all/, /^Search Studio/, "New query", /^Open browser menu/]);
  await expect(menu(page).getByRole("menuitem", { name: /^Copy/ })).toHaveAttribute("aria-disabled", "true");
  await menu(page).getByRole("menuitem", { name: /^Select all/ }).click();
  await expect(search(page)).toBeFocused();
  expect(await search(page).evaluate((i: HTMLInputElement) => [i.selectionStart, i.selectionEnd])).toEqual([0, 8]);
  await search(page).click({ button: "right" });
  await expect(menu(page).getByRole("menuitem", { name: /^Copy/ })).not.toHaveAttribute("aria-disabled", "true");
});
