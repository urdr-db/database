// Projects (ST-13 part 1, decision `studio-projects`): the user's own
// files, kept in the browser apart from the database. A project holds
// folders and XQuery, XPath, XML and XSLT files; they open in workbench
// tabs, are kept as the user types, are there again after a reload, run
// as their kind, and can be renamed and deleted.
import { expect, test, type Page } from "@playwright/test";
import { choose } from "./controls";
import { PASSWORD } from "./server";

async function login(page: Page) {
  await page.goto("./");
  await page.evaluate(async () => {
    localStorage.removeItem("urdr-studio.tabs");
    localStorage.removeItem("urdr-studio.history");
    localStorage.removeItem("urdr-studio.projects-open");
    await new Promise((resolve) => {
      const req = indexedDB.deleteDatabase("urdr-studio");
      req.onsuccess = req.onerror = req.onblocked = resolve;
    });
  });
  await page.reload();
  await connect(page);
}

async function connect(page: Page) {
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
}

const panel = (page: Page) => page.getByRole("complementary", { name: "Projects" });
const tree = (page: Page) => page.getByRole("tree", { name: "Projects" });
const dialog = (page: Page) => page.getByRole("dialog");
const queryTabs = (page: Page) => page.getByRole("tablist", { name: "Queries" }).getByRole("tab");

async function newFile(page: Page, name: string, kind?: string) {
  await panel(page).getByRole("button", { name: "New file" }).click();
  await dialog(page).getByLabel("Name").fill(name);
  if (kind) await choose(dialog(page).getByLabel("Kind"), kind);
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
}

async function replaceText(page: Page, box: "Query" | "Document", text: string) {
  const editor = page.getByRole("textbox", { name: box });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  await editor.pressSequentially(text);
}

test("keeps a project's folders and files in the browser and runs them as their kind", async ({ page }) => {
  await login(page);
  await expect(panel(page).getByText("Make a project to start.")).toBeVisible();

  await panel(page).getByRole("button", { name: "New project" }).click();
  await dialog(page).getByLabel("Name").fill("Letters");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(tree(page).getByRole("button", { name: "Letters" })).toBeVisible();

  // A folder, and a file in it: the kind gives the extension.
  await panel(page).getByRole("button", { name: "New folder" }).click();
  await dialog(page).getByLabel(/^In /).fill("queries");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await newFile(page, "count", "XPath");
  await expect(tree(page).getByRole("button", { name: "count.xpath" })).toBeVisible();
  await expect(queryTabs(page).filter({ hasText: "count.xpath" })).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".statusline")).toContainText("XPath 3.1");

  // An XPath file runs as XPath: a bare path expression with `for`
  // spelled XPath's way.
  await replaceText(page, "Query", "for $i in 1 to 3 return $i * 2");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".result pre")).toHaveText(["2", "4", "6"]);

  // XQuery and XML files at the top of the project.
  await tree(page).getByRole("button", { name: "Letters" }).click();
  await tree(page).getByRole("button", { name: "Letters" }).click();
  await newFile(page, "hello.xq");
  await replaceText(page, "Query", '"hello"');
  await newFile(page, "draft", "XML");
  await expect(page.locator(".statusline")).toContainText("XML");
  await replaceText(page, "Document", "<letter><to>Ada</to>");
  await expect(page.getByRole("button", { name: "Problems" })).toContainText("problem");
  await page.keyboard.press("ControlOrMeta+s");
  await expect(page.locator(".statusline")).toContainText("Kept in the project");

  // A reload keeps the project, its tree and the open file tabs, with
  // their text read back from the project.
  await page.waitForTimeout(600);
  await page.reload();
  await connect(page);
  await expect(tree(page).getByRole("button", { name: "queries" })).toBeVisible();
  await expect(tree(page).getByRole("button", { name: "count.xpath" })).toBeVisible();
  await queryTabs(page).filter({ hasText: "hello.xq" }).click();
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText('"hello"');
  await page.getByRole("textbox", { name: "Query" }).click();
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".result pre")).toHaveText([/hello/]);
  await tree(page).getByRole("button", { name: "draft.xml" }).click();
  await expect(page.getByRole("textbox", { name: "Document" })).toContainText("<letter><to>Ada</to>");

  // Renaming a file renames its tab; deleting it closes the tab.
  await tree(page).getByRole("button", { name: "draft.xml" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Rename…" }).click();
  await dialog(page).getByLabel("Name").fill("letter.xml");
  await dialog(page).getByRole("button", { name: "Rename" }).click();
  await expect(queryTabs(page).filter({ hasText: "letter.xml" })).toHaveCount(1);
  await tree(page).getByRole("button", { name: "letter.xml" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Delete…" }).click();
  await dialog(page).getByRole("button", { name: "Delete file" }).click();
  await expect(tree(page).getByRole("button", { name: "letter.xml" })).toHaveCount(0);
  await expect(queryTabs(page).filter({ hasText: "letter.xml" })).toHaveCount(0);

  // Deleting the project deletes its files and closes their tabs.
  await tree(page).getByRole("button", { name: "Letters" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Delete…" }).click();
  await dialog(page).getByRole("button", { name: "Delete project" }).click();
  await expect(panel(page).getByText("Make a project to start.")).toBeVisible();
  await expect(queryTabs(page).filter({ hasText: /\.(xq|xpath)$/ })).toHaveCount(0);
});
