// Ids and references in document tabs, checked in the browser
// (`src/editor/xmlrefs.ts`): duplicate and malformed ids, TEI pointers
// (`#id`) and DTD IDREFs to ids nothing has, and ids suggested in the
// attributes that refer to them.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";

function admin() {
  return connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
}

async function open(page: Page, database: string, name: string) {
  await page.goto("./");
  await page.evaluate(() => localStorage.removeItem("urdr-studio.tabs"));
  await page.reload();
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: database }).click();
  await page.getByRole("row", { name: /box Collection/ }).click();
  await page.getByRole("row", { name: new RegExp(name.replace(".", "\\.")) }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();
}

const editor = (page: Page) => page.getByRole("textbox", { name: "Document" });
const state = (page: Page) => page.getByRole("button", { name: "Problems", exact: true });
const problems = (page: Page) => page.getByRole("region", { name: "Checks" }).locator(".message.problem");

async function typeAll(page: Page, text: string) {
  await editor(page).click();
  await page.keyboard.press("ControlOrMeta+A");
  await page.keyboard.insertText(text);
}

const TEI = [
  '<TEI xmlns="http://www.tei-c.org/ns/1.0"><text><body>',
  '<p xml:id="intro">See <ref target="#intro #gone">here</ref>, <persName ref="#haller">Haller</persName>.</p>',
  '<p xml:id="intro">Again.</p>',
  '<p xml:id="haller-bio" corresp="people.xml#haller #xpath(//p)">Bio.</p>',
  "</body></text></TEI>",
].join("\n");

test("flags duplicate ids and TEI pointers to ids nothing has", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("refs-tei");
  await c.createCollection("refs-tei", "box");
  await c.storeDocument("refs-tei", "box/letter.xml", TEI);
  c.close();

  await open(page, "refs-tei", "letter.xml");
  await expect(state(page)).toHaveText("3 problems");
  await expect(problems(page).locator(".code-name")).toHaveText(["References", "References", "References"]);
  await expect(problems(page).locator("pre")).toHaveText([
    'Nothing in this document has xml:id "gone".',
    'Nothing in this document has xml:id "haller".',
    'The id "intro" is used twice: <p> on line 2 has it already.',
  ]);
  await expect(problems(page).locator(".where")).toHaveText(["line 2, column 44", "line 2, column 78", "line 3, column 12"]);
  // Pointers into other documents and XPointer forms are left alone.
  await expect(problems(page).filter({ hasText: "people.xml" })).toHaveCount(0);

  // Fixing them clears the list.
  await typeAll(page, TEI.replace(" #gone", "").replace("#haller\"", "#haller-bio\"").replace('<p xml:id="intro">Again', '<p xml:id="again">Again'));
  await expect(state(page)).toHaveText("Well-formed");

  // A pointer's value suggests the document's ids, as #id.
  await typeAll(page, TEI.replace('<ref target="#intro #gone">', '<ref target="#intro ">'));
  // Into the value, after the space.
  await page.keyboard.press("ControlOrMeta+Home");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Home");
  const line = '<p xml:id="intro">See <ref target="#intro ';
  for (let i = 0; i < line.length; i++) await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ControlOrMeta+Space");
  const list = page.getByRole("listbox");
  await expect(list.getByRole("option", { name: /#haller-bio/ })).toBeVisible();
  await expect(list.getByRole("option", { name: /#intro/ })).toBeVisible();
  await page.keyboard.type("#hal");
  await page.waitForTimeout(150);
  await page.keyboard.press("Enter");
  await expect(editor(page)).toContainText('target="#intro #haller-bio"');
});

test("checks the IDREFs a document's DTD declares", async ({ page }) => {
  const doc = [
    "<!DOCTYPE letters [",
    "  <!ATTLIST letter key ID #IMPLIED reply IDREF #IMPLIED>",
    "]>",
    '<letters><letter key="l1"/><letter key="l2" reply="l1"/><letter reply="l9"/><letter key="1x"/></letters>',
  ].join("\n");
  const c = await admin();
  await c.createDatabase("refs-dtd");
  await c.createCollection("refs-dtd", "box");
  await c.storeDocument("refs-dtd", "box/letters.xml", doc);
  c.close();

  await open(page, "refs-dtd", "letters.xml");
  // The server keeps no DOCTYPE, so the test types it.
  await expect(editor(page)).toContainText("letters");
  await typeAll(page, doc);
  await expect(state(page)).toHaveText("2 problems");
  await expect(problems(page).locator("pre")).toHaveText([
    'No element has the id "l9".',
    '"1x" cannot be an id: an id starts with a letter or "_" and has no spaces or ":".',
  ]);
  await expect(problems(page).locator(".code-name.error")).toHaveCount(2);
});

test("leaves DTD ids to the server when it validates the DTD", async ({ page }) => {
  // Declaring the elements makes the internal subset a DTD the server
  // validates against (protocol 1.7), which checks IDREF targets itself.
  const doc = [
    "<!DOCTYPE letters [",
    "  <!ELEMENT letters (letter*)>",
    "  <!ELEMENT letter EMPTY>",
    "  <!ATTLIST letter key ID #IMPLIED reply IDREF #IMPLIED>",
    "]>",
    '<letters><letter key="l1"/><letter reply="l9"/></letters>',
  ].join("\n");
  const c = await admin();
  await c.createDatabase("refs-dtd-server");
  await c.createCollection("refs-dtd-server", "box");
  await c.storeDocument("refs-dtd-server", "box/letters.xml", "<letters/>");
  c.close();

  await open(page, "refs-dtd-server", "letters.xml");
  await expect(editor(page)).toContainText("letters");
  await typeAll(page, doc);
  await expect(state(page)).toHaveText("1 problem");
  await expect(problems(page).locator(".code-name")).toHaveText(["Schema"]);
  await expect(problems(page).locator("pre")).toContainText("l9");
});
