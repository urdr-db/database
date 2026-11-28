// The admin screens against a live server: users, roles and grants,
// backups and compaction, schema sites, and indexes, each through the UI,
// with the permission rules of spec/protocol §4a, §4b, §4c and §4d (work
// packages ST-06 and SA-08).
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test, type Browser, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { choose } from "./controls";
import { PASSWORD } from "./server";
import { readZip } from "../src/lib/zip";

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
  await role.getByRole("radiogroup", { name: "Level of role editors on drafts" }).getByRole("radio", { name: "Write" }).click();
  await expect(role.getByRole("radiogroup", { name: "Level of role editors on drafts" }).getByRole("radio", { name: "Write" })).toHaveAttribute("aria-checked", "true");
  await expect(page.getByRole("row", { name: /editors/ })).toContainText("Write on drafts");

  // Lena joins it; a server grant given and taken back again.
  await sections(page).getByRole("button", { name: "Users" }).click();
  await expect(page.getByRole("row", { name: /lena/ })).toContainText("no access");
  await page.getByRole("row", { name: /lena/ }).click();
  const lena = page.getByRole("region", { name: "User lena" });
  await lena.getByRole("switch", { name: "Role editors" }).click();
  await expect(lena.getByRole("switch", { name: "Role editors" })).toHaveAttribute("aria-checked", "true");
  // Her access table: write on drafts through the role, nothing of her own.
  const drafts = lena.getByRole("list", { name: "Databases of lena" }).getByRole("listitem").filter({ hasText: /^drafts/ });
  await expect(drafts).toContainText("Write through role editors");
  await expect(drafts.getByRole("radio", { name: "None" })).toHaveAttribute("aria-checked", "true");
  // An own grant on a collection, which the table then lists.
  await lena.getByRole("button", { name: "Grant on a collection" }).click();
  await choose(dialog(page).getByLabel("Privilege"), "manage");
  await dialog(page).getByLabel("Database", { exact: true }).fill("drafts");
  await dialog(page).getByLabel("Collection").fill("1750");
  await dialog(page).getByRole("button", { name: "Grant" }).click();
  const coll = lena.getByRole("radiogroup", { name: "Level of lena on drafts/1750" });
  await expect(coll.getByRole("radio", { name: "Manage" })).toHaveAttribute("aria-checked", "true");
  await coll.getByRole("radio", { name: "None" }).click();
  await expect(lena.getByRole("radiogroup", { name: "Level of lena on drafts/1750" })).toHaveCount(0);
  // A server right switched on, and off again.
  const create = lena.getByRole("switch", { name: "Create databases for lena" });
  await create.click();
  await expect(create).toHaveAttribute("aria-checked", "true");
  await expect(page.getByRole("row", { name: /lena/ })).toContainText("+1 own");
  await create.click();
  await expect(create).toHaveAttribute("aria-checked", "false");
  await expect(page.getByRole("row", { name: /lena/ })).toContainText("editors");
  await expect(page.getByRole("row", { name: /lena/ })).not.toContainText("own");

  // As lena: she may upload in drafts but not manage it, and has no
  // user administration.
  const as = await loginAs(browser, "lena", "lena's password");
  await as.getByRole("button", { name: "Settings", exact: true }).click();
  // She manages nothing, so Studio is in Edit for her, with no switch and
  // only her own sections (decision `studio-modes`).
  await expect(as.getByRole("radiogroup", { name: "Studio mode" })).toHaveCount(0);
  await expect(sections(as).getByRole("button")).toHaveText(["My account", "Studio"]);
  const account = as.getByRole("region", { name: "My account" });
  await expect(account.getByLabel("Roles")).toHaveText("editors");
  // Her access, worked out from the role: write on drafts, nothing on the server.
  await expect(account.getByRole("list", { name: "Databases" }).getByRole("listitem")).toHaveText([/^drafts.*Write$/]);
  await expect(account.getByRole("list", { name: "On the server" }).getByRole("listitem").filter({ hasText: /Allowed$/ })).toHaveCount(0);
  await as.getByRole("button", { name: "Browse", exact: true }).click();
  await as.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "drafts" }).click();
  await as.getByRole("region", { name: "Collection" }).getByRole("button", { name: "More" }).click();
  await expect(as.getByRole("menuitem").filter({ hasText: /^(Compact|Back up|Drop database)/ })).toHaveCount(0);
  await as.keyboard.press("Escape");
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
  // Both are in the head bar's ⋯ menu.
  const more = page.getByRole("region", { name: "Collection" }).getByRole("button", { name: "More" });
  await more.click();
  await page.getByRole("menuitem", { name: "Back up" }).click();
  await expect(page.getByText(/^Backed up archive:/)).toBeVisible();
  await more.click();
  await page.getByRole("menuitem", { name: "Compact…" }).click();
  await dialog(page).getByRole("button", { name: "Compact" }).click();
  await expect(page.getByText(/^Compacted archive: .* → /)).toBeVisible();

  // A manager of the database sees its backups and may make one, but may
  // not restore or delete (§4c).
  const as = await loginAs(browser, "mia", "mia's password");
  await as.getByRole("button", { name: "Settings", exact: true }).click();
  await sections(as).getByRole("button", { name: "Backups" }).click();
  await expect(as.getByRole("table").getByRole("row")).toHaveCount(2);
  await expect(as.getByRole("button", { name: "Restore" })).toHaveCount(0);
  // Copying one off the server is the administrators' too (decision `backup-transfer`).
  await expect(as.getByRole("button", { name: /^Download backup/ })).toHaveCount(0);
  await expect(as.getByRole("button", { name: "Upload a backup" })).toHaveCount(0);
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

