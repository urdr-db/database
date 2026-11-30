// Studio against a live server: log in, run a query, cancel a long one, show
// an error at its span, switch themes and keep no password (work package ST-03).
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";

const address = () => `localhost:${process.env.URDR_PORT}`;

async function login(page: Page, password = PASSWORD) {
  await page.goto("./");
  await page.getByLabel("Address").fill(address());
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(password);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
}

/** Replaces the editor's text. */
async function type(page: Page, query: string) {
  // Studio opens on Home; the rail's Query button opens the workbench.
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
  const editor = page.getByRole("textbox", { name: "Query" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  await editor.pressSequentially(query);
}

test("a wrong password is refused with the server's message", async ({ page }) => {
  await login(page, "not the password");
  await expect(page.getByRole("alert")).toContainText("AUTH0001");
  await expect(page.getByRole("heading", { name: "Connect to a server" })).toBeVisible();
});

test("logs in and runs a query with highlighted results", async ({ page }) => {
  await login(page);
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  await type(page, 'for $n in 1 to 3 return <sq n="{$n}">{$n * $n}</sq>');
  await page.getByRole("button", { name: /^Run/ }).click();
  const items = page.locator(".result pre");
  await expect(items).toHaveCount(3);
  await expect(items.nth(2)).toHaveText('<sq n="3">9</sq>');
  await expect(items.nth(0).locator(".t-tag").first()).toHaveText("sq");
  await expect(page.getByRole("status")).toContainText("Done in");

  // Ctrl+Enter runs too, and the history keeps both runs' text once.
  await type(page, "(1, 2) ! (. * 10)");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(items).toHaveCount(2);
  await expect(items.nth(1)).toHaveText("20");
  // (The other button in the panel is Clear.)
  await expect(page.getByRole("complementary", { name: "History" }).getByRole("button", { name: /^(?!Clear$|Collapse History$)/ })).toHaveCount(2);
});

test("shows the first items and loads the rest on request", async ({ page }) => {
  await login(page);
  await type(page, "1 to 250");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.getByText("Showing 100 of 250")).toBeVisible();
  await expect(page.locator(".result")).toHaveCount(100);
  await page.getByRole("button", { name: "Load all" }).click();
  await expect(page.locator(".result")).toHaveCount(250);
});

test("shows the start of a long item and the rest on request", async ({ page }) => {
  await login(page);
  // Whole documents as results, as a full-text search over a collection
  // returns them: each far longer than Studio colours at first.
  await type(page, 'for $d in 1 to 3 return <doc n="{$d}">{(1 to 2000) ! <p n="{.}">voda vodní {.}</p>}</doc>');
  await page.keyboard.press("ControlOrMeta+Enter");
  const items = page.locator(".result");
  await expect(items).toHaveCount(3);
  await expect(items.first().getByText(/^Showing the first [\d,.\s]+ of [\d,.\s]+ characters\.$/)).toBeVisible();
  await expect(items.first().locator("pre")).not.toContainText('<p n="2000">');
  await items.first().getByRole("button", { name: "Show all" }).click();
  await expect(items.first().locator("pre")).toContainText('<p n="2000">voda vodní 2000</p>');
  await expect(items.nth(1).locator("pre")).not.toContainText('<p n="2000">');
  await items.first().getByRole("button", { name: "Show less" }).click();
  await expect(items.first().locator("pre")).not.toContainText('<p n="2000">');
});

test("cancels a long query", async ({ page }) => {
  await login(page);
  await type(page, "sum(for $i in 1 to 2000000000 return $i * $i)");
  await page.keyboard.press("ControlOrMeta+Enter");
  const cancel = page.getByRole("button", { name: /^Cancel/ });
  await expect(cancel).toBeVisible();
  await cancel.click();
  await expect(page.getByRole("status")).toHaveText("Cancelled");
  await expect(page.getByRole("button", { name: /^Run/ })).toBeVisible();
  // The connection is still usable.
  await type(page, "1 + 1");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".result pre")).toHaveText(["2"]);
});

test("shows an error at its span", async ({ page }) => {
  await login(page);
  await type(page, "let $x := 1\nreturn $y + 1");
  await page.keyboard.press("ControlOrMeta+Enter");
  const alert = page.getByRole("alert");
  await expect(alert).toContainText("XPST0008");
  // The span covers the variable's name.
  await expect(alert).toContainText("line 2, column 9");
  await expect(page.locator(".cm-lintRange-error")).toHaveText("y");
  // Clicking the place in Messages moves the cursor there.
  await page.getByRole("button", { name: "line 2, column 9" }).click();
  await expect(page.getByText("Ln 2, Col 9")).toBeVisible();
});

test("explains a query without running it", async ({ page }) => {
  await login(page);
  await type(page, "1 to 3");
  await page.getByRole("button", { name: "Explain" }).click();
  await expect(page.locator(".plan")).not.toBeEmpty();
  await expect(page.getByRole("tab", { name: "Plan" })).toHaveAttribute("aria-selected", "true");
});

