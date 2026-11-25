// The browser against a live server: create, browse, preview, upload and
// delete through the UI, and a reader sees no actions they may not take
// (work package ST-04).
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test, type Locator, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";

async function login(page: Page, user = "admin", password = PASSWORD) {
  await page.goto("./");
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill(user);
  await page.getByLabel("Password", { exact: true }).fill(password);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByRole("button", { name: "Browse", exact: true }).click();
}

/** The server as admin, from Node, to set things up. */
function admin() {
  return connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
}

const tree = (page: Page) => page.getByRole("tree", { name: "Databases" });
const dialog = (page: Page) => page.getByRole("dialog");
const listing = (page: Page) => page.getByRole("region", { name: "Collection" });
const preview = (page: Page) => page.getByRole("region", { name: "Preview" });
/** Opens a panel's ⋯ menu and returns its items. */
async function more(panel: Locator) {
  await panel.getByRole("button", { name: "More" }).click();
  return panel.page().getByRole("menu", { name: "More" }).getByRole("menuitem");
}

test("creates, browses, previews, uploads and deletes", async ({ page }) => {
  await login(page);

  // A database and a collection in it.
  await page.getByRole("button", { name: "New database" }).click();
  await dialog(page).getByLabel("Name").fill("letters");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(tree(page).getByRole("button", { name: "letters" })).toBeVisible();
  await expect(page.getByRole("navigation", { name: "Path" })).toHaveText("letters");
  await page.getByRole("button", { name: "New collection" }).click();
  await dialog(page).getByLabel("Name").fill("1750");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await page.getByRole("row", { name: /1750 Collection/ }).click();
  await expect(page.getByRole("navigation", { name: "Path" })).toHaveText("letters/1750");
  // The head bar is the editor's toolbar: where it is first, then
  // text-only buttons with ⋯ the only icon and Upload the one primary
  // (docs/studio/design.md, Browse).
  await expect(listing(page).locator(".listing-bar .tools .btn")).toHaveText(["", "Query", "New collection", "Upload"]);
  await expect(listing(page).locator(".listing-bar .tools .btn svg")).toHaveCount(1);
  await expect(listing(page).locator(".listing-bar .btn.primary")).toHaveText("Upload");

  // Upload two documents; anything that is not XML is refused.
  await page.getByLabel("Upload documents").setInputFiles([
    { name: "b.xml", mimeType: "application/xml", buffer: Buffer.from('<letter n="2"><to>Haller</to></letter>') },
    { name: "a.xml", mimeType: "application/xml", buffer: Buffer.from('<letter n="1"><to>Gessner</to></letter>') },
  ]);
  await expect(page.getByText("Stored 2 documents.")).toBeVisible();
  const rows = page.getByRole("table").getByRole("row");
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(1)).toContainText("a.xml");
  await expect(rows.nth(2)).toContainText("b.xml");
  await expect(page.getByText("2 documents · 0 sub-collections")).toBeVisible();
  await page.getByLabel("Upload documents").setInputFiles([{ name: "notes.txt", mimeType: "text/plain", buffer: Buffer.from("x") }]);
  await expect(page.getByRole("alert")).toContainText("only XML documents, schemas, stylesheets and XQuery or XPath files can be uploaded");

  // The preview shows the source, highlighted.
  await rows.nth(1).click();
  const preview = page.getByRole("region", { name: "Preview" });
  await expect(preview.getByLabel("Source")).toHaveText('<letter n="1"><to>Gessner</to></letter>');
  await expect(preview.locator(".t-tag").first()).toHaveText("letter");
  await expect(preview).toContainText("/letters/1750/a.xml");

  // Its bar: Query, and Edit as the main verb; the rest is in ⋯.
  await expect(preview.locator(".preview-bar .tools .btn")).toHaveText(["", "Query", "Edit"]);
  await expect(await more(preview)).toHaveText([
    "Use as query context",
    "Bind to $doc in a new query",
    "Transform with XSLT",
    "Check against schema…",
    "Add to project…",
    /^Copy path/,
    "Copy as doc()",
    "Download",
    "Delete…",
  ]);
  await page.keyboard.press("Escape");

  // Query opens a query tab with the document as context.
  await preview.getByRole("button", { name: "Query", exact: true }).click();
  await expect(page.getByRole("button", { name: /^Context letters \/ 1750\/a\.xml/ })).toBeVisible();
  await page.getByRole("button", { name: /^Run/ }).click();
  await expect(page.locator(".result pre")).toHaveText(['<letter n="1"><to>Gessner</to></letter>']);

  // Delete a document, then drop the collection.
  // The browser kept its place.
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await expect(page.getByRole("navigation", { name: "Path" })).toHaveText("letters/1750");
  await page.getByRole("row", { name: /b\.xml/ }).click();
  await (await more(preview)).filter({ hasText: "Delete…" }).click();
  await dialog(page).getByRole("button", { name: "Delete" }).click();
  await expect(rows).toHaveCount(2);
  await (await more(listing(page))).filter({ hasText: "Drop collection…" }).click();
  await dialog(page).getByRole("button", { name: "Drop" }).click();
  await expect(page.getByRole("navigation", { name: "Path" })).toHaveText("letters");
  await expect(page.getByText("This database has no collections yet.")).toBeVisible();
});

