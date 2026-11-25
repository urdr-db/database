// XML editing in document tabs against a live server: open a stored
// document from Browse, see well-formedness problems as you type, format
// it, save it, and be asked first when someone else saved it meanwhile.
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

async function login(page: Page, user = "admin", password = PASSWORD) {
  await page.goto("./");
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill(user);
  await page.getByLabel("Password", { exact: true }).fill(password);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByRole("button", { name: "Browse", exact: true }).click();
}

const editor = (page: Page) => page.getByRole("textbox", { name: "Document" });
const mod = process.platform === "darwin" ? "Meta" : "Control";

/** Replaces the editor's whole text. */
async function typeAll(page: Page, text: string) {
  await editor(page).click();
  await page.keyboard.press(`${mod}+A`);
  // Typing would add closing tags as it goes; inserting does not.
  await page.keyboard.insertText(text);
}

const SOURCE = '<letters><letter n="1"><p>Dear <persName>Haller</persName>, thanks.</p></letter></letters>';

test("edits, checks, formats and saves a stored document", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("editing");
  await c.createCollection("editing", "box");
  await c.storeDocument("editing", "box/one.xml", SOURCE);

  await login(page);
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "editing" }).click();
  await page.getByRole("row", { name: /box Collection/ }).click();
  await page.getByRole("row", { name: /one\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();

  // A document tab, named after the document, with its text.
  const tab = page.getByRole("tab", { name: /one\.xml/ });
  await expect(tab).toHaveAttribute("aria-selected", "true");
  await expect(editor(page)).toHaveText(SOURCE);
  await expect(page.getByRole("button", { name: /^editing \/ box\/one\.xml/ })).toBeVisible();
  await expect(page.getByRole("button", { name: "Problems", exact: true })).toHaveText(/Well-formed/);
  const save = page.getByRole("button", { name: /^Save/ });
  await expect(save).toBeDisabled();

  // A broken end tag is a problem, listed with where it is.
  await typeAll(page, SOURCE.replace("</letters>", "</letter>"));
  await expect(page.getByRole("button", { name: "Problems", exact: true })).toHaveText("1 problem");
  const checks = page.getByRole("region", { name: "Checks" });
  await expect(checks.locator(".message.problem")).toHaveCount(1);
  await expect(checks.locator(".message.problem .where")).toHaveText(/^line 1, column \d+$/);
  await expect(tab.getByLabel("Unsaved changes")).toBeVisible();
  // Saving a document that is not well-formed is refused in Studio.
  await save.click();
  await expect(page.locator(".statusline")).toContainText("Not saved: the document is not well-formed");

  // Fixed and formatted: element-only content gets a line each, the mixed
  // content of <p> stays exactly as written.
  await typeAll(page, SOURCE);
  await expect(page.getByRole("button", { name: "Problems", exact: true })).toHaveText(/Well-formed/);
  await page.getByRole("button", { name: "Format" }).click();
  const formatted = ['<letters>', '  <letter n="1">', "    <p>Dear <persName>Haller</persName>, thanks.</p>", "  </letter>", "</letters>"].join("\n");
  await expect.poll(() => editor(page).evaluate((el) => (el as HTMLElement).innerText.trimEnd())).toBe(formatted.trimEnd());

  // Saved: the server has the new text, and the tab is clean again.
  await page.keyboard.press(`${mod}+S`);
  await expect(page.locator(".statusline")).toContainText("Saved");
  await expect(tab.getByLabel("Unsaved changes")).toHaveCount(0);
  expect(await c.retrieveDocumentText("editing", "box/one.xml")).toBe(formatted);

  // Someone else saves it meanwhile: Studio asks before replacing it.
  await c.storeDocument("editing", "box/one.xml", "<letters/>");
  await typeAll(page, "<letters><letter n=\"2\"/></letters>");
  await save.click();
  const dialog = page.getByRole("dialog", { name: "The stored document has changed" });
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: "Cancel" }).click();
  expect(await c.retrieveDocumentText("editing", "box/one.xml")).toBe("<letters/>");
  await save.click();
  await dialog.getByRole("button", { name: "Replace it" }).click();
  await expect(page.locator(".statusline")).toContainText("Saved");
  expect(await c.retrieveDocumentText("editing", "box/one.xml")).toBe('<letters><letter n="2"/></letters>');

  // Opening the same document again switches to its tab.
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("row", { name: /one\.xml/ }).click();
  await page.getByRole("region", { name: "Preview" }).getByRole("button", { name: "Edit", exact: true }).click();
  await expect(page.getByRole("tab", { name: /one\.xml/ })).toHaveCount(1);

  // Closing a tab with unsaved changes asks first.
  await typeAll(page, "<letters/>");
  await tab.getByRole("button", { name: "Close one.xml" }).click();
  const closing = page.getByRole("dialog", { name: "Close one.xml?" });
  await closing.getByRole("button", { name: "Cancel" }).click();
  await expect(tab).toBeVisible();
  await tab.getByRole("button", { name: "Close one.xml" }).click();
  await closing.getByRole("button", { name: "Close without saving" }).click();
  await expect(page.getByRole("tab", { name: /one\.xml/ })).toHaveCount(0);
  expect(await c.retrieveDocumentText("editing", "box/one.xml")).toBe('<letters><letter n="2"/></letters>');
  c.close();
});

