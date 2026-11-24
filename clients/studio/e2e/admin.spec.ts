// The admin screens against a live server: users, roles and grants,
// backups and compaction, schema sites, and indexes, each through the UI,
// with the permission rules of spec/protocol §4a, §4b, §4c and §4d (work
// packages ST-06 and SA-08).
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Browser, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { choose } from "./controls";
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
  const context = await browser.newContext({ ignoreHTTPSErrors: true, reducedMotion: "reduce" });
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
const sections = (page: Page) => page.getByRole("navigation", { name: "Settings sections" });

test("manages users, roles and grants, which then apply", async ({ page, browser }) => {
  const setup = await admin();
  await setup.createDatabase("drafts");
  await setup.createCollection("drafts", "1750");
  await setup.close();

  await login(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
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
  await choose(dialog(page).getByLabel("Privilege"), "write");
  await dialog(page).getByLabel("Database", { exact: true }).fill("drafts");
  await dialog(page).getByRole("button", { name: "Grant" }).click();
  await expect(role.getByText("write on drafts")).toBeVisible();

  // Lena joins it; a server grant given and taken back again.
  await sections(page).getByRole("button", { name: "Users" }).click();
  await page.getByRole("row", { name: /lena/ }).click();
  const lena = page.getByRole("region", { name: "User lena" });
  await choose(lena.getByLabel("Role to add"), "editors");
  await lena.getByRole("button", { name: "Add role" }).click();
  await expect(lena.locator(".chip")).toHaveText(["editors"]);
  await lena.getByRole("button", { name: "Add grant" }).click();
  await choose(dialog(page).getByLabel("Privilege"), "create-database");
  await dialog(page).getByRole("button", { name: "Grant" }).click();
  await expect(lena.getByText("create-database")).toBeVisible();
  await lena.getByRole("button", { name: "Revoke create-database" }).click();
  await expect(lena.getByText("create-database")).toHaveCount(0);
  await expect(page.getByRole("row", { name: /lena/ })).toContainText("editors");

  // As lena: she may upload in drafts but not manage it, and has no
  // user administration.
  const as = await loginAs(browser, "lena", "lena's password");
  await as.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(sections(as).getByRole("button")).toHaveText(["My account", "Studio", "Backups", "Indexes"]);
  const account = as.getByRole("region", { name: "My account" });
  await expect(account.getByLabel("Roles")).toHaveText("editors");
  // Her access, worked out from the role: write on drafts, nothing on the server.
  await expect(account.getByRole("list", { name: "Databases" }).getByRole("listitem")).toHaveText([/^drafts.*Write$/]);
  await expect(account.getByRole("list", { name: "On the server" }).getByRole("listitem").filter({ hasText: /Allowed$/ })).toHaveCount(0);
  await sections(as).getByRole("button", { name: "Backups" }).click();
  await expect(as.getByText("No backups of the databases you manage.")).toBeVisible();
  await expect(as.getByRole("button", { name: "Back up a database" })).toHaveCount(0);
  await as.getByRole("button", { name: "Browse", exact: true }).click();
  await as.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "drafts" }).click();
  await expect(as.getByRole("button", { name: "Compact" })).toHaveCount(0);
  await expect(as.getByRole("button", { name: "Drop database" })).toHaveCount(0);
  await as.getByRole("row", { name: /1750 Collection/ }).click();
  await expect(as.getByRole("button", { name: "Upload", exact: true })).toBeVisible();

  // She changes her own password, and the new one works.
  await as.getByRole("button", { name: "Settings", exact: true }).click();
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
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "archive" }).click();
  await page.getByRole("button", { name: "Back up" }).click();
  await expect(page.getByText(/^Backed up archive:/)).toBeVisible();
  await page.getByRole("button", { name: "Compact" }).click();
  await dialog(page).getByRole("button", { name: "Compact" }).click();
  await expect(page.getByText(/^Compacted archive: .* → /)).toBeVisible();

  // A manager of the database sees its backups and may make one, but may
  // not restore or delete (§4c).
  const as = await loginAs(browser, "mia", "mia's password");
  await as.getByRole("button", { name: "Settings", exact: true }).click();
  await sections(as).getByRole("button", { name: "Backups" }).click();
  await expect(as.getByRole("table").getByRole("row")).toHaveCount(2);
  await expect(as.getByRole("button", { name: "Restore" })).toHaveCount(0);
  await as.getByRole("button", { name: "Back up a database" }).click();
  await expect(dialog(as).getByLabel("Database")).toHaveText("archive");
  await dialog(as).getByRole("button", { name: "Back up" }).click();
  await expect(as.getByText(/^Backed up archive:/)).toBeVisible();
  await expect(as.getByRole("table").getByRole("row")).toHaveCount(3);
  await as.context().close();

  // The administrator restores one under a new name and deletes it.
  await page.getByRole("button", { name: "Settings", exact: true }).click();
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

  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("button", { name: "Refresh databases" }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "archive-restored" }).click();
  await page.getByRole("row", { name: /c Collection/ }).click();
  await expect(page.getByRole("row", { name: /a\.xml/ })).toBeVisible();
});

