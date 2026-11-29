// Studio's own controls (Studio 0.1.1): right-click menus that list what can
// be done, Delete through Studio's own confirmation, drop-downs by mouse and
// keyboard, popovers that close on a press outside, and panels resized by
// dragging, kept between visits.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";

async function login(page: Page) {
  await page.goto("./");
  await page.evaluate(() => {
    localStorage.removeItem("urdr-studio.tabs");
    localStorage.removeItem("urdr-studio.layout");
  });
  await page.reload();
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
}

const rail = (page: Page, name: string) => page.getByRole("navigation", { name: "Main" }).getByRole("button", { name, exact: true });
const menu = (page: Page) => page.getByRole("menu");

test("a document's right-click menu lists its actions, and Delete asks first", async ({ page }) => {
  const setup = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  await setup.createDatabase("pantry");
  await setup.createCollection("pantry", "poems");
  await setup.storeDocument("pantry", "poems/one.xml", "<poem><line>first</line></poem>");
  await setup.storeDocument("pantry", "poems/two.xml", "<poem><line>second</line></poem>");
  await setup.close();

  await login(page);
  await rail(page, "Browse").click();
  const tree = page.getByRole("tree", { name: "Databases" });
  await tree.getByRole("button", { name: "pantry" }).click({ button: "right" });
  await expect(menu(page)).toHaveAccessibleName("pantry");
  await expect(menu(page).getByRole("menuitem")).toHaveText([
    "Open",
    "Query this database",
    "Check against schema…",
    "Export to folder…",
    "New collection…",
    "Back up",
    "Compact…",
    "Add to project…",
    /^Copy path/,
    "Copy as collection()",
    /^Copy query/,
    "Drop database…",
    /^Open browser menu/,
  ]);
  await page.keyboard.press("Escape");
  await expect(menu(page)).toHaveCount(0);

  await tree.getByRole("button", { name: "pantry" }).click();
  await page.getByRole("row", { name: /poems Collection/ }).click();
  const two = page.getByRole("row", { name: /two\.xml/ });
  await two.click({ button: "right" });
  await expect(menu(page).getByRole("menuitem")).toHaveText([
    "Query this document",
    "Use as query context",
    "Bind to $doc in a new query",
    "Edit as XML",
    "Transform with XSLT",
    "Check against schema…",
    "Add to project…",
    /^Copy path/,
    "Copy as doc()",
    "Download",
    "Delete…",
    /^Open browser menu/,
  ]);

  // Delete opens Studio's confirmation; Cancel keeps the document.
  await menu(page).getByRole("menuitem", { name: "Delete…" }).click();
  const dialog = page.getByRole("dialog", { name: "Delete document" });
  await expect(dialog).toContainText("pantry/poems/two.xml");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(two).toBeVisible();
  await two.click({ button: "right" });
  await menu(page).getByRole("menuitem", { name: "Delete…" }).click();
  await page.getByRole("dialog", { name: "Delete document" }).getByRole("button", { name: "Delete" }).click();
  await expect(two).toHaveCount(0);

  // "Use as query context" sets the current tab's context.
  await page.getByRole("row", { name: /one\.xml/ }).click({ button: "right" });
  await menu(page).getByRole("menuitem", { name: "Use as query context" }).click();
  await expect(page.getByRole("button", { name: /^Context/ })).toContainText("pantry / poems/one.xml");

  // "Open browser menu" lets the next right-click through to the browser.
  await rail(page, "Browse").click();
  await page.getByRole("row", { name: /one\.xml/ }).click({ button: "right" });
  await menu(page).getByRole("menuitem", { name: /^Open browser menu/ }).click();
  await page.getByRole("row", { name: /one\.xml/ }).click({ button: "right" });
  await expect(menu(page)).toHaveCount(0);
  await page.getByRole("row", { name: /one\.xml/ }).click({ button: "right" });
  await expect(menu(page)).toBeVisible();
  await page.mouse.click(5, 5);
  await expect(menu(page)).toHaveCount(0);
});

