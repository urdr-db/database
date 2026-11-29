// The browser against a live server: create, browse, preview, upload and
// delete through the UI, and a reader sees no actions they may not take
// (work package ST-04).
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test, type Locator, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";
import { readZip } from "../src/lib/zip";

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

test("previews a long document in blocks and keeps it while the preview is resized", async ({ page }) => {
  const db = await admin();
  const name = `long${Date.now()}`;
  const lines = Array.from({ length: 250 }, (_, i) => `  <p n="${i}">line ${i}</p>`);
  const text = `<body>\n${lines.join("\n")}\n</body>`;
  try {
    await db.createDatabase(name);
    await db.createCollection(name, "texts");
    await db.storeDocument(name, "texts/long.xml", text);
  } finally {
    db.close();
  }
  await login(page);
  await tree(page).getByRole("button", { name }).click();
  await page.getByRole("row", { name: /texts Collection/ }).click();
  await page.getByRole("row", { name: /long\.xml/ }).click();
  const source = preview(page).getByLabel("Source");
  // 252 lines, in blocks of 100 that the browser lays out only in sight;
  // the text is the document's, whole.
  await expect(source.locator(".code-block")).toHaveCount(3);
  expect(await source.textContent()).toBe(text);
  await expect(source.locator(".t-tag").first()).toHaveText("body");
  // Dragging the splitter resizes the preview and leaves its source as it was.
  const marked = await source.evaluate((el) => ((el.firstElementChild as HTMLElement).dataset.seen = "yes"));
  expect(marked).toBe("yes");
  const before = (await preview(page).boundingBox())!.width;
  const box = (await page.getByRole("separator", { name: "Resize the preview" }).boundingBox())!;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  for (let i = 1; i <= 10; i++) await page.mouse.move(box.x + box.width / 2 + i * 8, box.y + box.height / 2);
  await page.mouse.up();
  expect((await preview(page).boundingBox())!.width).toBeLessThan(before - 40);
  await expect(source.locator(".code-block").first()).toHaveAttribute("data-seen", "yes");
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

test("exports a database into a folder, and as a zip where folders cannot be opened", async ({ page, browser }) => {
  const db = await admin();
  try {
    await db.createDatabase("exports");
    await db.createCollection("exports", "letters");
    await db.createCollection("exports", "letters/1750");
    await db.storeDocument("exports", "letters/index.xml", "<letters/>");
    await db.storeDocument("exports", "letters/1750/a:b.xml", '<letter n="1"/>');
    await db.createFullTextIndex("exports", "letters", "words", { units: ["//letter"] });
  } finally {
    db.close();
  }

  // A folder the browser lets Studio write: one in the page's private
  // storage, standing in for the folder the user would pick.
  await page.addInitScript(() => {
    const w = window as unknown as { showDirectoryPicker: () => Promise<FileSystemDirectoryHandle>; picked?: FileSystemDirectoryHandle };
    w.showDirectoryPicker = async () => {
      const root = await navigator.storage.getDirectory();
      w.picked = await root.getDirectoryHandle(`export-${Date.now()}`, { create: true });
      return w.picked;
    };
  });
  await login(page);
  await tree(page).getByRole("button", { name: "exports" }).click();
  await (await more(listing(page))).filter({ hasText: "Export to folder…" }).click();
  const done = page.getByRole("status").filter({ hasText: "Exported" });
  await expect(done).toContainText("Exported 2 documents, 0 binary resources and 2 collections");
  await expect(done).toContainText("with 1 full-text or range index, which an import declares again");
  await expect(done).toContainText("1 name was written another way");
  const written = await page.evaluate(async () => {
    const out: Record<string, string> = {};
    const walk = async (dir: FileSystemDirectoryHandle, at: string) => {
      for await (const h of (dir as unknown as { values(): AsyncIterable<FileSystemHandle> }).values()) {
        const path = at ? `${at}/${h.name}` : h.name;
        if (h.kind === "directory") await walk(h as FileSystemDirectoryHandle, path);
        else out[path] = await (await (h as FileSystemFileHandle).getFile()).text();
      }
    };
    await walk((window as unknown as { picked: FileSystemDirectoryHandle }).picked, "");
    return out;
  });
  expect(Object.keys(written).sort()).toEqual(["letters/1750/a%3Ab.xml", "letters/index.xml", "urdr-export.json"]);
  expect(written["letters/1750/a%3Ab.xml"]).toBe('<letter n="1"/>');
  const manifest = JSON.parse(written["urdr-export.json"]!);
  expect(manifest.database).toBe("exports");
  expect(manifest.resources.map((r: { path: string }) => r.path).sort()).toEqual(["letters/1750/a:b.xml", "letters/index.xml"]);
  expect(manifest.indexes[0].full_text[0].name).toBe("words");

  // A folder that is not empty is refused.
  await page.evaluate(async () => {
    const w = window as unknown as { showDirectoryPicker: () => Promise<FileSystemDirectoryHandle>; picked: FileSystemDirectoryHandle };
    const used = w.picked;
    w.showDirectoryPicker = async () => used;
  });
  await (await more(listing(page))).filter({ hasText: "Export to folder…" }).click();
  await expect(page.getByRole("alert")).toContainText("is not empty. Export into a new or empty folder.");

  // Without folders, as in Firefox and Safari: a zip download, of one
  // collection, holding one folder named after it.
  const context = await browser.newContext();
  const zipPage = await context.newPage();
  await zipPage.addInitScript(() => {
    (window as unknown as { showDirectoryPicker?: unknown }).showDirectoryPicker = undefined;
  });
  try {
    await login(zipPage);
    await tree(zipPage).getByRole("button", { name: "exports" }).click();
    await zipPage.getByRole("row", { name: /letters Collection/ }).click();
    const download = zipPage.waitForEvent("download");
    await (await more(listing(zipPage))).filter({ hasText: "Export as zip" }).click();
    const file = await download;
    await expect(zipPage.getByRole("status").filter({ hasText: "Exported" })).toContainText("to exports-letters.zip");
    expect(file.suggestedFilename()).toBe("exports-letters.zip");
    const dir = mkdtempSync(join(tmpdir(), "urdr-export-zip-"));
    try {
      const path = join(dir, "export.zip");
      await file.saveAs(path);
      const entries = await readZip(new Uint8Array(readFileSync(path)));
      const files = entries.filter((e) => !e.path.endsWith("/"));
      expect(files.map((e) => e.path).sort()).toEqual([
        "exports-letters/1750/a%3Ab.xml",
        "exports-letters/index.xml",
        "exports-letters/urdr-export.json",
      ]);
      const zipped = JSON.parse(new TextDecoder().decode(files.find((e) => e.path.endsWith("urdr-export.json"))!.data));
      expect(zipped.collection).toBe("letters");

      // Unpacked, Upload folder takes it back, with its full-text index.
      for (const e of files) {
        const to = join(dir, ...e.path.split("/"));
        mkdirSync(join(to, ".."), { recursive: true });
        writeFileSync(to, e.data);
      }
      const back = await admin();
      try {
        await back.createDatabase("exports-back");
        await back.createCollection("exports-back", "letters");
      } finally {
        back.close();
      }
      await zipPage.getByRole("button", { name: "Refresh databases" }).click();
      await tree(zipPage).getByRole("button", { name: "exports-back" }).click();
      await zipPage.getByRole("row", { name: /letters Collection/ }).click();
      await zipPage.getByLabel("Upload a folder").setInputFiles(join(dir, "exports-letters"));
      const imported = zipPage.getByRole("status").filter({ hasText: "Imported exports-letters" });
      await expect(imported).toContainText("stored 2 documents");
      await expect(imported).toContainText("declared 1 full-text or range index from the export");
      const check = await admin();
      try {
        expect((await check.listIndexes("exports-back", "letters"))[0]?.fullText.map((f) => f.name)).toEqual(["words"]);
        expect(await check.retrieveDocumentText("exports-back", "letters/1750/a:b.xml")).toBe('<letter n="1"/>');
      } finally {
        check.close();
      }
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  } finally {
    await context.close();
  }
});