test("lists, creates and drops full-text indexes and defers and builds value indexes", async ({ page, browser }) => {
  const setup = await admin();
  await setup.createDatabase("lexicon");
  for (const c of ["entries", "notes"]) await setup.createCollection("lexicon", c);
  await setup.storeDocument("lexicon", "entries/a.xml", "<dict><entry><lemma>pes</lemma></entry></dict>");
  await setup.createUser("ota", "ota's password");
  await setup.grant({ user: "ota" }, { privilege: "write", database: "lexicon", collection: "entries" });
  await setup.grant({ user: "ota" }, { privilege: "read", database: "lexicon" });
  await setup.close();

  await login(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await sections(page).getByRole("button", { name: "Indexes" }).click();
  await choose(page.getByLabel("Database"), "lexicon");
  const table = page.getByRole("table");
  await expect(table.getByRole("row")).toHaveCount(3);
  await expect(table.getByRole("row", { name: /entries/ })).toContainText("On");

  // A full-text index, declared through the dialog, is listed as declared.
  await table.getByRole("row", { name: /entries/ }).click();
  const detail = page.getByRole("region", { name: "Indexes of entries" });
  await detail.getByRole("button", { name: "New full-text index" }).click();
  await dialog(page).getByLabel("Name").fill("lemmas");
  await dialog(page).getByLabel(/^Units/).fill("//entry, //lemma");
  await choose(dialog(page).getByLabel("Language of text without xml:lang"), "Czech");
  await dialog(page).getByLabel(/^Skipped elements/).fill("note");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(page.getByText("Created full-text index lemmas on entries.")).toBeVisible();
  const card = detail.getByRole("group", { name: "Full-text index lemmas" });
  await expect(card).toContainText("//entry, //lemma");
  await expect(card).toContainText("Czech");
  await expect(card).toContainText("note");
  await expect(table.getByRole("row", { name: /entries/ })).toContainText("lemmas");
  // A bad definition is refused with the server's message.
  await detail.getByRole("button", { name: "New full-text index" }).click();
  await dialog(page).getByLabel("Name").fill("bad");
  await dialog(page).getByLabel(/^Units/).fill("entry");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page).getByRole("alert")).toContainText("INDX0001");
  await dialog(page).getByRole("button", { name: "Cancel" }).click();

  // A writer of one collection may defer its value index, but neither
  // build it (that needs manage on the database, §4a) nor declare or drop
  // full-text indexes (manage on the collection).
  const as = await loginAs(browser, "ota", "ota's password");
  await as.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(sections(as).getByRole("button", { name: "Users" })).toHaveCount(0);
  await sections(as).getByRole("button", { name: "Indexes" }).click();
  await choose(as.getByLabel("Database"), "lexicon");
  await as.getByRole("table").getByRole("row", { name: /notes/ }).click();
  const notes = as.getByRole("region", { name: "Indexes of notes" });
  await expect(notes.getByRole("button", { name: "Defer for an import" })).toHaveCount(0);
  await as.getByRole("table").getByRole("row", { name: /entries/ }).click();
  const entries = as.getByRole("region", { name: "Indexes of entries" });
  await expect(entries.getByRole("button", { name: "New full-text index" })).toHaveCount(0);
  await expect(entries.getByRole("button", { name: "Drop full-text index lemmas" })).toHaveCount(0);
  await entries.getByRole("button", { name: "Defer for an import" }).click();
  await dialog(as).getByRole("button", { name: "Defer" }).click();
  await expect(as.getByRole("table").getByRole("row", { name: /entries/ })).toContainText("Deferred");
  await expect(entries.getByRole("button", { name: "Build now" })).toHaveCount(0);
  await as.context().close();

  // The administrator builds it and drops the full-text index.
  await page.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(table.getByRole("row", { name: /entries/ })).toContainText("Deferred");
  await detail.getByRole("button", { name: "Build now" }).click();
  await dialog(page).getByRole("button", { name: "Build" }).click();
  await expect(page.getByText("Built the deferred value indexes of lexicon.")).toBeVisible();
  await expect(table.getByRole("row", { name: /entries/ })).not.toContainText("Deferred");
  await detail.getByRole("button", { name: "Drop full-text index lemmas" }).click();
  await dialog(page).getByRole("button", { name: "Drop" }).click();
  await expect(detail.getByRole("group", { name: "Full-text index lemmas" })).toHaveCount(0);
  await expect(detail).toContainText("None. ft:search reads the documents directly.");
});