test("a reader can open a document but not change it", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("readonly");
  await c.createCollection("readonly", "c");
  await c.storeDocument("readonly", "c/r.xml", "<r/>");
  await c.createUser("reader-ed", "reader password");
  await c.grant({ user: "reader-ed" }, { privilege: "read", database: "readonly" });
  c.close();

  await login(page, "reader-ed", "reader password");
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "readonly" }).click();
  await page.getByRole("row", { name: /c Collection/ }).click();
  // A double-click opens it as Edit as XML does, read only.
  await page.getByRole("row", { name: /r\.xml/ }).dblclick();
  await expect(editor(page)).toHaveText("<r/>");
  await expect(page.getByText("Read only")).toBeVisible();
  await expect(page.getByRole("button", { name: /^Save/ })).toBeDisabled();
  await expect(page.getByRole("button", { name: "Format" })).toBeDisabled();
  await expect(editor(page)).toHaveAttribute("aria-readonly", "true");
});

const LETTERS_XSD = `<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="letters">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="letter" maxOccurs="unbounded">
          <xs:complexType>
            <xs:sequence><xs:element name="to" type="xs:string"/></xs:sequence>
            <xs:attribute name="n" type="xs:positiveInteger" use="required"/>
          </xs:complexType>
        </xs:element>
      </xs:sequence>
    </xs:complexType>
  </xs:element>
</xs:schema>`;

// A query file stored as a binary resource (decision `binary-store`)
// opens again from Browse, runs, and saves back byte for byte.
test("opens, runs and saves a stored query file", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("saved-scripts");
  await c.createCollection("saved-scripts", "lib");
  await c.storeBinary("saved-scripts", "lib/sum.xq", "1 + 1");
  // A schema is XML, so it opens as XML.
  await c.storeDocument("saved-scripts", "lib/letters.xsd", LETTERS_XSD);

  await login(page);
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "saved-scripts" }).click();
  await page.getByRole("row", { name: /lib Collection/ }).click();
  await expect(page.getByRole("row", { name: /sum\.xq/ })).toContainText("XQuery");

  // Upload takes query files too, stored as binary resources.
  await page.getByLabel("Upload documents").setInputFiles([{ name: "three.xq", mimeType: "text/plain", buffer: Buffer.from("3") }]);
  await expect(page.getByText("Stored 1 document.")).toBeVisible();
  expect((await c.retrieve("saved-scripts", "lib/three.xq")).kind).toBe("binary");

  // The preview shows the query; its menu opens it in the editor.
  await page.getByRole("row", { name: /sum\.xq/ }).click();
  await expect(page.getByRole("region", { name: "Preview" }).getByLabel("Source")).toHaveText("1 + 1");
  await page.getByRole("row", { name: /sum\.xq/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Open in editor" }).click();

  const tab = page.getByRole("tab", { name: /sum\.xq/ });
  await expect(tab).toHaveAttribute("aria-selected", "true");
  const query = page.getByRole("textbox", { name: "Query" });
  await expect(query).toHaveText("1 + 1");
  await page.getByRole("button", { name: /^Run/ }).click();
  await expect(page.locator(".result pre")).toHaveText(["2"]);

  // Changed, it is unsaved until Save stores it back as a binary resource.
  await query.click();
  await page.keyboard.press(`${mod}+A`);
  await page.keyboard.insertText("2 + 2");
  await expect(tab.getByLabel("Unsaved changes")).toBeVisible();
  await page.keyboard.press(`${mod}+S`);
  await expect(page.locator(".statusline")).toContainText("Saved");
  await expect(tab.getByLabel("Unsaved changes")).toHaveCount(0);
  let stored = await c.retrieve("saved-scripts", "lib/sum.xq");
  expect(stored.kind).toBe("binary");
  expect(new TextDecoder().decode(stored.data)).toBe("2 + 2");

  // Someone else saves it meanwhile: Studio asks before replacing it.
  await c.storeBinary("saved-scripts", "lib/sum.xq", "5");
  await query.click();
  await page.keyboard.press(`${mod}+A`);
  await page.keyboard.insertText("3 + 3");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "The stored document has changed" });
  await dialog.getByRole("button", { name: "Replace it" }).click();
  await expect(page.locator(".statusline")).toContainText("Saved");
  stored = await c.retrieve("saved-scripts", "lib/sum.xq");
  expect(new TextDecoder().decode(stored.data)).toBe("3 + 3");

  // A double-click opens it too, in the same tab.
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("row", { name: /sum\.xq/ }).dblclick();
  await expect(page.getByRole("tab", { name: /sum\.xq/ })).toHaveCount(1);
  await expect(tab).toHaveAttribute("aria-selected", "true");

  // The schema opens as XML, from its menu or with a double-click.
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("row", { name: /letters\.xsd/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();
  await expect(page.getByRole("tab", { name: /letters\.xsd/ })).toHaveAttribute("aria-selected", "true");
  await expect(editor(page)).toContainText("xs:schema");
  await page.getByRole("tab", { name: /letters\.xsd/ }).getByRole("button", { name: "Close letters.xsd" }).click();
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("row", { name: /letters\.xsd/ }).dblclick();
  await expect(page.getByRole("tab", { name: /letters\.xsd/ })).toHaveAttribute("aria-selected", "true");
  await expect(editor(page)).toContainText("xs:schema");
  c.close();
});

