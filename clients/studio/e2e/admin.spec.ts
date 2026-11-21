// The admin screens against a live server: users, roles and grants, and
// backups and compaction, each through the UI, with the permission rules
// of spec/protocol §4b and §4c (work package ST-06).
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

/** A page logged in as another user, in a browser context of its own. */
async function loginAs(browser: Browser, user: string, password: string) {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  await login(page, user, password);
  return page;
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

const dialog = (page: Page) => page.getByRole("dialog");
const sections = (page: Page) => page.getByRole("navigation", { name: "Admin sections" });

test("manages users, roles and grants, which then apply", async ({ page, browser }) => {
  const setup = await admin();
  await setup.createDatabase("drafts");
  await setup.createCollection("drafts", "1750");
  await setup.close();

  await login(page);
  await page.getByRole("button", { name: "Admin" }).click();
  await expect(page.getByRole("region", { name: "My account" })).toContainText("Everything");

  // A user, created with a password typed twice.
  await sections(page).getByRole("button", { name: "Users" }).click();
  await page.getByRole("button", { name: "New user" }).click();
  await dialog(page).getByLabel("Name").fill("lena");
  await dialog(page).getByLabel("Password", { exact: true }).fill("short");
  await expect(dialog(page).getByText("Too short.")).toBeVisible();
  await dialog(page).getByLabel("Password", { exact: true }).fill("lena's password");
  await dialog(page).getByLabel("Password again").fill("lena's password");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("row", { name: /lena/ })).toBeVisible();
  // The built-in admin cannot be changed.
  await page.getByRole("row", { name: /^admin/ }).click();
  await expect(page.getByRole("region", { name: "User admin" })).toContainText("cannot be changed");
  await expect(page.getByRole("button", { name: "Drop user" })).toHaveCount(0);

  // A role that may write in drafts.
  await sections(page).getByRole("button", { name: "Roles" }).click();
  await page.getByRole("button", { name: "New role" }).click();
  await dialog(page).getByLabel("Name").fill("editors");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  const role = page.getByRole("region", { name: "Role editors" });
  await role.getByRole("button", { name: "Add grant" }).click();
  await dialog(page).getByLabel("Privilege").selectOption("write");
  await dialog(page).getByLabel("Database", { exact: true }).fill("drafts");
  await dialog(page).getByRole("button", { name: "Grant" }).click();
  await expect(role.getByText("write on drafts")).toBeVisible();

  // Lena joins it; a server grant given and taken back again.
  await sections(page).getByRole("button", { name: "Users" }).click();
  await page.getByRole("row", { name: /lena/ }).click();
  const lena = page.getByRole("region", { name: "User lena" });
  await lena.getByLabel("Role to add").selectOption("editors");
  await lena.getByRole("button", { name: "Add role" }).click();
  await expect(lena.locator(".chip")).toHaveText(["editors"]);
  await lena.getByRole("button", { name: "Add grant" }).click();
  await dialog(page).getByLabel("Privilege").selectOption("create-database");
  await dialog(page).getByRole("button", { name: "Grant" }).click();
  await expect(lena.getByText("create-database")).toBeVisible();
  await lena.getByRole("button", { name: "Revoke create-database" }).click();
  await expect(lena.getByText("create-database")).toHaveCount(0);
  await expect(page.getByRole("row", { name: /lena/ })).toContainText("editors");

  // As lena: she may upload in drafts but not manage it, and has no
  // user administration.
  const as = await loginAs(browser, "lena", "lena's password");
  await as.getByRole("button", { name: "Admin" }).click();
  await expect(sections(as).getByRole("button")).toHaveText(["My account", "Backups"]);
  const account = as.getByRole("region", { name: "My account" });
  await expect(account).toContainText("editors");
  await expect(account).toContainText("write on drafts");
  await sections(as).getByRole("button", { name: "Backups" }).click();
  await expect(as.getByText("No backups of the databases you manage.")).toBeVisible();
  await expect(as.getByRole("button", { name: "Back up a database" })).toHaveCount(0);
  await as.getByRole("button", { name: "Browse" }).click();
  await as.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "drafts" }).click();
  await expect(as.getByRole("button", { name: "Compact" })).toHaveCount(0);
  await expect(as.getByRole("button", { name: "Drop database" })).toHaveCount(0);
  await as.getByRole("row", { name: /1750 Collection/ }).click();
  await expect(as.getByRole("button", { name: "Upload" })).toBeVisible();

  // She changes her own password, and the new one works.
  await as.getByRole("button", { name: "Admin" }).click();
  await as.getByRole("button", { name: "Change password" }).click();
  await dialog(as).getByLabel("Password", { exact: true }).fill("lena's new password");
  await dialog(as).getByLabel("Password again").fill("lena's new password");
  await dialog(as).getByRole("button", { name: "Set password" }).click();
  await expect(as.getByText("Your password is changed.")).toBeVisible();
  await (await loginAs(browser, "lena", "lena's new password")).context().close();
  await as.context().close();

  // Dropping the role takes its grant away; then the user goes.
  await sections(page).getByRole("button", { name: "Roles" }).click();
  await page.getByRole("row", { name: /editors/ }).click();
  await page.getByRole("button", { name: "Drop role" }).click();
  await dialog(page).getByRole("button", { name: "Drop" }).click();
  await expect(page.getByRole("row", { name: /editors/ })).toHaveCount(0);
  await sections(page).getByRole("button", { name: "Users" }).click();
  await expect(page.getByRole("row", { name: /lena/ })).not.toContainText("editors");
  await page.getByRole("row", { name: /lena/ }).click();
  await page.getByRole("button", { name: "Drop user" }).click();
  await dialog(page).getByRole("button", { name: "Drop" }).click();
  await expect(page.getByRole("row", { name: /lena/ })).toHaveCount(0);
});