test("declares and drops range indexes and switches the value index", async ({ page, browser }) => {
  const setup = await admin();
  await setup.createDatabase("annals");
  await setup.createCollection("annals", "years");
  await setup.storeDocument("annals", "years/a.xml", '<r><entry date="1850-02-01"><w>čáp</w></entry></r>');
  await setup.createUser("ivo", "ivo's password");
  await setup.grant({ user: "ivo" }, { privilege: "manage", database: "annals", collection: "years" });
  await setup.close();

  await login(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await sections(page).getByRole("button", { name: "Indexes" }).click();
  await choose(page.getByLabel("Database"), "annals");
  const table = page.getByRole("table");
  await table.getByRole("row", { name: /years/ }).click();
  const detail = page.getByRole("region", { name: "Indexes of years" });
  await expect(detail).toContainText("None. Range and sorted lookups");

  // A two-key range index, declared through the dialog, is listed as declared.
  await detail.getByRole("button", { name: "New range index" }).click();
  await dialog(page).getByLabel("Name").fill("dates");
  await dialog(page).getByLabel(/^Target/).fill("//entry");
  await dialog(page).getByLabel("Key 1 expression").fill("@date");
  await choose(dialog(page).getByLabel("Key 1 type"), "Date (xs:date)");
  await dialog(page).getByRole("button", { name: "Add a key" }).click();
  await dialog(page).getByLabel("Key 2 expression").fill("w");
  await dialog(page).getByLabel("Key 2 collation").fill("http://www.w3.org/2013/collation/UCA?lang=cs");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(page.getByText("Created range index dates on years.")).toBeVisible();
  const card = detail.getByRole("group", { name: "Range index dates" });
  await expect(card).toContainText("//entry");
  await expect(card).toContainText("@date · Date (xs:date)");
  await expect(card).toContainText("UCA?lang=cs");
  await expect(table.getByRole("row", { name: /years/ })).toContainText("dates");
  // A bad target is refused with the server's message.
  await detail.getByRole("button", { name: "New range index" }).click();
  await dialog(page).getByLabel("Name").fill("bad");
  await dialog(page).getByLabel(/^Target/).fill("//entry[1]");
  await dialog(page).getByLabel("Key 1 expression").fill("@date");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page).getByRole("alert")).toContainText("INDX0001");
  await dialog(page).getByRole("button", { name: "Cancel" }).click();

  // The value index: an administrator turns it off and on, built at once.
  await detail.getByRole("button", { name: "Turn off" }).click();
  await dialog(page).getByRole("button", { name: "Turn off" }).click();
  await expect(table.getByRole("row", { name: /years/ })).toContainText("Off");
  await detail.getByRole("button", { name: "Turn on" }).click();
  await dialog(page).getByRole("button", { name: "Turn on" }).click();
  await expect(page.getByText("Turned on and built the value index of years.")).toBeVisible();
  await expect(table.getByRole("row", { name: /years/ })).not.toContainText("Off");

  // A collection manager may do the same; the build then waits for the
  // server, as it pauses the whole database.
  const as = await loginAs(browser, "ivo", "ivo's password");
  await as.getByRole("button", { name: "Settings", exact: true }).click();
  await sections(as).getByRole("button", { name: "Indexes" }).click();
  await choose(as.getByLabel("Database"), "annals");
  await as.getByRole("table").getByRole("row", { name: /years/ }).click();
  const theirs = as.getByRole("region", { name: "Indexes of years" });
  await theirs.getByRole("button", { name: "Turn off" }).click();
  await dialog(as).getByRole("button", { name: "Turn off" }).click();
  await theirs.getByRole("button", { name: "Turn on" }).click();
  await expect(dialog(as)).toContainText("idle for five minutes");
  await dialog(as).getByRole("button", { name: "Turn on" }).click();
  await expect(as.getByRole("table").getByRole("row", { name: /years/ })).toContainText("Deferred");
  await expect(theirs.getByRole("button", { name: "Build now" })).toHaveCount(0);
  await theirs.getByRole("button", { name: "Drop range index dates" }).click();
  await dialog(as).getByRole("button", { name: "Drop" }).click();
  await expect(theirs.getByRole("group", { name: "Range index dates" })).toHaveCount(0);
  await as.context().close();
});

