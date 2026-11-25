// Projects (ST-13 part 1, decision `studio-projects`): the user's own
// files, kept in the browser apart from the database. The Projects page
// lists them with their icon and colour; Query shows one open project,
// whose folders and XQuery, XPath, XML and XSLT files open in tabs of its
// own, are kept as the user types, are there again after a reload, run
// as their kind, and can be renamed and deleted.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test, type Page } from "@playwright/test";
import { connect as connectClient } from "@urdr/client";
import { choose, newStylesheetTab } from "./controls";
import { PASSWORD } from "./server";

async function login(page: Page) {
  await page.goto("./");
  await page.evaluate(async () => {
    for (const k of Object.keys(localStorage)) if (k.startsWith("urdr-studio.tabs") || k.startsWith("urdr-studio.project")) localStorage.removeItem(k);
    localStorage.removeItem("urdr-studio.history");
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
}

const rail = (page: Page, name: string) => page.getByRole("navigation", { name: "Main" }).getByRole("button", { name, exact: true });
const panel = (page: Page) => page.locator(".page:not([hidden])").getByRole("complementary", { name: "Project" });
const tree = (page: Page) => panel(page).getByRole("tree", { name: "Project files" });
const cards = (page: Page) => page.getByRole("list", { name: "Projects" });
const dialog = (page: Page) => page.getByRole("dialog");
const queryTabs = (page: Page) => page.locator(".page:not([hidden])").getByRole("tablist", { name: "Queries" }).getByRole("tab");

/** A project file's Copy to database… (or, once linked, Update the
 * database copy), in the toolbar's More menu. */
async function toDatabase(page: Page, linked: boolean) {
  await page.locator(".page:not([hidden])").getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: linked ? /^Update the database copy/ : "Copy to database…" }).click();
}

async function newProject(page: Page, name: string, icon: string, colour: string) {
  await page.getByRole("button", { name: "New project" }).first().click();
  await dialog(page).getByLabel("Name").fill(name);
  // Kept in the browser: a test cannot answer the folder picker.
  await dialog(page).getByRole("radio", { name: "This browser" }).click();
  await dialog(page).getByRole("radio", { name: icon }).click();
  await dialog(page).getByRole("radio", { name: colour }).click();
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
}

/** Picks a new file's kind from the chips under its name. */
async function pickKind(page: Page, kind: string) {
  await dialog(page).getByRole("radiogroup", { name: "Kind" }).getByRole("radio", { name: kind, exact: true }).click();
}

async function newFile(page: Page, name: string, kind?: string) {
  await panel(page).getByRole("button", { name: "New file" }).click();
  await dialog(page).getByLabel("Name").fill(name);
  if (kind) await pickKind(page, kind);
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
}

/** Right-clicks the tree below its last row, to add at the top. */
async function atTop(page: Page) {
  const box = (await tree(page).boundingBox())!;
  await tree(page).click({ position: { x: 5, y: box.height - 4 }, button: "right" });
}

async function replaceText(page: Page, box: "Query" | "Document", text: string) {
  const editor = page.getByRole("textbox", { name: box });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  // XML is inserted whole, as a paste would, so the editor's closing of
  // tags as they are typed does not double them.
  if (box === "Document") await page.keyboard.insertText(text);
  else await editor.pressSequentially(text);
}

test("keeps a project's folders and files in the browser and runs them as their kind", async ({ page }) => {
  await login(page);
  // With no project open, Query offers to make one.
  await rail(page, "Query").click();
  await expect(panel(page)).toContainText("No project is open.");
  await panel(page).getByRole("button", { name: "New project" }).click();
  await expect(page.getByRole("heading", { name: "Projects" })).toBeVisible();
  await dialog(page).getByLabel("Name").fill("Letters");
  // Kept in the browser: a test cannot answer the folder picker.
  await dialog(page).getByRole("radio", { name: "This browser" }).click();
  await dialog(page).getByRole("radio", { name: "Letter" }).click();
  await dialog(page).getByRole("radio", { name: "Plum" }).click();
  await dialog(page).getByRole("button", { name: "Create" }).click();

  // Creating opens it in Query, named in the panel and the title bar.
  await expect(panel(page).getByRole("button", { name: "Project Letters" })).toBeVisible();
  await expect(page.locator(".titlebar .title-project")).toHaveText("Letters");

  // A folder, and a file in it: the kind gives the extension.
  await panel(page).getByRole("button", { name: "New folder" }).click();
  await dialog(page).getByLabel(/^In /).fill("queries");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await newFile(page, "count", "XPath");
  await expect(tree(page).getByRole("button", { name: "count.xpath" })).toBeVisible();
  await expect(queryTabs(page).filter({ hasText: "count.xpath" })).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".statusline")).toContainText("XPath 3.1");

  // An XPath file runs as XPath.
  await replaceText(page, "Query", "for $i in 1 to 3 return $i * 2");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".page:not([hidden]) .result pre")).toHaveText(["2", "4", "6"]);

  // XQuery and XML files at the top of the project (right-click on the
  // tree's empty space adds there).
  await atTop(page);
  await page.getByRole("menuitem", { name: "New file…" }).click();
  await dialog(page).getByLabel("Name").fill("hello.xq");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(tree(page).getByRole("button", { name: "hello.xq" })).toHaveAttribute("title", "hello.xq");
  await replaceText(page, "Query", '"hello"');
  await atTop(page);
  await page.getByRole("menuitem", { name: "New file…" }).click();
  await dialog(page).getByLabel("Name").fill("draft");
  await pickKind(page, "XML");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(page.locator(".statusline")).toContainText("XML");
  await replaceText(page, "Document", "<letter><to>Ada</to>");
  await expect(page.getByRole("button", { name: "Problems" })).toContainText("problem");
  await page.keyboard.press("ControlOrMeta+s");
  await expect(page.locator(".statusline")).toContainText("Kept in the project");

  // A second project has tabs of its own; switching back finds the
  // first project's tabs as they were.
  await rail(page, "Projects").click();
  await newProject(page, "Maps", "Map", "Lake");
  await expect(panel(page).getByRole("button", { name: "Project Maps" })).toBeVisible();
  await expect(queryTabs(page)).toHaveCount(1);
  await expect(queryTabs(page).filter({ hasText: "hello.xq" })).toHaveCount(0);
  await panel(page).getByRole("button", { name: "Project Maps" }).click();
  // As in a desktop menu: opened, nothing is highlighted (the open project
  // has its check); the highlight follows the pointer and the arrow keys.
  const switcher = page.getByRole("menu", { name: "Switch project" });
  await expect(switcher).toBeFocused();
  await switcher.getByRole("menuitem", { name: "Letters" }).hover();
  await expect(switcher.getByRole("menuitem", { name: "Letters" })).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(switcher.getByRole("menuitem", { name: "Maps" })).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await switcher.getByRole("menuitem", { name: "Letters" }).click();
  await expect(queryTabs(page).filter({ hasText: "hello.xq" })).toHaveCount(1);

  // A reload keeps the open project, its tree and its file tabs, with
  // their text read back from the project.
  await page.waitForTimeout(600);
  await page.reload();
  // A reload stays logged in (decision `login-tokens`).
  await rail(page, "Query").click();
  await expect(tree(page).getByRole("button", { name: "queries" })).toBeVisible();
  await queryTabs(page).filter({ hasText: "hello.xq" }).click();
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText('"hello"');
  await page.getByRole("textbox", { name: "Query" }).click();
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".page:not([hidden]) .result pre")).toHaveText([/hello/]);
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

  // The Projects page lists both, with file counts; editing changes the
  // name and colour, and deleting the open project closes it.
  await rail(page, "Projects").click();
  await expect(cards(page).getByRole("listitem")).toHaveCount(2);
  await expect(cards(page).getByRole("listitem", { name: "Letters" })).toContainText("2 files");
  await cards(page).getByRole("button", { name: "Edit Maps" }).click();
  await dialog(page).getByLabel("Name").fill("Old maps");
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(cards(page).getByRole("listitem", { name: "Old maps" })).toBeVisible();
  await cards(page).getByRole("button", { name: "Delete Letters" }).click();
  await dialog(page).getByRole("button", { name: "Delete project" }).click();
  await expect(cards(page).getByRole("listitem")).toHaveCount(1);
  await rail(page, "Query").click();
  await expect(panel(page)).toContainText("No project is open.");
  await expect(page.locator(".titlebar .title-project")).toHaveCount(0);
});