test("downloads a backup into a folder or a zip, and uploads it again to restore", async ({ page, browser }) => {
  const setup = await admin();
  let id: string;
  let files: { path: string; size: number }[];
  try {
    await setup.createDatabase("keepsake");
    await setup.createCollection("keepsake", "c");
    await setup.storeDocument("keepsake", "c/a.xml", "<a>kept</a>");
    id = (await setup.backupDatabase("keepsake")).id;
    files = await setup.backupFiles("keepsake", id);
  } finally {
    setup.close();
  }

  // Where folders can be opened: into the folder picked, here one in the
  // page's private storage, standing in for the folder the user would pick.
  await page.addInitScript(() => {
    const w = window as unknown as { showDirectoryPicker: () => Promise<FileSystemDirectoryHandle>; picked?: FileSystemDirectoryHandle };
    w.showDirectoryPicker = async () => {
      const root = await navigator.storage.getDirectory();
      w.picked = await root.getDirectoryHandle(`backup-${Date.now()}`, { create: true });
      return w.picked;
    };
  });
  await login(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await sections(page).getByRole("button", { name: "Backups" }).click();
  await page.getByRole("button", { name: `Download backup ${id} of keepsake` }).click();
  const downloaded = page.getByRole("status").filter({ hasText: "Downloaded the backup of keepsake taken" });
  await expect(downloaded).toContainText(`${files.length} files`);
  const written = await page.evaluate(async () => {
    const out: Record<string, number> = {};
    const walk = async (dir: FileSystemDirectoryHandle, at: string) => {
      for await (const h of (dir as unknown as { values(): AsyncIterable<FileSystemHandle> }).values()) {
        const path = at ? `${at}/${h.name}` : h.name;
        if (h.kind === "directory") await walk(h as FileSystemDirectoryHandle, path);
        else out[path] = (await (h as FileSystemFileHandle).getFile()).size;
      }
    };
    await walk((window as unknown as { picked: FileSystemDirectoryHandle }).picked, "");
    return out;
  });
  expect(written).toEqual(Object.fromEntries(files.map((f) => [f.path, f.size])));
  // A folder that is not empty is refused.
  await page.evaluate(() => {
    const w = window as unknown as { showDirectoryPicker: () => Promise<FileSystemDirectoryHandle>; picked: FileSystemDirectoryHandle };
    const used = w.picked;
    w.showDirectoryPicker = async () => used;
  });
  await page.getByRole("button", { name: `Download backup ${id} of keepsake` }).click();
  await expect(page.getByRole("alert")).toContainText("is not empty");

  // Without folders, as in Firefox and Safari: a zip holding one folder.
  const context = await browser.newContext();
  const zipPage = await context.newPage();
  await zipPage.addInitScript(() => {
    (window as unknown as { showDirectoryPicker?: unknown }).showDirectoryPicker = undefined;
  });
  const dir = mkdtempSync(join(tmpdir(), "urdr-backup-zip-"));
  try {
    await login(zipPage);
    await zipPage.getByRole("button", { name: "Settings", exact: true }).click();
    await sections(zipPage).getByRole("button", { name: "Backups" }).click();
    const download = zipPage.waitForEvent("download");
    await zipPage.getByRole("button", { name: `Download backup ${id} of keepsake` }).click();
    const file = await download;
    expect(file.suggestedFilename()).toBe(`keepsake-${id}.zip`);
    await expect(zipPage.getByRole("status").filter({ hasText: "Downloaded the backup" })).toContainText(`as keepsake-${id}.zip`);
    const path = join(dir, "backup.zip");
    await file.saveAs(path);
    const entries = (await readZip(new Uint8Array(readFileSync(path)))).filter((e) => !e.path.endsWith("/"));
    expect(Object.fromEntries(entries.map((e) => [e.path, e.data.length]))).toEqual(
      Object.fromEntries(files.map((f) => [`keepsake-${id}/${f.path}`, f.size])),
    );

    // Unpacked, Upload a backup takes the folder, as a backup of a
    // database named after it unless the user names another.
    for (const e of entries) {
      const to = join(dir, ...e.path.split("/"));
      mkdirSync(join(to, ".."), { recursive: true });
      writeFileSync(to, e.data);
    }
    writeFileSync(join(dir, `keepsake-${id}`, ".DS_Store"), "left by the system, and skipped");
    await zipPage.getByLabel("Upload a backup folder").setInputFiles(join(dir, `keepsake-${id}`));
    await expect(dialog(zipPage).getByLabel("A backup of the database")).toHaveValue("keepsake");
    await dialog(zipPage).getByLabel("A backup of the database").fill("keepsake-copy");
    await dialog(zipPage).getByRole("button", { name: "Upload" }).click();
    await expect(zipPage.getByRole("status").filter({ hasText: "Uploaded a backup of keepsake-copy taken" })).toBeVisible();
    const row = zipPage.getByRole("table").getByRole("row").filter({ hasText: "keepsake-copy" });
    await row.getByRole("button", { name: "Restore" }).click();
    await dialog(zipPage).getByRole("button", { name: "Restore" }).click();
    await expect(zipPage.getByText("Restored keepsake-copy as keepsake-copy-restored.")).toBeVisible();
    const check = await admin();
    try {
      expect(await check.retrieveDocumentText("keepsake-copy-restored", "c/a.xml")).toBe("<a>kept</a>");
    } finally {
      check.close();
    }

    // A folder without backup.json is no backup.
    mkdirSync(join(dir, "notes"));
    writeFileSync(join(dir, "notes", "a.txt"), "not a backup");
    await zipPage.getByLabel("Upload a backup folder").setInputFiles(join(dir, "notes"));
    await expect(zipPage.getByRole("alert")).toContainText("That folder holds no backup");
  } finally {
    rmSync(dir, { recursive: true, force: true });
    await context.close();
  }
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
  await dialog(page).getByLabel(/under their lemmas/).check();
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(page.getByText("Created full-text index lemmas on entries.")).toBeVisible();
  const card = detail.getByRole("group", { name: "Full-text index lemmas" });
  await expect(card).toContainText("//entry, //lemma");
  await expect(card).toContainText("Czech");
  await expect(card).toContainText("with lemmas");
  await expect(card).toContainText("note");
  await expect(table.getByRole("row", { name: /entries/ })).toContainText("lemmas");
  // A bad definition is refused with the server's message.
  await detail.getByRole("button", { name: "New full-text index" }).click();
  await dialog(page).getByLabel("Name").fill("bad");
  await dialog(page).getByLabel(/^Units/).fill("entry");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page).getByRole("alert")).toContainText("INDX0001");
  await dialog(page).getByRole("button", { name: "Cancel" }).click();

  // A writer of one collection may defer its value index. She manages
  // nothing, so she works in Edit, where Settings has no Indexes: she
  // defers from the collection's menu in Browse, where documents go in
  // (decision `studio-modes`); building it needs manage on the database.
  const as = await loginAs(browser, "ota", "ota's password");
  await as.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(sections(as).getByRole("button", { name: "Users" })).toHaveCount(0);
  await expect(sections(as).getByRole("button", { name: "Indexes" })).toHaveCount(0);
  await as.getByRole("button", { name: "Browse", exact: true }).click();
  const tree = as.getByRole("tree", { name: "Databases" });
  await tree.getByRole("button", { name: "lexicon" }).click();
  await as.getByRole("row", { name: /notes Collection/ }).click({ button: "right" });
  await expect(as.getByRole("menu").getByRole("menuitem", { name: "Defer value index for an import…" })).toHaveCount(0);
  await as.keyboard.press("Escape");
  await as.getByRole("row", { name: /entries Collection/ }).click({ button: "right" });
  await as.getByRole("menu").getByRole("menuitem", { name: "Defer value index for an import…" }).click();
  await dialog(as).getByRole("button", { name: "Defer" }).click();
  await expect(as.getByText("Deferred the value index of entries until it is built again.")).toBeVisible();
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

test("an administrator sets the cores one query may use and the server keeps the number", async ({ page, browser }) => {
  const setup = await admin();
  await setup.createUser("lena", "lena's password");
  const before = await setup.limits();
  expect(before.keptQueryCores).toBeUndefined();
  const byDefault = `Default (${before.defaultQueryCores})`;
  try {
    await login(page);
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    await sections(page).getByRole("button", { name: "Limits" }).click();
    const picker = page.getByRole("combobox", { name: "Cores one query may use" });
    await expect(picker).toContainText(byDefault);

    // The server takes the number at once, for everyone.
    await choose(picker, "2");
    await expect(page.getByText("A query may now use 2 cores.")).toBeVisible();
    await expect(picker).toContainText("2");
    expect(await setup.limits()).toEqual({ ...before, queryCores: 2, keptQueryCores: 2 });
    await choose(picker, "1");
    await expect(page.getByText("A query may now use 1 core.")).toBeVisible();
    expect((await setup.limits()).queryCores).toBe(1);

    // It is read from the server again when the section opens.
    await sections(page).getByRole("button", { name: "My account" }).click();
    await sections(page).getByRole("button", { name: "Limits" }).click();
    await expect(picker).toContainText("1");

    // Back to the default: the number is forgotten.
    await choose(picker, byDefault);
    await expect(page.getByText("The number set here is forgotten.")).toBeVisible();
    await expect(picker).toContainText(byDefault);
    expect(await setup.limits()).toEqual(before);

    // Others do not see the section, and the server refuses them.
    const as = await loginAs(browser, "lena", "lena's password");
    await as.getByRole("button", { name: "Settings", exact: true }).click();
    await expect(sections(as).getByRole("button", { name: "My account" })).toBeVisible();
    await expect(sections(as).getByRole("button", { name: "Limits" })).toHaveCount(0);
    await as.context().close();
    const lena = await connect({
      port: Number(process.env.URDR_PORT),
      ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
      username: "lena",
      password: "lena's password",
    });
    await expect(lena.limits()).rejects.toThrow(/administrator/);
    await expect(lena.setQueryCores(1)).rejects.toThrow(/administrator/);
    lena.close();
  } finally {
    // The other tests run on the server's own number.
    await setup.forgetQueryCores();
    await setup.close();
  }
});

test("administrators open folders under the folder root and hosts to queries", async ({ page, browser }) => {
  const root = process.env.URDR_FOLDER_ROOT!;
  const letters = join(root, "letters");
  const setup = await admin();
  await setup.createUser("ines", "ines's password");
  await setup.close();

  await login(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await sections(page).getByRole("button", { name: "Folders and hosts" }).click();
  await expect(page.getByText("No folder is open, so queries read no files.")).toBeVisible();
  await expect(page.getByText(`Folders may be opened under ${root}.`)).toBeVisible();

  // Read and write, then read only: the same folder, changed in place.
  await page.getByRole("button", { name: "Open folder" }).click();
  const field = dialog(page).getByLabel("Folder on the server");
  await expect(field).toHaveValue(`${root}/`);
  await field.fill(letters);
  await dialog(page).getByLabel("Let queries write here too").check();
  await dialog(page).getByRole("button", { name: "Open" }).click();
  await expect(page.getByText(`Queries may now read and write in ${letters}.`)).toBeVisible();
  const folders = page.getByRole("table", { name: "Open folders" });
  const row = folders.getByRole("row", { name: letters });
  await expect(row).toContainText("Read and write");
  await expect(row).toContainText("Studio");
  await row.getByRole("button", { name: "Make read only" }).click();
  await expect(row).toContainText("Read");
  await expect(row).not.toContainText("Read and write");

  // Outside the folder root the server refuses, and the dialog says why.
  await page.getByRole("button", { name: "Open folder" }).click();
  await dialog(page).getByLabel("Folder on the server").fill(join(root, ".."));
  await dialog(page).getByRole("button", { name: "Open" }).click();
  await expect(dialog(page).getByRole("alert")).toContainText("--allow-folder-root");
  await dialog(page).getByRole("button", { name: "Cancel" }).click();

  await page.getByRole("button", { name: "Open host" }).click();
  await dialog(page).getByLabel(/^Host/).fill("*.Example.org");
  await dialog(page).getByRole("button", { name: "Open" }).click();
  await expect(page.getByText("Queries may now fetch from *.Example.org.")).toBeVisible();
  const hosts = page.getByRole("table", { name: "Open hosts" });
  await expect(hosts.getByRole("row", { name: /\*\.example\.org/ })).toContainText("Studio");

  // Others do not see the section, and the server shows them nothing.
  const as = await loginAs(browser, "ines", "ines's password");
  await as.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(sections(as).getByRole("button", { name: "Folders and hosts" })).toHaveCount(0);
  await as.context().close();
  const ines = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "ines",
    password: "ines's password",
  });
  expect(await ines.listSandbox()).toEqual({ folderRoots: [], fixedFolders: [], addedFolders: [], fixedHosts: [], addedHosts: [] });
  await expect(ines.openHost("evil.test")).rejects.toThrow(/administrator/);
  await ines.close();

  await hosts.getByRole("button", { name: "Close *.example.org" }).click();
  await dialog(page).getByRole("button", { name: "Close host" }).click();
  await expect(page.getByText("No host is open, so queries fetch nothing from the web.")).toBeVisible();
  await row.getByRole("button", { name: `Close ${letters}` }).click();
  await dialog(page).getByRole("button", { name: "Close folder" }).click();
  await expect(page.getByText("No folder is open, so queries read no files.")).toBeVisible();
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

  // The user list: Otto's last sign-in, a new user with a generated password and a role.
  await sections(page).getByRole("button", { name: "Users" }).click();
  await expect(page.getByRole("row", { name: /otto/ })).toContainText(/now|min ago/);
  await page.getByLabel("Filter users").fill("ott");
  await expect(page.getByRole("table").getByRole("row")).toHaveCount(2);
  await page.getByLabel("Filter users").fill("");
  await page.getByRole("button", { name: "New user" }).click();
  await dialog(page).getByLabel("Name").fill("pia");
  await dialog(page).getByRole("button", { name: "Generate a password" }).click();
  await expect(dialog(page).getByLabel("Password", { exact: true })).toHaveValue(/^[A-Za-z0-9]{20}$/);
  await dialog(page).getByRole("checkbox", { name: "note-readers" }).check();
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(page.getByRole("row", { name: /pia/ })).toContainText("note-readers");
  await expect(page.getByRole("region", { name: "User pia" }).getByRole("switch", { name: "Role note-readers" })).toHaveAttribute("aria-checked", "true");

  // Roles: the built-in admin role first, members added and removed, a copy with the same grants.
  await sections(page).getByRole("button", { name: "Roles" }).click();
  await expect(page.getByRole("table").getByRole("row").nth(1)).toContainText("admin");
  await expect(page.getByRole("table").getByRole("row").nth(1)).toContainText("Everything");
  await page.getByRole("row", { name: /note-readers/ }).click();
  const readers = page.getByRole("region", { name: "Role note-readers" });
  await expect(readers.getByRole("list", { name: "Members of note-readers" }).getByRole("listitem")).toHaveText([/otto/, /pia/]);
  await readers.getByRole("button", { name: "Remove pia" }).click();
  await expect(readers.getByRole("list", { name: "Members of note-readers" }).getByRole("listitem")).toHaveCount(1);
  await choose(readers.getByLabel("Member to add"), "pia");
  await readers.getByRole("button", { name: "Add member" }).click();
  await expect(readers.getByRole("list", { name: "Members of note-readers" }).getByRole("listitem")).toHaveCount(2);
  await readers.getByRole("button", { name: "Duplicate" }).click();
  await dialog(page).getByLabel("Name of the copy").fill("note-readers-2");
  await dialog(page).getByRole("button", { name: "Duplicate" }).click();
  const copy = page.getByRole("region", { name: "Role note-readers-2" });
  await expect(copy.getByRole("radiogroup", { name: "Level of role note-readers-2 on ledger" }).getByRole("radio", { name: "Read" })).toHaveAttribute("aria-checked", "true");
  await expect(copy).toContainText("No members yet.");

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

test("makes a login token for scripts, which logs in until revoked", async ({ page }) => {
  await login(page);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await sections(page).getByRole("button", { name: "My account" }).click();
  await page.getByRole("button", { name: "Create token…" }).click();
  await dialog(page).getByRole("button", { name: "Create token" }).click();
  const field = dialog(page).getByLabel("Token");
  await expect(field).not.toHaveValue("");
  const token = await field.inputValue();

  // It is an HTTP API bearer token.
  const databases = `https://localhost:${process.env.URDR_PORT}/v1/databases`;
  const bearer = { Authorization: `Bearer ${token}` };
  expect((await page.request.get(databases, { headers: bearer })).status()).toBe(200);

  // Revoked, it no longer logs in.
  await dialog(page).getByRole("button", { name: "Revoke" }).click();
  await expect(dialog(page).getByText("Token (revoked)")).toBeVisible();
  expect((await page.request.get(databases, { headers: bearer })).status()).toBe(401);
  await dialog(page).getByRole("button", { name: "Done" }).click();
  await expect(dialog(page)).toHaveCount(0);
});