test("administrators add and remove schema sites; the configuration's stay fixed", async ({ page, browser }) => {
  const setup = await admin();
  await setup.createUser("noor", "noor's password");
  await setup.close();

  await login(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await sections(page).getByRole("button", { name: "Schema sites" }).click();
  const sites = page.getByRole("table", { name: "Schema sites" });
  const fixed = sites.getByRole("row", { name: /tei-c\.org/ });
  await expect(fixed).toContainText("Server configuration");
  await expect(fixed.getByRole("button", { name: /^Remove/ })).toHaveCount(0);
  await expect(page.getByText("No schema downloaded yet.")).toBeVisible();

  await page.getByRole("button", { name: "Add site" }).click();
  await dialog(page).getByLabel(/^Site/).fill("*.Example.org");
  await dialog(page).getByRole("button", { name: "Add" }).click();
  await expect(page.getByText("Schemas may now be downloaded from *.Example.org.")).toBeVisible();
  const added = sites.getByRole("row", { name: /\*\.example\.org/ });
  await expect(added).toContainText("Studio");

  // A malformed site is refused by the server, and the dialog says why.
  await page.getByRole("button", { name: "Add site" }).click();
  await dialog(page).getByLabel(/^Site/).fill("a*b");
  await dialog(page).getByRole("button", { name: "Add" }).click();
  await expect(dialog(page).getByText(/invalid host pattern/)).toBeVisible();
  await dialog(page).getByRole("button", { name: "Cancel" }).click();

  // Others do not see the section, and the server refuses them a change.
  const as = await loginAs(browser, "noor", "noor's password");
  await as.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(sections(as).getByRole("button", { name: "Schema sites" })).toHaveCount(0);
  await as.context().close();
  const noor = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "noor",
    password: "noor's password",
  });
  expect((await noor.listSchemas()).addedSites).toEqual(["*.example.org"]);
  await expect(noor.addSchemaSite("evil.test")).rejects.toThrow(/administrator/);
  await noor.close();

  await added.getByRole("button", { name: "Remove *.example.org" }).click();
  await dialog(page).getByRole("button", { name: "Remove" }).click();
  await expect(sites.getByRole("row")).toHaveCount(2);
});

test("shows each user's access, sign-ins and Studio's own preferences", async ({ page, browser }) => {
  const setup = await admin();
  await setup.createDatabase("ledger");
  await setup.createUser("otto", "otto's password");
  await setup.createRole("note-readers");
  await setup.grant({ role: "note-readers" }, { privilege: "read", database: "ledger" });
  await setup.addRole("otto", "note-readers");
  await setup.grant({ user: "otto" }, { privilege: "manage-users" });
  await setup.close();

  // An administrator may do everything and sees their sign-ins from the server log.
  await login(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const mine = page.getByRole("region", { name: "My account" });
  await expect(mine).toContainText("Everything");
  await expect(mine.getByRole("list", { name: "Recent sign-ins" }).getByRole("listitem").first()).toContainText("Password");

  // Otto's access, with where each part comes from; he may list roles, so Studio can tell.
  const as = await loginAs(browser, "otto", "otto's password");
  await as.getByRole("button", { name: "Settings", exact: true }).click();
  const account = as.getByRole("region", { name: "My account" });
  await expect(account.getByRole("list", { name: "Databases" }).getByRole("listitem")).toHaveText([/^ledgerthrough role note-readersRead$/]);
  const server = account.getByRole("list", { name: "On the server" }).getByRole("listitem");
  await expect(server.filter({ hasText: /Allowed$/ })).toHaveText([/^Manage users and roles.*through your own grant.*Allowed$/]);
  // Only administrators read the server log.
  await expect(account.getByRole("list", { name: "Recent sign-ins" })).toHaveCount(0);
  // Logging out from the account page.
  await account.getByRole("button", { name: "Log out" }).click();
  await expect(as.getByRole("button", { name: "Connect", exact: true })).toBeVisible();
  await as.context().close();

  // Studio's own preferences: the theme, saved servers' colours, the query history.
  await sections(page).getByRole("button", { name: "Studio" }).click();
  const studio = page.getByRole("region", { name: "Studio" });
  await studio.getByRole("radiogroup", { name: "Theme" }).getByRole("radio", { name: "Dark" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await studio.getByRole("radiogroup", { name: "Theme" }).getByRole("radio", { name: "Light" }).click();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  const saved = studio.getByRole("list", { name: "Saved servers" }).getByRole("listitem");
  await expect(saved).toHaveCount(1);
  await saved.getByRole("radio", { name: "Iris" }).click();
  await expect(saved.getByRole("radio", { name: "Iris" })).toHaveAttribute("aria-checked", "true");
  expect(await page.evaluate(() => JSON.parse(localStorage.getItem("urdr-studio.servers") ?? "[]")[0].color)).toBe("#4b57b8");
  await page.evaluate(() => localStorage.setItem("urdr-studio.history", JSON.stringify(["1 + 1", "2 + 2"])));
  await sections(page).getByRole("button", { name: "My account" }).click();
  await sections(page).getByRole("button", { name: "Studio" }).click();
  await expect(studio).toContainText("The last 2 queries run from this browser.");
  await studio.getByRole("button", { name: "Clear history" }).click();
  await expect(studio).toContainText("Empty.");
  expect(await page.evaluate(() => localStorage.getItem("urdr-studio.history"))).toBeNull();
});