// Tabs kept only in Studio save into the open project, and a file's kind
// follows its extension when it is renamed (ST-D25), with a warning while
// its text does not fit.
test("New file and the tab bar's + offer every kind Studio edits, schemas included", async ({ page }) => {
  await login(page);
  await rail(page, "Projects").click();
  await newProject(page, "Schemas", "Seal", "Slate");

  // Schema opens a second row with the schema languages; the extension
  // follows the one picked.
  await panel(page).getByRole("button", { name: "New file" }).click();
  const kinds = dialog(page).getByRole("radiogroup", { name: "Kind" }).getByRole("radio");
  await expect(kinds).toHaveText(["XQuery", "XPath", "XML", "XSLT", "Schema"]);
  await dialog(page).getByLabel("Name").fill("letters");
  await pickKind(page, "Schema");
  const schemas = dialog(page).getByRole("radiogroup", { name: "Schema language" }).getByRole("radio");
  await expect(schemas).toHaveText(["RELAX NG", "Schematron", "XML Schema"]);
  await expect(dialog(page)).toContainText("Saved as letters.rng");
  await schemas.filter({ hasText: "Schematron" }).click();
  await expect(dialog(page)).toContainText("Saved as letters.sch");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(tree(page).getByRole("button", { name: "letters.sch" })).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Document" })).toContainText("http://purl.oclc.org/dsdl/schematron");
  await expect(page.locator(".statusline")).toContainText("XML");

  // The tab bar's + lists the same kinds; a document goes into the project.
  await page.locator(".page:not([hidden])").getByRole("button", { name: "New tab" }).click();
  const menu = page.getByRole("menu", { name: "New tab" });
  await expect(menu.getByRole("menuitem")).toHaveText([
    "XQuery",
    "XPath",
    "XSLT stylesheet",
    /^XML document…\s*in Schemas$/,
    /^RELAX NG schema…\s*in Schemas$/,
    /^Schematron schema…\s*in Schemas$/,
    /^XML Schema…\s*in Schemas$/,
  ]);
  await menu.getByRole("menuitem", { name: /^XML Schema…/ }).click();
  await expect(dialog(page).getByRole("radiogroup", { name: "Schema language" }).getByRole("radio", { name: "XML Schema" })).toHaveAttribute("aria-checked", "true");
  await dialog(page).getByLabel("Name").fill("letters");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(tree(page).getByRole("button", { name: "letters.xsd" })).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Document" })).toContainText("xs:schema");
});