test("the editor's menu runs, copies, edits, and leads to the path under the pointer", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  const setup = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  await setup.createDatabase("menu-shelf");
  await setup.createCollection("menu-shelf", "jars");
  await setup.storeDocument("menu-shelf", "jars/plum.xml", "<jar>plum</jar>");
  await setup.close();
  await login(page);
  await rail(page, "Query").click();
  const editor = page.getByRole("textbox", { name: "Query" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.insertText('count(collection("menu-shelf/jars")), doc("menu-shelf/jars/plum.xml")/jar/string()');

  // On plain text: the text actions, the tab's actions and editing helpers.
  await editor.click({ button: "right", position: { x: 20, y: 10 } });
  await expect(menu(page).getByRole("menuitem")).toHaveText([
    /^Cut/,
    /^Copy(?! query)/,
    /^Paste/,
    /^Select all/,
    /^Run/,
    /^Explain/,
    "Copy query",
    "Open a copy in a new tab",
    /^Comment line/,
    /^Find and replace/,
    /^Go to line/,
    /^Go to definition/,
    /^Find references/,
    "Show outline",
    /^Open browser menu/,
  ]);
  await menu(page).getByRole("menuitem", { name: "Copy query" }).click();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toContain('collection("menu-shelf/jars")');
  await editor.click({ button: "right", position: { x: 20, y: 10 } });
  await menu(page).getByRole("menuitem", { name: /^Run/ }).click();
  await expect(page.locator(".result pre")).toHaveText(["1", "plum"]);

  // On the string of doc("…"): where it leads.
  const plum = page.locator(".cm-line").getByText('"menu-shelf/jars/plum.xml"');
  await plum.click({ button: "right" });
  await menu(page).getByRole("menuitem", { name: "Use as the query's context" }).click();
  await expect(page.getByRole("button", { name: /^Context/ })).toContainText("menu-shelf / jars/plum.xml");
  await plum.click({ button: "right" });
  await menu(page).getByRole("menuitem", { name: /^Show menu-shelf\/jars\/plum\.xml in Browse/ }).click();
  await expect(page.getByRole("row", { name: /plum\.xml/ })).toBeVisible();

  // A result item has its own menu.
  await rail(page, "Query").click();
  await page.locator(".result").last().click({ button: "right" });
  await menu(page).getByRole("menuitem", { name: "Copy item" }).click();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe("plum");

  // Comment line from the menu.
  await editor.click({ button: "right", position: { x: 20, y: 10 } });
  await menu(page).getByRole("menuitem", { name: /^Comment line/ }).click();
  await expect(editor).toContainText("(:");
});

test("query tabs have a menu, and drop-downs work by keyboard", async ({ page }) => {
  await login(page);
  await rail(page, "Query").click();
  const tabs = page.getByRole("tablist", { name: "Queries" }).getByRole("tab");
  await expect(tabs).toHaveCount(1);
  await tabs.first().click({ button: "right" });
  await menu(page).getByRole("menuitem", { name: "Duplicate" }).click();
  await expect(tabs).toHaveCount(2);
  await tabs.first().click({ button: "right" });
  await menu(page).getByRole("menuitem", { name: "Close other tabs" }).click();
  await expect(tabs).toHaveCount(1);

  // The Output drop-down: arrows move, Enter picks, Escape closes.
  const output = page.getByRole("combobox", { name: "Output" });
  await expect(output).toContainText("Auto");
  await output.focus();
  await page.keyboard.press("Enter");
  const list = page.getByRole("listbox", { name: "Output" });
  await expect(list.getByRole("option", { selected: true })).toHaveText("Auto");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(list).toHaveCount(0);
  await expect(output).toContainText("JSON");
  await output.click();
  await expect(list).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(list).toHaveCount(0);
  await expect(output).toContainText("JSON");

  // The context popover closes on a press outside it.
  await page.getByRole("button", { name: /^Context/ }).click();
  await expect(page.getByRole("form", { name: "Context document" })).toBeVisible();
  await page.getByRole("region", { name: "Results" }).click();
  await expect(page.getByRole("form", { name: "Context document" })).toHaveCount(0);
});

// A backdrop blur shows nothing inside a parent that clips or blurs, so
// every box that floats is drawn on the page's body, on frosted glass.
test("every floating box is drawn on the page's body, on glass", async ({ page }) => {
  await login(page);
  const onGlass = async (box: ReturnType<Page["getByRole"]>) => {
    await expect(box).toBeVisible();
    expect(await box.evaluate((el) => el.parentElement === document.body || el.parentElement?.parentElement === document.body)).toBe(true);
    expect(await box.evaluate((el) => getComputedStyle(el).backdropFilter)).toContain("blur");
  };

  // The search's results, under the field.
  await page.keyboard.press("ControlOrMeta+k");
  const results = page.getByRole("listbox", { name: "Search results" });
  await onGlass(results);
  const field = (await page.getByRole("combobox", { name: "Search Studio" }).boundingBox())!;
  const list = (await results.boundingBox())!;
  expect(list.y).toBeGreaterThan(field.y + field.height);
  expect(list.x).toBeLessThanOrEqual(field.x);
  expect(field.x - list.x).toBeLessThan(40);
  await page.keyboard.press("Escape");

  // A right-click menu, a drop-down and the context popover.
  await rail(page, "Query").click();
  await page.getByRole("region", { name: "Results" }).click({ button: "right" });
  await onGlass(menu(page));
  await page.keyboard.press("Escape");
  await page.getByRole("combobox", { name: "Output" }).click();
  await onGlass(page.getByRole("listbox", { name: "Output" }));
  await page.keyboard.press("Escape");
  const contextButton = page.getByRole("button", { name: /^Context/ });
  await contextButton.click();
  const popover = page.getByRole("form", { name: "Context document" });
  await onGlass(popover);
  expect((await popover.boundingBox())!.y).toBeGreaterThan((await contextButton.boundingBox())!.y);
  await page.keyboard.press("Escape");

  // A dialog.
  await rail(page, "Browse").click();
  await page.getByRole("button", { name: "New database" }).click();
  await onGlass(page.getByRole("dialog"));
});

test("panels resize by dragging, and keep their size", async ({ page }) => {
  await login(page);
  await rail(page, "Query").click();
  // The workbench's explorer holds Projects and History.
  const history = page.locator(".panel.explorer").filter({ has: page.getByRole("complementary", { name: "History" }) });
  const before = (await history.boundingBox())!.width;
  const splitter = page.getByRole("separator", { name: "Resize the explorer" });
  const box = (await splitter.boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + 100);
  await page.mouse.down();
  await page.mouse.move(box.x + 80, box.y + 100, { steps: 5 });
  await page.mouse.up();
  const after = (await history.boundingBox())!.width;
  expect(after).toBeGreaterThan(before + 60);

  const editor = page.locator(".code");
  // Until it is dragged, the editor panel takes most of the page's height
  // (`EDITOR_SHARE`), and the views below the rest.
  const editorPanel = (await page.locator(".page:not([hidden]) .editor-panel").boundingBox())!;
  const workbench = (await page.locator(".page:not([hidden]) main.workbench").boundingBox())!;
  expect(Math.abs(editorPanel.height - (workbench.height - 6) * 0.7)).toBeLessThan(3);
  const tall = (await editor.boundingBox())!.height;
  await page.getByRole("separator", { name: "Resize the editor" }).focus();
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  expect((await editor.boundingBox())!.height).toBe(tall - 32);
  // A double-click on the splitter goes back to the share of the page.
  await page.getByRole("separator", { name: "Resize the editor" }).dispatchEvent("dblclick");
  expect((await editor.boundingBox())!.height).toBe(tall);
  await page.getByRole("separator", { name: "Resize the editor" }).focus();
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");

  // The explorer's sections: History under the project's files, dragged
  // taller, then collapsed to its head, and moved above the files.
  const sections = page.locator(".page:not([hidden]) .sections > aside");
  const historyPart = page.getByRole("complementary", { name: "History" });
  const low = (await historyPart.boundingBox())!.height;
  const handle = (await page.getByRole("separator", { name: "Resize History" }).boundingBox())!;
  await page.mouse.move(handle.x + handle.width / 2, handle.y + handle.height / 2);
  await page.mouse.down();
  await page.mouse.move(handle.x + handle.width / 2, handle.y - 100, { steps: 5 });
  await page.mouse.up();
  const high = (await historyPart.boundingBox())!.height;
  expect(high).toBeGreaterThan(low + 80);
  await historyPart.getByRole("button", { name: "Collapse History" }).click();
  await expect(historyPart.getByText("Queries you run appear here.")).toHaveCount(0);
  await expect(page.getByRole("separator", { name: "Resize History" })).toHaveCount(0);
  expect((await historyPart.boundingBox())!.height).toBeLessThan(40);
  await expect(sections.first()).toHaveAttribute("aria-label", "Project");
  await historyPart.locator(".section-head").dragTo(page.getByRole("complementary", { name: "Project" }).locator(".section-head"), { targetPosition: { x: 40, y: 4 } });
  await expect(sections.first()).toHaveAttribute("aria-label", "History");

  // Each page keeps its own explorer width, and it survives a reload.
  await rail(page, "Browse").click();
  expect((await page.getByRole("complementary", { name: "Databases" }).boundingBox())!.width).toBeCloseTo(before, 0);
  await page.reload();
  // A reload stays logged in (decision `login-tokens`).
  await rail(page, "Query").click();
  expect((await history.boundingBox())!.width).toBeCloseTo(after, 0);
  expect((await editor.boundingBox())!.height).toBe(tall - 32);
  // So do the sections' order, sizes and what is collapsed; the head's
  // menu moves a section back.
  await expect(sections.first()).toHaveAttribute("aria-label", "History");
  expect((await historyPart.boundingBox())!.height).toBeLessThan(40);
  await historyPart.getByRole("button", { name: "Expand History" }).click();
  expect(Math.abs((await historyPart.boundingBox())!.height - high)).toBeLessThan(3);
  await historyPart.locator(".section-head").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Move down" }).click();
  await expect(sections.first()).toHaveAttribute("aria-label", "Project");
});
