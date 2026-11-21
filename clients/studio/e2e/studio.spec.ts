// Studio against a live server: log in, run a query, cancel a long one, show
// an error at its span and switch themes (work package ST-03).
import { expect, test, type Page } from "@playwright/test";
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
  await expect(page.getByRole("complementary", { name: "History" }).getByRole("button", { name: /^(?!Clear$)/ })).toHaveCount(2);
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
  await login(page);
  await page.getByRole("button", { name: "Theme: Dark" }).click();
  await expect(html).toHaveAttribute("data-theme", "dark");
  await page.emulateMedia({ colorScheme: "light" });
  await expect(html).toHaveAttribute("data-theme", "light");
});