test("backs up, compacts, restores and deletes backups", async ({ page, browser }) => {
  const setup = await admin();
  await setup.createDatabase("archive");
  await setup.createCollection("archive", "c");
  await setup.storeDocument("archive", "c/a.xml", "<a>one</a>");
  await setup.createUser("mia", "mia's password");
  await setup.grant({ user: "mia" }, { privilege: "manage", database: "archive" });
  await setup.close();

  await login(page);
  await page.getByRole("button", { name: "Browse" }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "archive" }).click();
  await page.getByRole("button", { name: "Back up" }).click();
  await expect(page.getByText(/^Backed up archive:/)).toBeVisible();
  await page.getByRole("button", { name: "Compact" }).click();
  await dialog(page).getByRole("button", { name: "Compact" }).click();
  await expect(page.getByText(/^Compacted archive: .* → /)).toBeVisible();

  // A manager of the database sees its backups and may make one, but may
  // not restore or delete (§4c).
  const as = await loginAs(browser, "mia", "mia's password");
  await as.getByRole("button", { name: "Admin" }).click();
  await sections(as).getByRole("button", { name: "Backups" }).click();
  await expect(as.getByRole("table").getByRole("row")).toHaveCount(2);
  await expect(as.getByRole("button", { name: "Restore" })).toHaveCount(0);
  await as.getByRole("button", { name: "Back up a database" }).click();
  await expect(dialog(as).getByLabel("Database")).toHaveValue("archive");
  await dialog(as).getByRole("button", { name: "Back up" }).click();
  await expect(as.getByText(/^Backed up archive:/)).toBeVisible();
  await expect(as.getByRole("table").getByRole("row")).toHaveCount(3);
  await as.context().close();

  // The administrator restores one under a new name and deletes it.
  await page.getByRole("button", { name: "Admin" }).click();
  await sections(page).getByRole("button", { name: "Backups" }).click();
  const rows = page.getByRole("table").getByRole("row");
  await expect(rows).toHaveCount(3);
  await rows.nth(1).getByRole("button", { name: "Restore" }).click();
  await expect(dialog(page).getByLabel("New database name")).toHaveValue("archive-restored");
  await dialog(page).getByRole("button", { name: "Restore" }).click();
  await expect(page.getByText("Restored archive as archive-restored.")).toBeVisible();
  await rows.nth(1).getByRole("button", { name: /^Delete backup/ }).click();
  await dialog(page).getByRole("button", { name: "Delete" }).click();
  await expect(rows).toHaveCount(2);

  await page.getByRole("button", { name: "Browse" }).click();
  await page.getByRole("button", { name: "Refresh databases" }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "archive-restored" }).click();
  await page.getByRole("row", { name: /c Collection/ }).click();
  await expect(page.getByRole("row", { name: /a\.xml/ })).toBeVisible();
});