test("switches themes and keeps the choice", async ({ page }) => {
  await page.emulateMedia({ colorScheme: "light" });
  await login(page);
  const html = page.locator("html");
  await expect(html).toHaveAttribute("data-theme", "light");
  await page.getByRole("button", { name: "Theme: System" }).click();
  await expect(html).toHaveAttribute("data-theme", "light");
  await page.getByRole("button", { name: "Theme: Light" }).click();
  await expect(html).toHaveAttribute("data-theme", "dark");
  const bg = await page.locator("body").evaluate((b) => getComputedStyle(b).backgroundColor);
  expect(bg).toBe("rgb(9, 16, 13)");
  await page.reload();
  await expect(html).toHaveAttribute("data-theme", "dark");
  // Following the system again.
  await page.emulateMedia({ colorScheme: "dark" });
  await page.getByRole("button", { name: "Theme: Dark" }).click();
  await expect(html).toHaveAttribute("data-theme", "dark");
  await page.emulateMedia({ colorScheme: "light" });
  await expect(html).toHaveAttribute("data-theme", "light");
});

test("never keeps a password in the browser's storage", async ({ page }) => {
  // Studio 0.1.0 could save a password with a server; it is deleted on load.
  await page.goto("./");
  await page.evaluate((address) => {
    const old = [{ name: "Old", address, user: "admin", password: "kept-in-plain-text", lastUsed: 1 }];
    localStorage.setItem("urdr-studio.servers", JSON.stringify(old));
  }, address());
  await page.reload();
  await expect(page.getByLabel("Password", { exact: true })).toHaveValue("");
  await expect(page.getByText("Remember password")).toHaveCount(0);
  const stored = () => page.evaluate(() => localStorage.getItem("urdr-studio.servers") ?? "");
  expect(await stored()).not.toContain("kept-in-plain-text");
  expect(JSON.parse(await stored())).toEqual([{ name: "Old", address: address(), user: "admin", color: "#0f6b55", lastUsed: 1 }]);

  // Connecting saves the server again, still without the password.
  await login(page);
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  expect(await stored()).not.toContain("password");
});

test("every server has a colour that marks the title bar", async ({ page }) => {
  await page.goto("./");
  await page.evaluate(() => localStorage.removeItem("urdr-studio.servers"));
  await page.reload();
  const colours = page.getByRole("radiogroup", { name: "Colour" }).getByRole("radio");
  await expect(colours).toHaveCount(6);
  // One is always picked.
  await expect(page.getByRole("radio", { checked: true })).toHaveCount(1);
  await page.getByRole("radio", { name: "Plum" }).click();
  await expect(page.getByRole("radio", { name: "Plum" })).toBeChecked();
  await page.getByLabel("Address").fill(address());
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Server label").fill("Test server");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  await expect(page.locator(".titlebar").getByText("Urðr", { exact: true })).toBeVisible();
  // The address sits in the status line, with the saved name on hover.
  const status = page.locator(".statusline");
  await expect(status.getByText(address(), { exact: true })).toBeVisible();
  await expect(status.locator(".server")).toHaveAttribute("title", "Test server");
  await expect(status.locator(".dot")).toHaveAttribute("style", /--server: #8a3fa0/);
  await expect(page.locator(".titlebar")).not.toContainText(address());
  // The logo goes home; it does not disconnect.
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("button", { name: "Home" }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  const saved = JSON.parse(await page.evaluate(() => localStorage.getItem("urdr-studio.servers") ?? "[]"));
  expect(saved[0]).toMatchObject({ name: "Test server", color: "#8a3fa0" });
});

test("opens on Home, which leads to the next step", async ({ page }) => {
  await page.goto("./");
  await page.evaluate(() => localStorage.setItem("urdr-studio.history", JSON.stringify(["1 + 2"])));
  await login(page);
  await expect(page.getByRole("heading", { name: /^Good (morning|afternoon|evening), admin$/ })).toBeVisible();
  await expect(page.getByRole("region", { name: "Databases" })).toBeVisible();
  await expect(page.locator(".home .hello .sub")).toContainText("signed in with the admin role");
  // An administrator's Server band holds the server's own numbers, read
  // once, and the database tiles say when each was last backed up.
  const band = page.getByRole("region", { name: "Server", exact: true });
  await expect(band).toContainText("Connections");
  await expect(band).toContainText("Disk");
  await band.getByRole("button", { name: "Refresh" }).click();
  await expect(band.getByRole("button", { name: "Refresh" })).toBeEnabled();
  await expect(page.getByRole("region", { name: "Activity" })).toContainText("Server activity");

  // A recent query opens in a new tab of the workbench.
  await page.getByRole("region", { name: "Recent queries" }).getByRole("button", { name: "1 + 2" }).click();
  await expect(page.getByRole("textbox", { name: "Query" })).toContainText("1 + 2");

  // The logo goes back Home; clearing the history there clears it everywhere.
  await page.getByRole("button", { name: "Home" }).click();
  await page.getByRole("button", { name: "Clear history" }).click();
  await expect(page.getByRole("region", { name: "Recent queries" }).getByText("Queries you run appear here.")).toBeVisible();
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
  await expect(page.getByRole("complementary", { name: "History" }).getByText("Queries you run appear here.")).toBeVisible();

  // New query opens an empty tab.
  await page.getByRole("button", { name: "Home" }).click();
  await page.getByRole("button", { name: "New query" }).click();
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText("");

  // A run is noted in the history: how many items, how long, and when.
  await page.getByRole("textbox", { name: "Query" }).pressSequentially("(1, 2, 3)");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".result")).toHaveCount(3);
  await expect(page.getByRole("complementary", { name: "History" }).getByRole("button", { name: /\(1, 2, 3\)/ })).toContainText(/3 items · \d+ ms · \d/);
  await page.getByRole("button", { name: "Home" }).click();
  await expect(page.getByRole("region", { name: "Recent queries" }).getByRole("button", { name: /\(1, 2, 3\)/ })).toContainText("just now");
});

