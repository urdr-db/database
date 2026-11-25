// Edit and Manage (decision `studio-modes`): the switch, what Edit puts
// away, how a hidden page is still reached, and who gets the switch.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Browser, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";

async function login(page: Page, user = "admin", password = PASSWORD) {
  await page.goto("./");
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill(user);
  await page.getByLabel("Password", { exact: true }).fill(password);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
}

async function loginAs(browser: Browser, user: string, password: string) {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, reducedMotion: "reduce" });
  const page = await context.newPage();
  await login(page, user, password);
  return page;
}

function admin() {
  return connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
}

const rail = (page: Page, name: string) => page.getByRole("navigation", { name: "Main" }).getByRole("button", { name, exact: true });
const mode = (page: Page) => page.getByRole("radiogroup", { name: "Studio mode" });
const sections = (page: Page) => page.getByRole("navigation", { name: "Settings sections" });

test("an administrator switches between Edit and Manage, and Studio remembers", async ({ page }) => {
  await login(page);
  // The first time, Manage: everything an administrator knows is there.
  await expect(mode(page).getByRole("radio", { name: "Manage" })).toHaveAttribute("aria-checked", "true");
  await expect(rail(page, "Logs")).toBeVisible();
  await expect(page.getByRole("region", { name: "Server", exact: true })).toBeVisible();

  // Edit puts the administration away.
  await mode(page).getByRole("radio", { name: "Edit" }).click();
  await expect(rail(page, "Logs")).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Server", exact: true })).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Activity" })).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Projects", exact: true })).toBeVisible();
  await rail(page, "Settings").click();
  await expect(sections(page).getByRole("button")).toHaveText(["My account", "Studio"]);
  await rail(page, "Browse").click();
  await expect(page.getByRole("button", { name: "New database" })).toHaveCount(0);

  // Search still finds a Manage page, marks it, and opening it switches.
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type("go to users");
  const option = page.getByRole("option").first();
  await expect(option).toContainText("Go to Users");
  await expect(option).toContainText("Manage");
  await page.keyboard.press("Enter");
  await expect(mode(page).getByRole("radio", { name: "Manage" })).toHaveAttribute("aria-checked", "true");
  await expect(sections(page).getByRole("button", { name: "Users" })).toHaveAttribute("aria-current", "true");
  const note = page.getByRole("status").filter({ hasText: "Switched to Manage to open Users." });
  await expect(note).toBeVisible();
  // ... with a way back.
  await note.getByRole("button", { name: "Back to Edit" }).click();
  await expect(mode(page).getByRole("radio", { name: "Edit" })).toHaveAttribute("aria-checked", "true");
  await expect(rail(page, "Logs")).toHaveCount(0);

  // The choice is kept for this server and user.
  await page.reload();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  await expect(mode(page).getByRole("radio", { name: "Edit" })).toHaveAttribute("aria-checked", "true");

  // An address that names Logs switches to Manage too.
  await page.goto("./#/logs");
  await expect(page.getByRole("heading", { name: "Logs" })).toBeVisible();
  await expect(mode(page).getByRole("radio", { name: "Manage" })).toHaveAttribute("aria-checked", "true");
});

test("a user who manages nothing has no switch and works in Edit", async ({ browser }) => {
  const setup = await admin();
  await setup.createDatabase("letters-modes");
  await setup.createCollection("letters-modes", "drafts");
  await setup.createUser("mira", "mira's password");
  await setup.grant({ user: "mira" }, { privilege: "read", database: "letters-modes" });
  await setup.grant({ user: "mira" }, { privilege: "write", database: "letters-modes", collection: "drafts" });
  await setup.close();

  const as = await loginAs(browser, "mira", "mira's password");
  await expect(mode(as)).toHaveCount(0);
  await expect(rail(as, "Logs")).toHaveCount(0);
  await expect(as.getByRole("region", { name: "Server", exact: true })).toHaveCount(0);
  await expect(as.getByRole("region", { name: "Databases" })).toContainText("letters-modes");
  await rail(as, "Settings").click();
  await expect(sections(as).getByRole("button")).toHaveText(["My account", "Studio"]);
  // Her own requests are still a search away, without a switch.
  await as.keyboard.press("ControlOrMeta+k");
  await as.keyboard.type("go to logs");
  await expect(as.getByRole("option").first()).toHaveText("Go to Logs");
  await as.keyboard.press("Enter");
  await expect(as.getByRole("heading", { name: "Logs" })).toBeVisible();
  await as.context().close();
});
