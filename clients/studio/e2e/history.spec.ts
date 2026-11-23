// The browser's Back and Forward buttons move through Studio (decision
// `studio-history`): its pages, Browse's databases and collections, and
// guide pages are kept in the address's hash. A document previewed in
// Browse replaces the entry instead of adding one, and an address that
// names a place opens there after the login.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";

async function logIn(page: Page) {
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
}

const rail = (page: Page, name: string) => page.getByRole("navigation", { name: "Main" }).getByRole("button", { name, exact: true });
const current = (page: Page, name: string) => expect(rail(page, name)).toHaveAttribute("aria-current", "page");

test("Back and Forward move between pages, collections and guide pages", async ({ page }) => {
  const setup = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  // Left from an earlier run of this test, when it is repeated.
  if ((await setup.listDatabases()).includes("history-shelf")) await setup.dropDatabase("history-shelf");
  await setup.createDatabase("history-shelf");
  await setup.createCollection("history-shelf", "books");
  await setup.storeDocument("history-shelf", "books/one.xml", "<book>one</book>");
  await setup.storeDocument("history-shelf", "books/two.xml", "<book>two</book>");
  await setup.close();

  await page.goto("./");
  await logIn(page);
  await current(page, "Home");
  await expect(page).toHaveURL(/#\/home$/);

  await rail(page, "Query").click();
  await expect(page).toHaveURL(/#\/query$/);
  await rail(page, "Browse").click();
  const tree = page.getByRole("tree", { name: "Databases" });
  await tree.getByRole("button", { name: "history-shelf" }).click();
  await expect(page).toHaveURL(/#\/browse\/history-shelf$/);
  await page.getByRole("row", { name: /books Collection/ }).click();
  await expect(page).toHaveURL(/#\/browse\/history-shelf\/books$/);
  // Previewing documents changes the entry, not the number of entries.
  await page.getByRole("row", { name: /one\.xml/ }).click();
  await page.getByRole("row", { name: /two\.xml/ }).click();
  await expect(page).toHaveURL(/#\/browse\/history-shelf\/books\?doc=two\.xml$/);
  await rail(page, "Guides").click();
  await expect(page).toHaveURL(/#\/guides\/[\w.-]+\.md$/);
  const article = page.locator("article.guide-text");
  const first = await article.getByRole("heading", { level: 1 }).textContent();
  await page.getByRole("navigation", { name: "Guide pages" }).getByRole("button", { name: "Studio" }).click();
  await expect(article.getByRole("heading", { level: 1 })).toHaveText(/Studio/);
  await expect(page).toHaveURL(/#\/guides\/studio\.md$/);

  // Back, step by step.
  await page.goBack();
  await expect(article.getByRole("heading", { level: 1 })).toHaveText(first!);
  await page.goBack();
  await current(page, "Browse");
  await expect(page.getByRole("region", { name: "Preview" })).toContainText("two");
  await page.goBack();
  await current(page, "Browse");
  await expect(page).toHaveURL(/#\/browse\/history-shelf$/);
  await expect(page.getByRole("row", { name: /books Collection/ })).toBeVisible();
  await page.goBack();
  await current(page, "Query");
  await page.goBack();
  await current(page, "Home");

  // And Forward again.
  await page.goForward();
  await current(page, "Query");
  await page.goForward();
  await page.goForward();
  await current(page, "Browse");
  await expect(page).toHaveURL(/#\/browse\/history-shelf\/books\?doc=two\.xml$/);
  await expect(page.getByRole("region", { name: "Preview" })).toContainText("two");

  // A reload logs in again with the tab's kept token and reopens the
  // place the address names.
  await page.reload();
  await current(page, "Browse");
  await expect(page.getByRole("region", { name: "Preview" })).toContainText("two");
  await expect(page).toHaveURL(/#\/browse\/history-shelf\/books\?doc=two\.xml$/);

  // Right after arriving, a click is a new place, with its own entry.
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "history-shelf" }).click();
  await expect(page).toHaveURL(/#\/browse\/history-shelf$/);
  await page.goBack();
  await expect(page).toHaveURL(/#\/browse\/history-shelf\/books\?doc=two\.xml$/);
  await expect(page.getByRole("region", { name: "Preview" })).toContainText("two");
});