test("closes the open project from its right-click menus", async ({ page }) => {
  await login(page);
  await rail(page, "Projects").click();
  await newProject(page, "Atlas", "Map", "Slate");
  const title = page.locator(".titlebar .title-project");
  await expect(title).toHaveText("Atlas");

  // The title bar's project.
  await title.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Close project" }).click();
  await expect(title).toHaveCount(0);

  // The project panel's name.
  await rail(page, "Projects").click();
  await cards(page).getByRole("button", { name: "Open Atlas" }).click();
  await panel(page).getByRole("button", { name: "Project Atlas" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Close project" }).click();
  await expect(panel(page)).toContainText("No project is open.");

  // The Projects page: the open project's menu closes it, and the page stays.
  await rail(page, "Projects").click();
  await cards(page).getByRole("button", { name: "Open Atlas" }).click();
  await rail(page, "Projects").click();
  await cards(page).getByRole("listitem", { name: "Atlas" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Close", exact: true }).click();
  await expect(title).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Projects" })).toBeVisible();
});

test("saves editor tabs into the open project, and a rename changes the kind", async ({ page }) => {
  await login(page);
  await rail(page, "Projects").click();
  await newProject(page, "Drafts", "Letter", "Plum");
  await expect(panel(page).getByRole("button", { name: "Project Drafts" })).toBeVisible();

  // A query tab: Save to project names it, and the tab becomes the file's.
  await replaceText(page, "Query", "1 + 2");
  await page.locator(".page:not([hidden])").getByRole("button", { name: "Save…", exact: true }).click();
  await dialog(page).getByLabel("Name").fill("sum");
  await expect(dialog(page)).toContainText("sum.xq");
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await expect(tree(page).getByRole("button", { name: "sum.xq" })).toBeVisible();
  await expect(queryTabs(page).filter({ hasText: "sum.xq" })).toHaveAttribute("aria-selected", "true");
  await page.getByRole("textbox", { name: "Query" }).click();
  await page.keyboard.press("End");
  await page.keyboard.type(" + 3");
  await page.keyboard.press("ControlOrMeta+s");
  await expect(page.locator(".statusline")).toContainText("Kept in the project");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".page:not([hidden]) .result pre")).toHaveText(["6"]);

  // A stylesheet tab: Ctrl/⌘S asks for a name, and it keeps its kind.
  await newStylesheetTab(page);
  await page.getByRole("textbox", { name: "Document" }).click();
  await page.keyboard.press("ControlOrMeta+s");
  await dialog(page).getByLabel("Name").fill("copy");
  await expect(dialog(page)).toContainText("copy.xsl");
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(tree(page).getByRole("button", { name: "copy.xsl" })).toBeVisible();
  await expect(queryTabs(page).filter({ hasText: "copy.xsl" })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("button", { name: "Save…", exact: true })).toHaveCount(0);

  // A schema renamed from .xsd to .xq opens as XQuery, says its text looks
  // like a schema, and is XML again once it is named so.
  await newFile(page, "order.xsd");
  await replaceText(page, "Document", '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"><xs:element name="order"/></xs:schema>');
  await page.keyboard.press("ControlOrMeta+s");
  await expect(page.locator(".statusline")).toContainText("Kept in the project");
  await expect(page.getByRole("note", { name: "Kind" })).toHaveCount(0);
  await tree(page).getByRole("button", { name: "order.xsd" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Rename…" }).click();
  await dialog(page).getByLabel("Name").fill("order.xq");
  await expect(dialog(page)).toContainText("Studio will open it as XQuery, not XML");
  await dialog(page).getByRole("button", { name: "Rename" }).click();
  await expect(queryTabs(page).filter({ hasText: "order.xq" })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("textbox", { name: "Query" })).toContainText("<xs:schema");
  await expect(page.getByRole("textbox", { name: "Document" })).toHaveCount(0);
  await expect(page.locator(".statusline")).toContainText("XQuery 3.1");
  await expect(page.getByRole("note", { name: "Kind" })).toContainText("looks like an XML Schema");
  await expect(page.getByRole("note", { name: "Kind" })).toContainText(".xsd");
  await tree(page).getByRole("button", { name: "order.xq" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Rename…" }).click();
  await dialog(page).getByLabel("Name").fill("order.xsd");
  await dialog(page).getByRole("button", { name: "Rename" }).click();
  await expect(page.getByRole("textbox", { name: "Document" })).toContainText("<xs:schema");
  await expect(page.getByRole("note", { name: "Kind" })).toHaveCount(0);
});

// Part 2: bookmarks to the database, and project files linked to stored
// documents (ST-D16, ST-D17): Save to database creates the document, later
// saves go to the link and are checked against the version last read.
test("bookmarks places in the database, and saves linked files to it", async ({ page }) => {
  const c = await connectClient({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  await c.createDatabase("papers");
  await c.createCollection("papers", "letters");
  await c.storeDocument("papers", "letters/l1.xml", "<letter n='1'><to>Ada</to></letter>");

  await login(page);
  await rail(page, "Projects").click();
  await newProject(page, "Edition", "Quill", "Pine");

  // Browse offers to add a collection and a document to the open
  // project, and to copy a document in, linked to where it came from.
  await rail(page, "Browse").click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "papers" }).click();
  await page.getByRole("row", { name: /letters Collection/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Add to Edition" }).click();
  await page.getByRole("row", { name: /letters Collection/ }).click();
  await page.getByRole("row", { name: /l1\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Add to Edition" }).click();
  await page.getByRole("row", { name: /l1\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Copy into Edition" }).click();

  // The copy opens in Query, linked; the bookmarks are under the files.
  await expect(queryTabs(page).filter({ hasText: "l1.xml" })).toHaveAttribute("aria-selected", "true");
  await expect(tree(page).getByRole("button", { name: /l1\.xml/ }).getByLabel("Linked to the database")).toBeVisible();
  const bookmarks = page.locator(".page:not([hidden])").getByRole("complementary", { name: "In the database" }).getByRole("list", { name: "Bookmarks" });
  await expect(bookmarks.getByRole("listitem")).toHaveText([/letters/, /l1\.xml/]);

  // Saving goes to the link, checked against the version read.
  await replaceText(page, "Document", "<letter n='1'><to>Ada Lovelace</to></letter>");
  await toDatabase(page, true);
  await expect(page.locator(".statusline")).toContainText("Saved to papers / letters/l1.xml");
  expect(await c.retrieveDocumentText("papers", "letters/l1.xml")).toContain("Ada Lovelace");

  // Someone else changes it: the next save asks before replacing.
  await c.storeDocument("papers", "letters/l1.xml", "<letter n='1'><to>Charles</to></letter>");
  await replaceText(page, "Document", "<letter n='1'><to>Ada, Countess</to></letter>");
  await toDatabase(page, true);
  await expect(dialog(page).getByRole("heading", { name: "The stored document has changed" })).toBeVisible();
  await dialog(page).getByRole("button", { name: "Replace it" }).click();
  await expect(page.locator(".statusline")).toContainText("Saved to papers / letters/l1.xml");
  expect(await c.retrieveDocumentText("papers", "letters/l1.xml")).toContain("Countess");

  // A new file's first save asks where, and creates the document.
  await newFile(page, "l2", "XML");
  await replaceText(page, "Document", "<letter n='2'/>");
  await toDatabase(page, false);
  await choose(dialog(page).getByLabel("Database", { exact: true }), "papers");
  await dialog(page).getByLabel("Path in the database").fill("letters/l2.xml");
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(page.locator(".statusline")).toContainText("Saved to papers / letters/l2.xml");
  expect(await c.retrieveDocumentText("papers", "letters/l2.xml")).toContain("n=\"2\"");

  // A collection bookmark shows it in Browse; a document one opens it.
  await bookmarks.getByRole("listitem").filter({ hasText: "letters" }).first().click();
  await expect(page.getByRole("row", { name: /l2\.xml/ })).toBeVisible();
  await rail(page, "Query").click();
  await bookmarks.getByRole("listitem").filter({ hasText: "l1.xml" }).click();
  await expect(page.getByRole("button", { name: /^papers \/ letters\/l1\.xml/ })).toBeVisible();

  // A collection bookmark's chevron lists what is in it, read live: its
  // collections open the same way, and its documents open in tabs.
  await c.createCollection("papers", "letters/drafts");
  await c.storeDocument("papers", "letters/drafts/d1.xml", "<draft/>");
  await expect(bookmarks.getByRole("button", { name: "Show what is in l1.xml" })).toHaveCount(0);
  await bookmarks.getByRole("button", { name: "Show what is in letters" }).click();
  const inLetters = bookmarks.getByRole("group", { name: "In papers / letters" });
  await expect(inLetters.getByRole("button", { name: /^(?!Show|Hide)/ })).toHaveText(["drafts", "l1.xml", "l2.xml"]);
  await inLetters.getByRole("button", { name: "Show what is in drafts" }).click();
  await inLetters.getByRole("group", { name: "In papers / letters/drafts" }).getByRole("button", { name: "d1.xml" }).click();
  await expect(page.getByRole("button", { name: /^papers \/ letters\/drafts\/d1\.xml/ })).toBeVisible();
  await inLetters.getByRole("button", { name: "l2.xml" }).click();
  await expect(page.getByRole("button", { name: /^papers \/ letters\/l2\.xml/ })).toBeVisible();
  await bookmarks.getByRole("button", { name: "Hide what is in letters" }).click();
  await expect(inLetters).toHaveCount(0);
  c.close();
});

test("saves XQuery and XPath files to the database as they are, and copies them back", async ({ page }) => {
  const c = await connectClient({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  await c.createDatabase("queries");
  await c.createCollection("queries", "lib");
  await c.storeBinary("queries", "lib/count.xpath", "count(//letter)");

  await login(page);
  await rail(page, "Projects").click();
  await newProject(page, "Tools", "Flask", "Slate");

  // An XQuery file is stored byte for byte, as a binary resource: it is
  // not XML, so it is not checked as XML.
  await newFile(page, "lemmas", "XQuery");
  const query = "for $l in //lemma return <l>{string($l)}</l>";
  await replaceText(page, "Query", query);
  await toDatabase(page, false);
  await choose(dialog(page).getByLabel("Database", { exact: true }), "queries");
  await dialog(page).getByLabel("Path in the database").fill("lib/lemmas.xq");
  await dialog(page).getByRole("button", { name: "Save" }).click();
  await expect(page.locator(".statusline")).toContainText("Saved to queries / lib/lemmas.xq");
  let stored = await c.retrieve("queries", "lib/lemmas.xq");
  expect(stored.kind).toBe("binary");
  expect(new TextDecoder().decode(stored.data)).toContain("for $l in //lemma");

  // Later saves go to the link, checked against the version saved.
  await c.storeBinary("queries", "lib/lemmas.xq", "1");
  await replaceText(page, "Query", `${query} (: v2 :)`);
  await toDatabase(page, true);
  await expect(dialog(page).getByRole("heading", { name: "The stored document has changed" })).toBeVisible();
  await dialog(page).getByRole("button", { name: "Replace it" }).click();
  await expect(page.locator(".statusline")).toContainText("Saved to queries / lib/lemmas.xq");
  stored = await c.retrieve("queries", "lib/lemmas.xq");
  expect(new TextDecoder().decode(stored.data)).toContain("(: v2 :)");

  // A stored XPath file can be copied into the project, linked.
  await rail(page, "Browse").click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "queries" }).click();
  await page.getByRole("row", { name: /lib Collection/ }).click();
  await page.getByRole("row", { name: /count\.xpath/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Copy into Tools" }).click();
  await expect(queryTabs(page).filter({ hasText: "count.xpath" })).toHaveAttribute("aria-selected", "true");
  await expect(tree(page).getByRole("button", { name: /count\.xpath/ }).getByLabel("Linked to the database")).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText("count(//letter)");
  c.close();
});

// Part 3: a project as a zip (ST-D18). Export and import keep its files,
// empty folders, icon and colour; any zip of text files imports.
test("exports a project as a zip and imports it back", async ({ page }) => {
  await login(page);
  await rail(page, "Projects").click();
  await newProject(page, "Atlas", "Map", "Lake");
  await panel(page).getByRole("button", { name: "New folder" }).click();
  await dialog(page).getByLabel(/^In /).fill("empty");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await atTop(page);
  await page.getByRole("menuitem", { name: "New folder…" }).click();
  await dialog(page).getByLabel(/^In /).fill("queries");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await newFile(page, "rivers", "XQuery");
  await replaceText(page, "Query", '"Vltava, Labe"');
  await page.keyboard.press("ControlOrMeta+s");
  await expect(page.locator(".statusline")).toContainText("Kept in the project");

  await rail(page, "Projects").click();
  const download = page.waitForEvent("download");
  await cards(page).getByRole("button", { name: "Export Atlas" }).click();
  const zip = await download;
  expect(zip.suggestedFilename()).toBe("Atlas.zip");
  const saved = test.info().outputPath("Atlas.zip");
  await zip.saveAs(saved);

  // Deleted, then imported back from the archive.
  await cards(page).getByRole("button", { name: "Delete Atlas" }).click();
  await dialog(page).getByRole("button", { name: "Delete project" }).click();
  await expect(cards(page).getByRole("listitem")).toHaveCount(0);
  await page.getByLabel("Project archive to import").setInputFiles(saved);
  await expect(page.locator(".projects-page .notice")).toHaveText("Imported Atlas, with 1 file.");
  await expect(cards(page).getByRole("listitem", { name: "Atlas" })).toContainText("1 file");
  await cards(page).getByRole("button", { name: "Edit Atlas" }).click();
  await expect(dialog(page).getByRole("radio", { name: "Map" })).toBeChecked();
  await expect(dialog(page).getByRole("radio", { name: "Lake" })).toBeChecked();
  await dialog(page).getByRole("button", { name: "Cancel" }).click();
  await cards(page).getByRole("button", { name: "Open Atlas" }).click();
  await expect(tree(page).getByRole("button", { name: "empty" })).toBeVisible();
  await tree(page).getByRole("button", { name: "queries" }).click();
  await tree(page).getByRole("button", { name: "rivers.xq" }).click();
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText('"Vltava, Labe"');

  // A folder zipped by hand: its one top folder is dropped, and what is
  // not text, or clutter other tools add, is left out.
  await rail(page, "Projects").click();
  await page.getByLabel("Project archive to import").setInputFiles(fileURLToPath(new URL("fixtures/handmade.zip", import.meta.url)));
  await expect(page.locator(".projects-page .notice")).toHaveText("Imported handmade, with 2 files. Left out: seal.png (not text).");
  await cards(page).getByRole("button", { name: "Open handmade" }).click();
  await expect(tree(page).getByRole("button", { name: "count.xq" })).toBeVisible();
  await tree(page).getByRole("button", { name: "data" }).click();
  await tree(page).getByRole("button", { name: "one.xml" }).click();
  await expect(page.getByRole("textbox", { name: "Document" })).toContainText('<letter n="1">');

  // What is not a zip is refused, and nothing is made.
  await rail(page, "Projects").click();
  await page.getByLabel("Project archive to import").setInputFiles({ name: "notes.zip", mimeType: "application/zip", buffer: Buffer.from("not a zip") });
  await expect(page.locator(".projects-page .notice")).toHaveText("notes.zip was not imported: This is not a zip archive.");
  await expect(cards(page).getByRole("listitem")).toHaveCount(2);
});

// Part 3: a project in a folder on disk (ST-D15). The browser's folder
// picker is answered with a folder of the page's private file system,
// which behaves as a folder on disk the user allowed.
async function stubFolderPicker(page: Page) {
  await page.addInitScript(() => {
    const w = window as unknown as { showDirectoryPicker: () => Promise<FileSystemDirectoryHandle>; nextFolder?: string };
    w.showDirectoryPicker = async () => (await navigator.storage.getDirectory()).getDirectoryHandle(w.nextFolder ?? "picked", { create: true });
  });
}

/** Reads or writes a file in the page's private file system. */
async function onDisk(page: Page, path: string, text?: string): Promise<string | undefined> {
  return page.evaluate(
    async ({ path, text }) => {
      const parts = path.split("/");
      const name = parts.pop()!;
      let dir = await navigator.storage.getDirectory();
      for (const p of parts) dir = await dir.getDirectoryHandle(p, { create: text !== undefined });
      if (text === undefined) return (await (await dir.getFileHandle(name)).getFile()).text();
      const out = await (await dir.getFileHandle(name, { create: true })).createWritable();
      await out.write(text);
      await out.close();
      return undefined;
    },
    { path, text },
  );
}

test("keeps a project in a folder on disk, and asks before overwriting what changed there", async ({ page }) => {
  await stubFolderPicker(page);
  await login(page);
  await rail(page, "Projects").click();
  await newProject(page, "Letters", "Letter", "Plum");
  await newFile(page, "count", "XQuery");
  await replaceText(page, "Query", "count(//letter)");
  await page.keyboard.press("ControlOrMeta+s");
  await expect(page.locator(".statusline")).toContainText("Kept in the project");

  // Moved into an empty folder: its files and settings are written there.
  await rail(page, "Projects").click();
  await page.evaluate(() => ((window as unknown as { nextFolder: string }).nextFolder = "letters"));
  await cards(page).getByRole("listitem", { name: "Letters" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Keep in a folder on disk…" }).click();
  await expect(page.locator(".projects-page .notice")).toHaveText("Letters is now kept in the folder letters on disk.");
  await expect(cards(page).getByRole("listitem", { name: "Letters" })).toContainText("folder letters");
  expect(await onDisk(page, "letters/count.xq")).toBe("count(//letter)");
  expect(JSON.parse((await onDisk(page, "letters/.urdr-project.json"))!)).toMatchObject({ name: "Letters", icon: "letter" });

  // Editing writes the file on disk.
  await cards(page).getByRole("button", { name: "Open Letters" }).click();
  await tree(page).getByRole("button", { name: "count.xq" }).click();
  await replaceText(page, "Query", "count(//letter[@sent])");
  await page.keyboard.press("ControlOrMeta+s");
  await expect.poll(() => onDisk(page, "letters/count.xq")).toBe("count(//letter[@sent])");

  // Another program changes the file: Studio asks before writing over it.
  await page.waitForTimeout(50);
  await onDisk(page, "letters/count.xq", "count(//letter) (: from git :)");
  await page.getByRole("textbox", { name: "Query" }).click();
  await page.keyboard.press("End");
  await page.keyboard.type(" ");
  await expect(dialog(page).getByRole("heading", { name: "count.xq changed on disk" })).toBeVisible();
  await dialog(page).getByRole("button", { name: "Use the file on disk" }).click();
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText("count(//letter) (: from git :)");

  // Files added on disk show when Studio is looked at again.
  await onDisk(page, "letters/notes/first.xml", "<note/>");
  await onDisk(page, "letters/notes/README.txt", "Notes for the edition.");
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(tree(page).getByRole("button", { name: "notes" })).toBeVisible();
  await tree(page).getByRole("button", { name: "notes" }).click();
  await expect(tree(page).getByRole("button", { name: "first.xml" })).toBeVisible();
  await expect(tree(page).getByRole("button", { name: "README.txt" })).toHaveCount(0);

  // A folder holding files Studio does not show is not deleted.
  await tree(page).getByRole("button", { name: "notes" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Delete…" }).click();
  await dialog(page).getByRole("button", { name: "Delete folder" }).click();
  await expect(dialog(page).getByRole("alert")).toContainText("notes also holds notes/README.txt");
  await dialog(page).getByRole("button", { name: "Cancel" }).click();
  expect(await onDisk(page, "letters/notes/README.txt")).toBe("Notes for the edition.");

  // Forgetting the project leaves the folder; opening it again brings
  // back its name, icon and colour from the folder.
  await rail(page, "Projects").click();
  await cards(page).getByRole("button", { name: "Delete Letters" }).click();
  await expect(dialog(page)).toContainText("Its files stay in the folder letters on disk");
  await dialog(page).getByRole("button", { name: "Delete project" }).click();
  await expect(cards(page).getByRole("listitem")).toHaveCount(0);
  await page.getByRole("button", { name: "Open folder…" }).click();
  await expect(panel(page).getByRole("button", { name: "Project Letters" })).toBeVisible();
  await expect(tree(page).getByRole("button", { name: "count.xq" })).toBeVisible();
  await rail(page, "Projects").click();
  await cards(page).getByRole("button", { name: "Edit Letters" }).click();
  await expect(dialog(page).getByRole("radio", { name: "Plum" })).toBeChecked();
  await dialog(page).getByRole("button", { name: "Cancel" }).click();

  // After a reload the browser asks again before Studio may open the
  // folder; the panel offers that, and the file tabs are read after it.
  await rail(page, "Query").click();
  await tree(page).getByRole("button", { name: "count.xq" }).click();
  await page.waitForTimeout(600);
  await page.addInitScript(() => {
    const w = window as unknown as { folderAllowed?: boolean };
    const proto = FileSystemHandle.prototype as unknown as Record<string, unknown>;
    proto.queryPermission = async () => (w.folderAllowed ? "granted" : "prompt");
    proto.requestPermission = async () => ((w.folderAllowed = true), "granted");
  });
  await page.reload();
  // A reload stays logged in (decision `login-tokens`).
  await rail(page, "Query").click();
  await expect(panel(page)).toContainText("Studio may not open the folder letters yet.");
  await page.getByRole("tab", { name: /count\.xq/ }).click();
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText("");
  await panel(page).getByRole("button", { name: "Allow access to letters" }).click();
  await expect(tree(page).getByRole("button", { name: "count.xq" })).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText("count(//letter) (: from git :)");
});

// Files, folders, renames and deletes in a project kept in a folder on
// disk: each change lands in the folder, files Studio does not show stay
// untouched, and a name the folder cannot take is refused.
test("creates, renames and deletes files and folders in a folder on disk", async ({ page }) => {
  await stubFolderPicker(page);
  await login(page);
  // A folder that already holds a project's files, a git folder and a
  // file Studio does not show.
  await onDisk(page, "edition/queries/count.xq", "count(//letter)");
  await onDisk(page, "edition/letters/one.xml", "<letter n='1'/>");
  await onDisk(page, "edition/.git/HEAD", "ref: refs/heads/main");
  await onDisk(page, "edition/README.md", "The edition.");
  await rail(page, "Projects").click();
  await page.evaluate(() => ((window as unknown as { nextFolder: string }).nextFolder = "edition"));
  await page.getByRole("button", { name: "Open folder…" }).click();
  await expect(panel(page).getByRole("button", { name: "Project edition" })).toBeVisible();
  await expect(tree(page).getByRole("button", { name: "queries" })).toBeVisible();
  await expect(tree(page).getByRole("button", { name: ".git" })).toHaveCount(0);
  await expect(tree(page).getByRole("button", { name: "README.md" })).toHaveCount(0);

  // A new folder and a new file in it are written to the folder.
  await atTop(page);
  await page.getByRole("menuitem", { name: "New folder…" }).click();
  await dialog(page).getByLabel(/^In /).fill("drafts");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(tree(page).getByRole("button", { name: "drafts" })).toBeVisible();
  await tree(page).getByRole("button", { name: "drafts" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "New file…" }).click();
  await dialog(page).getByLabel("Name").fill("todo");
  await pickKind(page, "XQuery");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await replaceText(page, "Query", '"to do"');
  await page.keyboard.press("ControlOrMeta+s");
  await expect.poll(() => onDisk(page, "edition/drafts/todo.xq")).toBe('"to do"');

  // A file whose name is taken is not created over the old one.
  await tree(page).getByRole("button", { name: "drafts" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "New file…" }).click();
  await dialog(page).getByLabel("Name").fill("todo");
  await pickKind(page, "XQuery");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page).getByRole("alert")).toContainText("There is a file named todo.xq there.");
  await dialog(page).getByRole("button", { name: "Cancel" }).click();
  expect(await onDisk(page, "edition/drafts/todo.xq")).toBe('"to do"');

  // Renaming a file moves it on disk; a kind the folder cannot hold is
  // refused.
  await tree(page).getByRole("button", { name: "todo.xq" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Rename…" }).click();
  await dialog(page).getByLabel("Name").fill("todo.txt");
  await dialog(page).getByRole("button", { name: "Rename" }).click();
  await expect(dialog(page).getByRole("alert")).toContainText("XQuery, XPath, XML and XSLT files only");
  await dialog(page).getByLabel("Name").fill("later.xq");
  await dialog(page).getByRole("button", { name: "Rename" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await expect(tree(page).getByRole("button", { name: "later.xq" })).toBeVisible();
  await expect.poll(() => onDisk(page, "edition/drafts/later.xq")).toBe('"to do"');
  expect(await page.evaluate(() => navigator.storage.getDirectory().then((d) => d.getDirectoryHandle("edition")).then((d) => d.getDirectoryHandle("drafts")).then((d) => d.getFileHandle("todo.xq")).then(() => true, () => false))).toBe(false);

  // Renaming a folder moves everything in it.
  await tree(page).getByRole("button", { name: "letters" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Rename…" }).click();
  await dialog(page).getByLabel("Name").fill("correspondence");
  await dialog(page).getByRole("button", { name: "Rename" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await expect(tree(page).getByRole("button", { name: "correspondence" })).toBeVisible();
  await expect.poll(() => onDisk(page, "edition/correspondence/one.xml")).toBe("<letter n='1'/>");

  // A folder holding only files Studio shows is deleted with them.
  await tree(page).getByRole("button", { name: "drafts" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Delete…" }).click();
  await dialog(page).getByRole("button", { name: "Delete folder" }).click();
  await expect(tree(page).getByRole("button", { name: "drafts" })).toHaveCount(0);
  expect(await page.evaluate(() => navigator.storage.getDirectory().then((d) => d.getDirectoryHandle("edition")).then((d) => d.getDirectoryHandle("drafts")).then(() => true, () => false))).toBe(false);

  // What Studio does not show is still there.
  expect(await onDisk(page, "edition/README.md")).toBe("The edition.");
  expect(await onDisk(page, "edition/.git/HEAD")).toBe("ref: refs/heads/main");
});

/** A folder's `.urdr-project.json`, or undefined while it is not written. */
async function manifestOn(page: Page, folder: string): Promise<{ name?: string; bookmarks?: unknown[] } | undefined> {
  try {
    return JSON.parse((await onDisk(page, `${folder}/.urdr-project.json`))!) as { name?: string; bookmarks?: unknown[] };
  } catch {
    return undefined;
  }
}

test("renames a folder project from the workbench, and adds databases to projects from Query and Browse", async ({ page }) => {
  const c = await connectClient({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  await c.createDatabase("charters");
  await c.createDatabase("registers");
  await stubFolderPicker(page);
  await login(page);
  await onDisk(page, "charters-work/count.xq", "count(//charter)");
  await rail(page, "Projects").click();
  await newProject(page, "Other", "Map", "Plum");
  await rail(page, "Projects").click();
  await page.evaluate(() => ((window as unknown as { nextFolder: string }).nextFolder = "charters-work"));
  await page.getByRole("button", { name: "Open folder…" }).click();
  await expect(panel(page).getByRole("button", { name: "Project charters-work" })).toBeVisible();

  // The project switcher edits the open project; a folder project keeps
  // its new name in its folder.
  await panel(page).getByRole("button", { name: "Project charters-work" }).click();
  await page.getByRole("menuitem", { name: "Edit project…" }).click();
  await dialog(page).getByLabel("Name").fill("Charters");
  await dialog(page).getByRole("button", { name: "Save", exact: true }).click();
  await expect(panel(page).getByRole("button", { name: "Project Charters" })).toBeVisible();
  await expect.poll(async () => (await manifestOn(page, "charters-work"))?.name).toBe("Charters");

  // Add databases, in the "In the database" section, ticks databases in.
  const inDatabase = page.locator(".page:not([hidden])").getByRole("complementary", { name: "In the database" });
  await inDatabase.getByRole("button", { name: "Add databases…" }).click();
  await dialog(page).getByRole("checkbox", { name: "charters" }).check();
  await dialog(page).getByRole("button", { name: "Save", exact: true }).click();
  await expect(inDatabase.getByRole("list", { name: "Bookmarks" }).getByRole("listitem")).toHaveText([/charters/]);
  await expect.poll(async () => (await manifestOn(page, "charters-work"))?.bookmarks).toEqual([{ kind: "database", database: "charters", path: "" }]);

  // Browse adds the database it shows to any project.
  await rail(page, "Browse").click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "registers" }).click();
  await page.getByRole("button", { name: "Add to project" }).click();
  await choose(dialog(page).getByLabel("Project"), "Other");
  await dialog(page).getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.locator(".notice", { hasText: "Added to Other." })).toBeVisible();
  await rail(page, "Query").click();
  await panel(page).getByRole("button", { name: "Project Charters" }).click();
  await page.getByRole("menuitem", { name: "Other" }).click();
  await expect(inDatabase.getByRole("list", { name: "Bookmarks" }).getByRole("listitem")).toHaveText([/registers/]);
  c.close();
});

// MOD-03: a project folder mapped to a collection publishes its new and
// changed files with one click, each checked against the version its
// last publish left; what changed in the database meanwhile is listed as
// a conflict and left alone unless the user replaces it. The mapping is
// kept in the folder's .urdr-project.json, so it survives export, import
// and opening the folder again.
test("publishes a project folder to a collection, listing changes first and leaving conflicts alone", async ({ page }) => {
  const c = await connectClient({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  await c.createDatabase("pubs");
  const stored = async (path: string) => new TextDecoder().decode((await c.retrieve("pubs", path)).data);

  await stubFolderPicker(page);
  await login(page);
  await onDisk(page, "modlib/lib/util.xqm", 'module namespace u = "urn:util"; declare function u:hi() { "hi" };');
  await onDisk(page, "modlib/lib/data.xml", "<data n='1'/>");
  await onDisk(page, "modlib/main.xq", 'import module namespace u = "urn:util" at "urdr:/pubs/modules/util.xqm"; u:hi()');
  await rail(page, "Projects").click();
  await page.evaluate(() => ((window as unknown as { nextFolder: string }).nextFolder = "modlib"));
  await page.getByRole("button", { name: "Open folder…" }).click();
  await expect(tree(page).getByRole("button", { name: "lib" })).toBeVisible();

  // Mapped once: the dialog asks where, then lists what it will do.
  await tree(page).getByRole("button", { name: "lib" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Publish to a collection…" }).click();
  await choose(dialog(page).getByLabel("Database", { exact: true }), "pubs");
  await expect(dialog(page).getByLabel("Collection")).toHaveValue("lib");
  await dialog(page).getByLabel("Collection").fill("modules");
  await dialog(page).getByRole("button", { name: "Next" }).click();
  const changes = dialog(page).getByRole("list", { name: "Changes" }).getByRole("listitem");
  await expect(changes).toHaveText([/lib\/data\.xml\s*New/, /lib\/util\.xqm\s*New/]);
  await expect(dialog(page)).toContainText("Creates the collection modules.");
  await dialog(page).getByRole("button", { name: "Publish 2 files" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await expect(page.locator(".statusline")).toContainText("Published 2 files to pubs / modules");
  expect(await stored("modules/data.xml")).toContain('n="1"');
  expect(await stored("modules/util.xqm")).toContain("u:hi");
  expect((await c.retrieve("pubs", "modules/util.xqm")).kind).toBe("binary");
  await expect(tree(page).getByRole("button", { name: "lib" }).getByLabel("Published to a collection")).toBeVisible();
  const manifest = JSON.parse((await onDisk(page, "modlib/.urdr-project.json"))!);
  expect(manifest.publish).toMatchObject([{ folder: "lib", database: "pubs", collection: "modules" }]);
  expect(Object.keys(manifest.publish[0].published).sort()).toEqual(["data.xml", "util.xqm"]);

  // A changed file, a new one, and a document someone else changed.
  await onDisk(page, "modlib/lib/util.xqm", 'module namespace u = "urn:util"; declare function u:hi() { "hello" };');
  await onDisk(page, "modlib/lib/extra.xqm", 'module namespace x = "urn:extra"; declare function x:one() { 1 };');
  await c.storeDocument("pubs", "modules/data.xml", "<data n='theirs'/>");
  await tree(page).getByRole("button", { name: "lib" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Publish\s*pubs \/ modules/ }).click();
  await expect(changes).toHaveText([/lib\/data\.xml\s*Conflict: changed in the database since your last publish/, /lib\/extra\.xqm\s*New/, /lib\/util\.xqm\s*Changed/]);
  await dialog(page).getByRole("button", { name: "Publish 2 files" }).click();
  await expect(page.locator(".statusline")).toContainText("Published 2 files to pubs / modules; left 1 conflict as it is");
  expect(await stored("modules/util.xqm")).toContain('"hello"');
  expect(await stored("modules/extra.xqm")).toContain("x:one");
  expect(await stored("modules/data.xml")).toContain("theirs");

  // The conflict is published only when the user replaces it.
  await tree(page).getByRole("button", { name: "lib" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Publish\s*pubs \/ modules/ }).click();
  await expect(changes).toHaveText([/lib\/data\.xml\s*Conflict/]);
  await expect(dialog(page).getByRole("button", { name: "Publish", exact: true })).toBeDisabled();
  await dialog(page).getByLabel("Replace the conflicting document with the project's file").check();
  await dialog(page).getByRole("button", { name: "Publish 1 file" }).click();
  await expect(page.locator(".statusline")).toContainText("Published 1 file to pubs / modules");
  expect(await stored("modules/data.xml")).toContain('n="1"');

  // A document changed between the listing and the publish is caught by
  // its expected version: the dialog stays and lists it.
  await onDisk(page, "modlib/lib/util.xqm", 'module namespace u = "urn:util"; declare function u:hi() { "hi again" };');
  await tree(page).getByRole("button", { name: "lib" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Publish\s*pubs \/ modules/ }).click();
  await expect(changes).toHaveText([/lib\/util\.xqm\s*Changed/]);
  await c.storeBinary("pubs", "modules/util.xqm", "(: theirs :)");
  await dialog(page).getByRole("button", { name: "Publish 1 file" }).click();
  await expect(dialog(page).getByRole("alert")).toContainText("Published 0 files to pubs / modules. 1 changed in the database meanwhile and was left alone: lib/util.xqm.");
  await expect(changes).toHaveText([/lib\/util\.xqm\s*Conflict: changed in the database since your last publish/]);
  expect(await stored("modules/util.xqm")).toBe("(: theirs :)");
  await dialog(page).getByRole("button", { name: "Cancel" }).click();

  // The whole project can be published too, to another place.
  await panel(page).getByRole("button", { name: "Project modlib" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Publish to a collection…" }).click();
  await choose(dialog(page).getByLabel("Database", { exact: true }), "pubs");
  await dialog(page).getByLabel("Collection").fill("app");
  await dialog(page).getByRole("button", { name: "Next" }).click();
  await expect(changes).toHaveText([/lib\/data\.xml\s*New/, /lib\/extra\.xqm\s*New/, /lib\/util\.xqm\s*New/, /main\.xq\s*New/]);
  await dialog(page).getByRole("button", { name: "Publish 4 files" }).click();
  await expect(page.locator(".statusline")).toContainText("Published 4 files to pubs / app");
  expect(await stored("app/main.xq")).toContain("u:hi()");

  // Exported and imported: the copy publishes to the same places, with
  // nothing new to send.
  await rail(page, "Projects").click();
  const download = page.waitForEvent("download");
  await cards(page).getByRole("button", { name: "Export modlib" }).click();
  const saved = test.info().outputPath("modlib.zip");
  await (await download).saveAs(saved);
  await cards(page).getByRole("button", { name: "Delete modlib" }).click();
  await dialog(page).getByRole("button", { name: "Delete project" }).click();
  await page.getByLabel("Project archive to import").setInputFiles(saved);
  await expect(page.locator(".projects-page .notice")).toHaveText("Imported modlib, with 4 files.");
  await cards(page).getByRole("button", { name: "Open modlib" }).click();
  await expect(tree(page).getByRole("button", { name: "lib" }).getByLabel("Published to a collection")).toBeVisible();
  await panel(page).getByRole("button", { name: "Project modlib" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: /^Publish\s*pubs \/ app/ }).click();
  await expect(dialog(page)).toContainText("Every file is as you last published it.");
  await expect(dialog(page)).toContainText("4 files are unchanged.");
  await dialog(page).getByRole("button", { name: "Cancel" }).click();

  // The folder opened again from disk keeps its targets too.
  await rail(page, "Projects").click();
  await cards(page).getByRole("button", { name: "Delete modlib" }).click();
  await dialog(page).getByRole("button", { name: "Delete project" }).click();
  await page.getByRole("button", { name: "Open folder…" }).click();
  await tree(page).getByRole("button", { name: "lib" }).click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: /^Publish\s*pubs \/ modules/ })).toBeVisible();
  await page.keyboard.press("Escape");

  // Renaming the folder keeps its target; stopping forgets it, and
  // nothing in the database changes.
  await tree(page).getByRole("button", { name: "lib" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Rename…" }).click();
  await dialog(page).getByLabel("Name").fill("modules");
  await dialog(page).getByRole("button", { name: "Rename" }).click();
  await expect(tree(page).getByRole("button", { name: "modules" }).getByLabel("Published to a collection")).toBeVisible();
  await tree(page).getByRole("button", { name: "modules" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Stop publishing" }).click();
  await expect(tree(page).getByRole("button", { name: "modules" }).getByLabel("Published to a collection")).toHaveCount(0);
  expect(JSON.parse((await onDisk(page, "modlib/.urdr-project.json"))!).publish).toMatchObject([{ folder: "", collection: "app" }]);
  expect(await stored("modules/extra.xqm")).toContain("x:one");
  c.close();
});
