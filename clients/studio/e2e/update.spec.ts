// Update queries and transactions in the workbench (work package ST-09):
// a run says how many documents it changed, a tab's transaction saves its
// runs only at Commit and drops them at Roll back, and a write conflict is
// explained in plain words.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { connect, type Client } from "@urdr/client";
import { PASSWORD } from "./server";

let db: Client;

test.beforeAll(async () => {
  db = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  await db.createDatabase("notes");
  await db.createCollection("notes", "c");
});

test.afterAll(() => db?.close());

async function login(page: Page) {
  await page.goto("./");
  await page.evaluate(() => {
    localStorage.removeItem("urdr-studio.tabs");
    localStorage.removeItem("urdr-studio.history");
  });
  await page.reload();
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
}

async function run(page: Page, query: string) {
  const editor = page.getByRole("textbox", { name: "Query" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  await editor.pressSequentially(query);
  await page.keyboard.press("ControlOrMeta+Enter");
}

async function begin(page: Page, database: string) {
  // Begin transaction is in the toolbar's More menu.
  await page.getByRole("button", { name: "More", exact: true }).click();
  await page.getByRole("menuitem", { name: "Begin transaction…" }).click();
  const form = page.getByRole("form", { name: "Begin a transaction" });
  await form.getByLabel("Database").fill(database);
  await form.getByRole("button", { name: "Begin" }).click();
  await expect(bar(page)).toBeVisible();
}

const bar = (page: Page) => page.getByRole("status", { name: "Transaction" });
const results = (page: Page) => page.getByRole("tabpanel", { name: "results" });
const messages = (page: Page) => page.getByRole("tabpanel", { name: "messages" });

test("an update query says how many documents it changed", async ({ page }) => {
  await db.storeDocument("notes", "c/a.xml", "<a/>");
  await db.storeDocument("notes", "c/b.xml", "<a/>");
  await login(page);
  await run(page, "for $d in collection('notes/c') return insert node <b/> into $d/a");
  await expect(results(page)).toHaveText("The query changed 2 documents. The changes are saved.");
  await expect(page.locator(".results-head .chip")).toHaveText("Changed 2 documents");
  expect(await db.retrieveDocumentText("notes", "c/a.xml")).toBe("<a><b/></a>");

  // A query that changes nothing shows no count.
  await run(page, "count(doc('notes/c/a.xml')//b)");
  await expect(page.locator(".result pre")).toHaveText(["1"]);
  await expect(page.locator(".results-head .chip")).toHaveCount(0);
});

test("a transaction saves its runs at Commit and drops them at Roll back", async ({ page }) => {
  await db.storeDocument("notes", "c/t.xml", "<t/>");
  await login(page);

  await begin(page, "notes");
  await expect(bar(page)).toContainText("0 steps · 0 documents changed");
  await run(page, "insert node <x/> into doc('notes/c/t.xml')/t");
  await expect(results(page)).toHaveText("The query changed 1 document in the transaction. Nothing is saved until you commit.");
  await expect(page.locator(".results-head .chip")).toHaveText("Changed 1 document · not committed");
  // The next step sees the first one; nobody else does yet.
  await run(page, "count(doc('notes/c/t.xml')//x)");
  await expect(page.locator(".result pre")).toHaveText(["1"]);
  await expect(bar(page)).toContainText("2 steps · 1 document changed");
  expect(await db.retrieveDocumentText("notes", "c/t.xml")).toBe("<t/>");

  await bar(page).getByRole("button", { name: "Commit" }).click();
  await expect(bar(page)).toHaveCount(0);
  expect(await db.retrieveDocumentText("notes", "c/t.xml")).toBe("<t><x/></t>");

  await begin(page, "notes");
  await run(page, "delete node doc('notes/c/t.xml')//x");
  await expect(bar(page)).toContainText("1 step · 1 document changed");
  await bar(page).getByRole("button", { name: "Roll back" }).click();
  await expect(bar(page)).toHaveCount(0);
  expect(await db.retrieveDocumentText("notes", "c/t.xml")).toBe("<t><x/></t>");
  await page.getByRole("tab", { name: "Messages" }).click();
  await expect(messages(page)).toContainText("Rolled back the transaction on notes");
});

test("a write conflict is explained, and ends the tab's transaction", async ({ page }) => {
  await db.storeDocument("notes", "c/w.xml", "<w/>");
  await login(page);

  // Someone else's open transaction changed the document first.
  const first = await db.begin("notes");
  await first.query("insert node <first/> into doc('notes/c/w.xml')/w");
  await run(page, "insert node <studio/> into doc('notes/c/w.xml')/w");
  await expect(messages(page)).toContainText("urdr:TXN0001");
  await expect(messages(page)).toContainText("Nothing was changed, so it is safe to run the query again.");

  // In a transaction, the conflict rolls the whole transaction back.
  await begin(page, "notes");
  await run(page, "insert node <studio/> into doc('notes/c/w.xml')/w");
  await expect(messages(page)).toContainText("The whole transaction was rolled back and none of its steps were saved.");
  await expect(bar(page)).toHaveCount(0);
  await first.rollback();
  expect(await db.retrieveDocumentText("notes", "c/w.xml")).toBe("<w/>");
});

test("closing a tab with an open transaction asks first and rolls it back", async ({ page }) => {
  await db.storeDocument("notes", "c/close.xml", "<c/>");
  await login(page);
  await page.getByRole("button", { name: "New tab" }).click();
  await begin(page, "notes");
  await run(page, "insert node <x/> into doc('notes/c/close.xml')/c");
  await expect(bar(page)).toContainText("1 step");
  const tab = page.getByRole("tablist", { name: "Queries" }).getByRole("tab").last();
  await expect(tab.getByLabel("Transaction open")).toBeVisible();
  await tab.getByRole("button", { name: /^Close / }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("Closing the tab rolls it back");
  await dialog.getByRole("button", { name: "Roll back and close" }).click();
  await expect(page.getByRole("tablist", { name: "Queries" }).getByRole("tab")).toHaveCount(1);
  // The rollback is sent as the tab closes; a new write sees no conflict.
  await expect.poll(async () => (await db.query("insert node <y/> into doc('notes/c/close.xml')/c")).documentsChanged).toBe(1);
  expect(await db.retrieveDocumentText("notes", "c/close.xml")).toBe("<c><y/></c>");
});