test("a reader sees no actions they may not take", async ({ page }) => {
  const db = await admin();
  try {
    await db.createDatabase("shelf");
    await db.createCollection("shelf", "open");
    await db.createCollection("shelf", "closed");
    await db.storeDocument("shelf", "open/1.xml", "<book/>");
    await db.createDatabase("hidden");
    await db.createUser("reader", "a reader's password");
    await db.grant({ user: "reader" }, { privilege: "read", database: "shelf", collection: "open" });
    await db.grant({ user: "reader" }, { privilege: "write", database: "shelf", collection: "closed" });
  } finally {
    db.close();
  }
  await login(page, "reader", "a reader's password");
  await expect(tree(page).getByRole("button")).toHaveText(["shelf"]);
  await expect(page.getByRole("button", { name: "New database" })).toHaveCount(0);

  // Read only: no upload, new collection, drop or delete.
  await tree(page).getByRole("button", { name: "shelf" }).click();
  await expect(page.getByRole("button", { name: "New collection" })).toHaveCount(0);
  await expect((await more(listing(page))).filter({ hasText: /^(Drop|New|Upload|Back up|Compact)/ })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.getByRole("row", { name: /open Collection/ }).click();
  await expect(page.getByRole("button", { name: /^Upload/ })).toHaveCount(0);
  await expect((await more(listing(page))).filter({ hasText: /^(Drop|New|Upload)/ })).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.getByRole("row", { name: /1\.xml/ }).click();
  await expect(preview(page).getByLabel("Source")).toHaveText("<book/>");
  await expect(preview(page).getByRole("button", { name: "Query", exact: true })).toBeVisible();
  await expect((await more(preview(page))).filter({ hasText: "Delete…" })).toHaveCount(0);
  await page.keyboard.press("Escape");

  // Write on a collection allows uploads and new sub-collections there,
  // but dropping it needs manage on the database.
  await page.getByRole("button", { name: "shelf", exact: true }).click();
  await page.getByRole("row", { name: /closed Collection/ }).click();
  await expect(page.getByRole("button", { name: "Upload", exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: "New collection" })).toBeVisible();
  const items = await more(listing(page));
  await expect(items.filter({ hasText: "Upload folder…" })).toBeVisible();
  await expect(items.filter({ hasText: "Drop collection…" })).toHaveCount(0);
});

test("uploads a folder into the open collection, and again to update it", async ({ page }) => {
  const dir = mkdtempSync(join(tmpdir(), "urdr-folder-"));
  const folder = join(dir, "letters");
  try {
    mkdirSync(join(folder, "1750"), { recursive: true });
    writeFileSync(join(folder, "index.xml"), "<letters/>");
    writeFileSync(join(folder, "letters.xsd"), '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"/>');
    writeFileSync(join(folder, "count.xq"), "count(collection())");
    writeFileSync(join(folder, "notes.txt"), "not stored");
    writeFileSync(join(folder, "1750", "a.xml"), '<letter n="1"/>');
    writeFileSync(join(folder, "1750", "broken.xml"), "<letter>");
    const db = await admin();
    try {
      await db.createDatabase("folder-import");
      await db.createCollection("folder-import", "corpus");
    } finally {
      db.close();
    }

    await login(page);
    await tree(page).getByRole("button", { name: "folder-import" }).click();
    // A folder goes into a collection, not a database's top level.
    await expect((await more(listing(page))).filter({ hasText: "Upload folder…" })).toHaveCount(0);
    await page.keyboard.press("Escape");
    await page.getByRole("row", { name: /corpus Collection/ }).click();
    await page.getByLabel("Upload a folder").setInputFiles(folder);

    const alert = page.getByRole("alert");
    await expect(alert).toContainText("Imported letters: stored 4 documents");
    await expect(alert).toContainText("created 1 collection");
    await expect(alert).toContainText("skipped 1 file that is not XML, a schema, a stylesheet or a query");
    await expect(alert).toContainText("1 file failed. 1750/broken.xml:");
    // The folder's contents, not the folder, are in the collection.
    const rows = page.getByRole("table").getByRole("row");
    await expect(rows.filter({ hasText: "count.xq" })).toHaveCount(1);
    await expect(rows.filter({ hasText: "letters.xsd" })).toHaveCount(1);
    await expect(rows.filter({ hasText: "index.xml" })).toHaveCount(1);
    await expect(page.getByRole("row", { name: /1750 Collection/ })).toBeVisible();

    // The skipped file can be stored too, byte for byte (decision
    // `import-all-files`).
    await alert.getByRole("button", { name: "Store the 1 skipped file too" }).click();
    await expect(page.getByRole("status").filter({ hasText: "Imported letters" })).toContainText("Imported letters: stored 1 document");
    await expect(rows.filter({ hasText: "notes.txt" })).toHaveCount(1);

    // Again, with the broken file fixed: nothing new is created.
    writeFileSync(join(folder, "1750", "broken.xml"), '<letter n="2"/>');
    await page.getByLabel("Upload a folder").setInputFiles(folder);
    const done = page.getByRole("status").filter({ hasText: "Imported letters" });
    await expect(done).toContainText("Imported letters: stored 5 documents");
    await expect(done).not.toContainText("created");
    const check = await admin();
    try {
      const listing = await check.listCollection("folder-import", "corpus");
      expect(listing.resources.find((r) => r.name === "count.xq")?.kind).toBe("binary");
      expect(listing.resources.find((r) => r.name === "notes.txt")?.kind).toBe("binary");
      const n = await check.queryJson('collection("folder-import/corpus/1750")/letter/@n/string()');
      expect([...n].sort()).toEqual(["1", "2"]);
    } finally {
      check.close();
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("makes a new document of any kind Studio edits in the open collection", async ({ page }) => {
  const db = await admin();
  // A fresh database each run, so the documents made here are new.
  const name = `drafts${Date.now()}`;
  await db.createDatabase(name);
  await db.createCollection(name, "notes");
  await login(page);
  await tree(page).getByRole("button", { name }).click();
  await page.getByRole("row", { name: /notes Collection/ }).click();

  // An XML document opens in a document tab, stored as XML.
  await (await more(listing(page))).filter({ hasText: "New document…" }).click();
  await expect(dialog(page).getByRole("radiogroup", { name: "Kind" }).getByRole("radio", { name: "XML" })).toHaveAttribute("aria-checked", "true");
  await dialog(page).getByLabel("Name").fill("first");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("textbox", { name: "Document" })).toContainText("<root/>");
  expect(await db.retrieveDocumentText(name, "notes/first.xml")).toContain("<root/>");

  // A query is stored as written, and opens in a tab that runs it.
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await (await more(listing(page))).filter({ hasText: "New document…" }).click();
  await dialog(page).getByLabel("Name").fill("count");
  await dialog(page).getByRole("radiogroup", { name: "Kind" }).getByRole("radio", { name: "XQuery", exact: true }).click();
  await expect(dialog(page)).toContainText("Saved as count.xq");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("textbox", { name: "Query" })).toContainText('xquery version "3.1";');
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await expect(page.getByRole("row", { name: /count\.xq/ })).toBeVisible();
  await expect(page.getByRole("row", { name: /first\.xml/ })).toBeVisible();
});
