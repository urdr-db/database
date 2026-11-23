// The browser against a live server: create, browse, preview, upload and
// delete through the UI, and a reader sees no actions they may not take
// (work package ST-04).
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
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

  // "Query this document" opens a query tab with the document as context.
  await preview.getByRole("button", { name: "Query this document" }).click();
  await expect(page.getByRole("button", { name: /^Context letters \/ 1750\/a\.xml/ })).toBeVisible();
  await page.getByRole("button", { name: /^Run/ }).click();
  await expect(page.locator(".result pre")).toHaveText(['<letter n="1"><to>Gessner</to></letter>']);

  // Delete a document, then drop the collection.
  // The browser kept its place.
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await expect(page.getByRole("navigation", { name: "Path" })).toHaveText("letters/1750");
  await page.getByRole("row", { name: /b\.xml/ }).click();
  await page.getByRole("button", { name: "Delete document" }).click();
  await dialog(page).getByRole("button", { name: "Delete" }).click();
  await expect(rows).toHaveCount(2);
  await page.getByRole("button", { name: "Drop collection" }).click();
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
  await expect(page.getByRole("button", { name: "Drop database" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "New collection" })).toHaveCount(0);
  await page.getByRole("row", { name: /open Collection/ }).click();
  await expect(page.getByRole("button", { name: "Upload" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Drop collection" })).toHaveCount(0);
  await page.getByRole("row", { name: /1\.xml/ }).click();
  await expect(page.getByRole("region", { name: "Preview" }).getByLabel("Source")).toHaveText("<book/>");
  await expect(page.getByRole("button", { name: "Delete document" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Query this document" })).toBeVisible();

  // Write on a collection allows uploads and new sub-collections there,
  // but dropping it needs manage on the database.
  await page.getByRole("button", { name: "shelf", exact: true }).click();
  await page.getByRole("row", { name: /closed Collection/ }).click();
  await expect(page.getByRole("button", { name: "Upload" })).toBeVisible();
  await expect(page.getByRole("button", { name: "New collection" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Drop collection" })).toHaveCount(0);
});
