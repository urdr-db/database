// Studio's own request log (Studio 0.1.1): every request with how it
// ended, the failed ones on their own, a query opened again from the log,
// and the latest on Home. Then the server's own log, which administrators
// read beside it.
import { expect, test, type Page } from "@playwright/test";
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

const rail = (page: Page, name: string) => page.getByRole("navigation", { name: "Main" }).getByRole("button", { name, exact: true });

async function run(page: Page, query: string) {
  await rail(page, "Query").click();
  const editor = page.getByRole("textbox", { name: "Query" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  await editor.pressSequentially(query);
  await page.keyboard.press("ControlOrMeta+Enter");
}

test("logs every request Studio sends, and how it ended", async ({ page }) => {
  await login(page);
  await run(page, "(1 to 3) ! (. * 7)");
  await expect(page.locator(".result pre")).toHaveCount(3);
  await run(page, "1 +");
  await expect(page.getByRole("alert")).toBeVisible();

  await rail(page, "Logs").click();
  const rows = page.getByRole("table").getByRole("row");
  await expect(rows.filter({ hasText: "Log in" })).toContainText("admin at localhost");
  const ok = rows.filter({ hasText: "(1 to 3) ! (. * 7)" });
  await expect(ok).toContainText("Run query");
  await expect(ok).toContainText("3 items");
  const failed = rows.filter({ hasText: "1 +" });
  await expect(failed).toContainText("XPST0003");

  // Failed requests on their own.
  await page.getByRole("radio", { name: "Failed" }).click();
  await expect(page.getByRole("table").getByRole("row")).toHaveCount(2);
  await page.getByRole("radio", { name: "All" }).click();

  // A logged query opens again in a new tab.
  await ok.click({ button: "right" });
  await page.getByRole("menu").getByRole("menuitem", { name: "Open in a new query" }).click();
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText("(1 to 3) ! (. * 7)");

  // Home shows the latest.
  await page.getByRole("button", { name: "Home" }).click();
  const activity = page.getByRole("region", { name: "Activity" });
  await expect(activity).toContainText("XPST0003 · Run query");
  await activity.getByRole("button", { name: "Open logs" }).click();
  await page.getByRole("button", { name: "Clear" }).click();
  await expect(page.getByText("Requests Studio sends appear here.")).toBeVisible();
});

test("shows the server's own log to administrators", async ({ page }) => {
  await login(page);
  await run(page, "count((1 to 5)[. > 2])");
  await expect(page.locator(".result pre")).toHaveText("3");

  await rail(page, "Logs").click();
  await page.getByRole("radio", { name: "Server" }).click();
  await expect(page.getByText(/kept by the server/)).toBeVisible();
  const rows = page.getByRole("table").getByRole("row");
  // The editor's live checks are in the server's log too, as Explain.
  const query = rows.filter({ hasText: "count((1 to 5)[. > 2])" }).filter({ hasText: "Run query" });
  await expect(query).toContainText("admin");
  await expect(query).toContainText("Run query");
  await expect(query).toContainText("1 item");
  await expect(rows.filter({ hasText: "Log in" }).first()).toContainText(/from (127\.0\.0\.1|::1)/);

  // New requests show up while the page is open.
  await rail(page, "Query").click();
  await run(page, "2 *");
  await expect(page.getByRole("alert")).toBeVisible();
  await rail(page, "Logs").click();
  await page.getByRole("radio", { name: "Server" }).click();
  await expect(rows.filter({ hasText: "2 *" }).filter({ hasText: "Run query" })).toContainText("XPST0003", { timeout: 10_000 });

  // A call to the HTTP API shows its method, path and status.
  const auth = `Basic ${Buffer.from(`admin:${PASSWORD}`).toString("base64")}`;
  const listed = await page.request.get(`https://localhost:${process.env.URDR_PORT}/v1/databases`, { headers: { Authorization: auth } });
  expect(listed.status()).toBe(200);
  await rail(page, "Logs").click();
  await page.getByRole("radio", { name: "Server" }).click();
  await expect(rows.filter({ hasText: "GET /v1/databases → 200" })).toContainText("admin", { timeout: 10_000 });

  // A logged query opens again from the server's log too.
  await query.click({ button: "right" });
  await page.getByRole("menu").getByRole("menuitem", { name: "Open in a new query" }).click();
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText("count((1 to 5)[. > 2])");
});

test("shows the server's metrics to administrators", async ({ page }) => {
  await login(page);
  await run(page, "count((1 to 9)[. > 4])");
  await expect(page.locator(".result pre")).toHaveText("5");

  await rail(page, "Logs").click();
  await page.getByRole("radio", { name: "Metrics" }).click();
  await expect(page.getByText("What the server has counted since it started")).toBeVisible();
  const summary = page.getByLabel("Summary");
  await expect(summary).toContainText(/Urdr \d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?, up/);
  await expect(summary).toContainText(/\d+ open now/);
  const kinds = page.getByRole("table", { name: "Requests by kind" }).getByRole("row");
  await expect(kinds.filter({ hasText: "Run query" })).toBeVisible();
  await expect(kinds.filter({ hasText: "Log in" })).toBeVisible();
  // The log's own controls hide meanwhile.
  await expect(page.getByRole("button", { name: "Download" })).toBeHidden();
  await page.getByRole("radio", { name: "Studio" }).click();
  await expect(page.getByRole("button", { name: "Download" })).toBeVisible();
});