test("a reader can open a stored query file but not change it", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("locked-scripts");
  await c.createCollection("locked-scripts", "c");
  await c.storeBinary("locked-scripts", "c/q.xq", "42");
  await c.createUser("reader-q", "reader password");
  await c.grant({ user: "reader-q" }, { privilege: "read", database: "locked-scripts" });
  c.close();

  await login(page, "reader-q", "reader password");
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "locked-scripts" }).click();
  await page.getByRole("row", { name: /c Collection/ }).click();
  await page.getByRole("row", { name: /q\.xq/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Open in editor" }).click();
  const query = page.getByRole("textbox", { name: "Query" });
  await expect(query).toHaveText("42");
  await expect(query).toHaveAttribute("aria-readonly", "true");
  await expect(page.getByRole("button", { name: "Save", exact: true })).toBeDisabled();
});


test("checks a document against the schema it names", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("schemas");
  await c.createCollection("schemas", "letters");
  await c.createCollection("schemas", "xsd");
  await c.storeDocument("schemas", "xsd/letters.xsd", LETTERS_XSD);
  const head = '<letters xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="../xsd/letters.xsd">';
  await c.storeDocument("schemas", "letters/a.xml", `${head}<letter n="1"><to>Ada</to></letter></letters>`);
  await c.storeDocument("schemas", "letters/plain.xml", "<letters/>");
  c.close();

  await login(page);
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "schemas" }).click();
  await page.getByRole("row", { name: /letters Collection/ }).click();
  await page.getByRole("row", { name: /a\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();

  // Valid against the schema its location hint names.
  const state = page.getByRole("button", { name: "Problems", exact: true });
  await expect(state).toHaveText("Valid");
  await expect(state).toHaveAttribute("title", "Valid against /schemas/xsd/letters.xsd");

  // A schema error is listed with the line of the element it is on.
  await typeAll(page, `${head}\n<letter n="1"><to>Ada</to></letter>\n<letter n="0"><to>Bo</to></letter>\n</letters>`);
  await expect(state).toHaveText("1 problem");
  const checks = page.getByRole("region", { name: "Checks" });
  const problem = checks.locator(".message.problem");
  await expect(problem.locator(".code-name")).toHaveText("Schema");
  await expect(problem.locator(".constraint")).toHaveText(/^cvc-/);
  await expect(problem.locator(".where")).toHaveText(/^line 3, column \d+$/);
  // A click anywhere in the entry, not only on its place, moves the cursor there.
  await problem.locator("pre").click();
  await expect(page.getByText(/^Ln 3, Col \d+$/)).toBeVisible();

  // A document that names no schema is only checked for well-formedness,
  // and Studio says why.
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("row", { name: /plain\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();
  await expect(state).toHaveText("Well-formed");
  await expect(checks).toContainText("Not checked against a schema");
});

test("asks once before schemas are downloaded over plain http", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("plainhttp");
  await c.createCollection("plainhttp", "box");
  // tei-c.org is a listed site (e2e/server.ts); the address is plain http.
  const hinted = '<?xml-model href="http://tei-c.org/release/tei_all.rng" schematypens="http://relaxng.org/ns/structure/1.0"?><TEI/>';
  await c.storeDocument("plainhttp", "box/tei.xml", hinted);

  await login(page);
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "plainhttp" }).click();
  await page.getByRole("row", { name: /box Collection/ }).click();
  await page.getByRole("row", { name: /tei\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();

  // Nothing is downloaded until the user answers, told the dangers.
  const ask = page.getByRole("dialog", { name: "Download schemas over plain http?" });
  await expect(ask).toBeVisible();
  await expect(ask).toContainText("http://tei-c.org/release/tei_all.rng");
  await expect(ask).toContainText("anyone between the server and the site");
  await ask.getByRole("button", { name: "Don't allow" }).click();
  await expect(ask).toBeHidden();

  // Answered: not asked again as the text changes.
  await typeAll(page, hinted.replace("<TEI/>", "<TEI><x/></TEI>"));
  await expect(page.getByRole("button", { name: "Problems", exact: true })).toHaveText(/Well-formed/);
  await page.waitForTimeout(1500);
  await expect(ask).toBeHidden();
});

test("every file tab has a More menu with its kind's actions", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);
  const c = await admin();
  await c.createDatabase("more-menu");
  await c.createCollection("more-menu", "box");
  await c.storeDocument("more-menu", "box/one.xml", SOURCE);
  await c.storeDocument("more-menu", "box/letters.rng", '<element name="letters" xmlns="http://relaxng.org/ns/structure/1.0"><empty/></element>');
  c.close();
  const more = page.getByRole("button", { name: "More", exact: true });
  const items = () => page.getByRole("menu", { name: "More" }).getByRole("menuitem");
  const open = async (name: RegExp) => {
    await page.getByRole("button", { name: "Browse", exact: true }).click();
    await page.getByRole("row", { name }).click({ button: "right" });
    await page.getByRole("menuitem", { name: "Edit as XML" }).click();
    await expect(page.getByRole("tab", { name })).toHaveAttribute("aria-selected", "true");
  };

  await login(page);
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "more-menu" }).click();
  await page.getByRole("row", { name: /box Collection/ }).click();

  // A document: what it is for, the editing helpers, then where it lives.
  await open(/one\.xml/);
  // The toolbar: where it lives first, then text-only buttons; the
  // More button is the only icon (docs/studio/design.md, Editor toolbar).
  await expect(page.locator(".document-bar .located")).toHaveText("more-menu / box/one.xml");
  await expect(page.locator(".document-bar .tools .btn")).toHaveText(["", "Format", "Save"]);
  await expect(page.locator(".document-bar .tools .btn svg")).toHaveCount(1);
  await more.click();
  await expect(items()).toHaveText([
    "Query this document",
    "Transform with a new stylesheet",
    /^Find and replace/,
    /^Go to line/,
    /^Comment line/,
    "Copy document",
    "Downloadone.xml",
    "Copy pathmore-menu/box/one.xml",
    "Show in Browse",
  ]);
  // Transform opens a stylesheet over this document, with its own menu.
  await page.getByRole("menuitem", { name: "Transform with a new stylesheet" }).click();
  await expect(page.getByRole("tab", { name: /Stylesheet 1/ })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("button", { name: /^Source more-menu \/ box\/one\.xml/ })).toBeVisible();
  await more.click();
  await expect(items()).toHaveText([/^Find and replace/, /^Go to line/, /^Comment line/, "Duplicate tab", "Copy stylesheet", /^Download/]);
  await page.keyboard.press("Escape");

  // A schema adds the line that links documents to it.
  await open(/letters\.rng/);
  await more.click();
  await page.getByRole("menuitem", { name: /^Copy link for documents/ }).click();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
    '<?xml-model href="/more-menu/box/letters.rng" type="application/xml" schematypens="http://relaxng.org/ns/structure/1.0"?>',
  );
});