test("Home says what is in each database", async ({ page }) => {
  const setup = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  await setup.createDatabase("attic");
  await setup.createCollection("attic", "shelves");
  await setup.createCollection("attic", "jars");
  await setup.createDatabase("cellar");
  await setup.createCollection("cellar", "cups");
  await setup.createDatabase("shed");
  await setup.close();

  await login(page);
  const databases = page.getByRole("region", { name: "Databases" });
  await expect(databases.locator(".db-tile", { hasText: "attic" })).toContainText("2 collections");
  await expect(databases.locator(".db-tile", { hasText: "cellar" })).toContainText("1 collection");
  await expect(databases.locator(".db-tile", { hasText: "shed" })).toContainText("empty");
});

test.describe("with motion", () => {
  // The other tests keep the ink still (playwright.config.ts).
  test.use({ reducedMotion: "no-preference" });

  test("a press or drag on the login screen's ink moves it", async ({ page, browser }) => {
    await page.goto("./");
    const ink = page.locator(".connect-ink canvas");
    await expect(ink).toHaveCSS("opacity", "1");
    await expect(ink).toHaveAttribute("data-motion", "running");
    await expect(ink).toHaveAttribute("data-ink", "still");
    // A drag across the half, starting over the wordmark: the ink follows.
    const box = (await page.locator(".hero").boundingBox())!;
    await page.mouse.move(box.x + 120, box.y + box.height - 120);
    await page.mouse.down();
    for (let i = 1; i <= 10; i++) await page.mouse.move(box.x + 120 + i * 30, box.y + box.height - 120 - i * 20);
    await expect(ink).toHaveAttribute("data-ink", "moving");
    await page.mouse.up();
    // It settles.
    await expect(ink).toHaveAttribute("data-ink", "still", { timeout: 8000 });
    // A click alone moves it too.
    // The words over the ink let presses through to it.
    await page.mouse.click(box.x + 300, box.y + 400);
    await expect(ink).toHaveAttribute("data-ink", "moving");

    // Not with reduced motion: the ink is drawn once and stays still. The
    // moving page closes first, so it does not slow this one down.
    const url = new URL("./", page.url()).href;
    await page.close();
    const still = await browser.newPage({ reducedMotion: "reduce" });
    await still.goto(url);
    await expect(still.locator(".connect-ink canvas")).toHaveCSS("opacity", "1");
    await expect(still.locator(".connect-ink canvas")).toHaveAttribute("data-motion", "still");
    const stillBox = (await still.locator(".hero").boundingBox())!;
    await still.mouse.click(stillBox.x + 300, stillBox.y + 400);
    await still.waitForTimeout(300);
    await expect(still.locator(".connect-ink canvas")).toHaveAttribute("data-ink", "still");
    await still.close();
  });
});

test("a reload stays logged in with a token, and Log out ends it", async ({ page }) => {
  await login(page);
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  const kept = () => page.evaluate(() => sessionStorage.getItem("urdr-studio.session"));
  await expect.poll(kept).toContain("token");
  const first = JSON.parse((await kept())!) as { token: string };
  expect(await kept()).not.toContain(PASSWORD);
  expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain(first.token);

  // The reload logs in again, with no login screen, and swaps the token.
  await page.reload();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  await expect(page.getByLabel("Password", { exact: true })).toHaveCount(0);
  await expect.poll(async () => (JSON.parse((await kept()) ?? "{}") as { token?: string }).token).not.toBe(first.token);
  const second = JSON.parse((await kept())!) as { token: string };
  // The swapped-out token was revoked on the server.
  await expect(connect({ port: Number(process.env.URDR_PORT), ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"), username: "admin", password: "", token: first.token })).rejects.toThrow();

  // Log out forgets the token here and ends it on the server.
  await page.getByRole("button", { name: "Disconnect", exact: true }).click();
  await expect(page.getByLabel("Password", { exact: true })).toBeVisible();
  expect(await kept()).toBeNull();
  await page.reload();
  await expect(page.getByLabel("Password", { exact: true })).toBeVisible();
  await expect(connect({ port: Number(process.env.URDR_PORT), ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"), username: "admin", password: "", token: second.token })).rejects.toThrow();
});
