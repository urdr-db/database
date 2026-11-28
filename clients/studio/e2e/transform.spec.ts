// Running XSLT in stylesheet tabs, and checking stored documents against
// their schema from Browse, against a live server.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";
import { choose, newStylesheetTab, noteSent, sentWith } from "./controls";

function admin() {
  return connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
}

async function login(page: Page) {
  await page.goto("./");
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByRole("button", { name: "Browse", exact: true })).toBeVisible();
}

const editor = (page: Page) => page.getByRole("textbox", { name: "Document" });
const mod = process.platform === "darwin" ? "Meta" : "Control";

async function typeAll(page: Page, text: string) {
  await editor(page).click();
  await page.keyboard.press(`${mod}+A`);
  await page.keyboard.insertText(text);
}

async function openCollection(page: Page, database: string, collection: string) {
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: database }).click();
  await page.getByRole("row", { name: new RegExp(`${collection} Collection`) }).click();
}

const LETTER = '<letter n="7"><to>Ada</to><body>Thanks for the <b>tables</b>.</body></letter>';

const PAGES = `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:param name="title" select="'Letter'"/>
  <xsl:output method="html"/>
  <xsl:template match="/letter">
    <html><body><h1><xsl:value-of select="$title, @n"/></h1><p>To <xsl:value-of select="to"/></p></body></html>
    <xsl:result-document href="index.xml" method="xml">
      <index><entry n="{@n}"/></index>
    </xsl:result-document>
  </xsl:template>
</xsl:stylesheet>`;

test("runs a new stylesheet over a stored document", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("xslt");
  await c.createCollection("xslt", "letters");
  await c.storeDocument("xslt", "letters/l7.xml", LETTER);
  c.close();

  await login(page);
  await page.getByRole("button", { name: "Query", exact: true }).click();
  await newStylesheetTab(page);
  const tab = page.getByRole("tab", { name: /Stylesheet 1/ });
  await expect(tab).toHaveAttribute("aria-selected", "true");
  await expect(page.locator(".statusline")).toContainText("XSLT");
  await expect(page.getByRole("region", { name: "Results" })).toContainText("Pick a Source document");

  // The source document and a parameter.
  await page.getByRole("button", { name: /^Source none/ }).click();
  const source = page.getByRole("form", { name: "Source document" });
  await source.getByLabel("Database").fill("xslt");
  await source.getByLabel("Document path").fill("letters/l7.xml");
  await source.getByRole("button", { name: "Apply" }).click();
  await expect(page.getByRole("button", { name: /^Source xslt \/ letters\/l7\.xml/ })).toBeVisible();
  await page.getByRole("button", { name: /^Parameters none/ }).click();
  const params = page.getByRole("form", { name: "Stylesheet parameters" });
  await params.getByLabel("Parameters").fill("title = Brief");
  await params.getByRole("button", { name: "Apply" }).click();
  await expect(page.getByRole("button", { name: /^Parameters 1 set/ })).toBeVisible();

  await typeAll(page, PAGES);
  await expect(page.getByRole("button", { name: "Problems", exact: true })).toHaveText(/Well-formed/);
  await page.getByRole("button", { name: /^Run/ }).click();

  // The principal result first, then the result document.
  const results = page.getByRole("region", { name: "Results" });
  const outputs = results.locator(".output");
  await expect(outputs).toHaveCount(2);
  const principal = results.getByRole("listitem", { name: "Principal result" });
  await expect(principal.locator(".meta")).toContainText("html");
  await expect(principal.locator("pre")).toContainText("Brief 7");
  await expect(results.getByRole("listitem", { name: "index.xml" }).locator("pre")).toContainText('<entry n="7"/>');
  await expect(page.getByRole("tab", { name: /Results/ }).locator(".count")).toHaveText("2");

  // HTML can be previewed as a page, in a sandbox without Studio's origin
  // (decision `preview-page`).
  await principal.getByRole("button", { name: "Preview" }).click();
  const frame = principal.locator("iframe");
  await expect(frame).toHaveAttribute("sandbox", "allow-scripts");
  await expect(page.frameLocator(".output-preview").locator("h1")).toHaveText("Brief 7");

  // A static error is shown under Messages; Ctrl+Enter runs again.
  await typeAll(page, PAGES.replace("<xsl:value-of select=\"to\"/>", "<xsl:frobnicate/>"));
  await editor(page).press(`${mod}+Enter`);
  const messages = page.getByRole("region", { name: "Results" }).getByRole("alert");
  await expect(messages.locator(".code-name")).toHaveText(/XTSE0010/);

  // The tab comes back after a reload, with its source and parameters.
  await page.reload();
  // A reload stays logged in (decision `login-tokens`).
  await page.getByRole("button", { name: "Query", exact: true }).click();
  await page.getByRole("tab", { name: /Stylesheet 1/ }).click();
  await expect(page.getByRole("button", { name: /^Source xslt \/ letters\/l7\.xml/ })).toBeVisible();
  await expect(page.getByRole("button", { name: /^Parameters 1 set/ })).toBeVisible();
});

const TALKS = `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:template name="main">
    <xsl:message>first note</xsl:message>
    <xsl:message>second note</xsl:message>
    <xsl:assert test="1 = 2">numbers disagree</xsl:assert>
    <done/>
  </xsl:template>
</xsl:stylesheet>`;

test("a stylesheet tab asks the server for fewer cores", async ({ page }) => {
  await noteSent(page);
  await login(page);
  await page.getByRole("button", { name: "Query", exact: true }).click();
  await newStylesheetTab(page);
  await page.getByRole("button", { name: /^Parameters none/ }).click();
  const params = page.getByRole("form", { name: "Stylesheet parameters" });
  await params.getByLabel("Initial template").fill("main");
  await params.getByRole("button", { name: "Apply" }).click();
  await typeAll(page, TALKS);
  // `Transform.cores` is field 12 of the request: 60 and then the number.
  // Auto sends none; 1 is sent, and the run gives the same.
  const results = page.getByRole("region", { name: "Results" });
  await page.getByRole("button", { name: /^Run/ }).click();
  await expect(results.locator(".output pre")).toContainText("<done/>");
  const auto = await sentWith(page, "numbers disagree");
  expect(auto.length).toBeGreaterThan(0);
  expect(auto.some((frame) => frame.includes("6001"))).toBe(false);
  await choose(page.getByRole("combobox", { name: "Cores" }), "1");
  await page.getByRole("button", { name: /^Run/ }).click();
  await expect.poll(async () => (await sentWith(page, "numbers disagree")).some((frame) => frame.includes("6001"))).toBe(true);
  await expect(results.locator(".output pre")).toContainText("<done/>");
});

test("shows a stylesheet's messages and checks xsl:assert when asked", async ({ page }) => {
  await login(page);
  await page.getByRole("button", { name: "Query", exact: true }).click();
  await newStylesheetTab(page);
  await page.getByRole("button", { name: /^Parameters none/ }).click();
  let params = page.getByRole("form", { name: "Stylesheet parameters" });
  await params.getByLabel("Initial template").fill("main");
  await params.getByRole("button", { name: "Apply" }).click();
  await typeAll(page, TALKS);
  await page.getByRole("button", { name: /^Run/ }).click();

  // Assertions are off: the run succeeds, and its messages are counted
  // under Messages, in the order the stylesheet made them.
  const results = page.getByRole("region", { name: "Results" });
  await expect(results.locator(".output pre")).toContainText("<done/>");
  const messagesTab = page.getByRole("tab", { name: /Messages/ });
  await expect(messagesTab.locator(".count")).toHaveText("2");
  await messagesTab.click();
  await expect(results.locator(".message pre")).toHaveText(["first note", "second note"]);

  // With assertions on, the false one stops the run; the messages made
  // before it show under the error, and the assertion's own text too.
  await page.getByRole("button", { name: /^Parameters template main/ }).click();
  params = page.getByRole("form", { name: "Stylesheet parameters" });
  await params.getByLabel(/Check xsl:assert/).check();
  await params.getByRole("button", { name: "Apply" }).click();
  await expect(page.getByRole("button", { name: /^Parameters template main, assertions on/ })).toBeVisible();
  await page.getByRole("button", { name: /^Run/ }).click();
  await expect(results.getByRole("alert").locator(".code-name")).toHaveText(/XTMM9001/);
  const texts = results.locator(".message pre");
  await expect(texts).toHaveCount(4);
  await expect(texts.nth(1)).toHaveText("first note");
  await expect(texts.nth(2)).toHaveText("second note");
  await expect(texts.nth(3)).toContainText("numbers disagree");

  // The choice comes back after a reload.
  // Tabs are kept a moment after the last change.
  await expect.poll(() => page.evaluate(() => localStorage.getItem("urdr-studio.tabs") ?? "")).toContain('"assertions":true');
  await page.reload();
  await page.getByRole("button", { name: "Query", exact: true }).click();
  await page.getByRole("tab", { name: /Stylesheet 1/ }).click();
  await expect(page.getByRole("button", { name: /^Parameters template main, assertions on/ })).toBeVisible();
});

const WARNS = `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:mode name="m" warning-on-no-match="yes"/>
  <xsl:template name="xsl:initial-template">
    <xsl:message>before</xsl:message>
    <xsl:variable name="e"><e/></xsl:variable>
    <xsl:apply-templates select="$e" mode="m"/>
    <done/>
  </xsl:template>
</xsl:stylesheet>`;

test("labels a mode's warnings apart from xsl:message", async ({ page }) => {
  await login(page);
  await page.getByRole("button", { name: "Query", exact: true }).click();
  await newStylesheetTab(page);
  await typeAll(page, WARNS);
  await page.getByRole("button", { name: /^Run/ }).click();

  const results = page.getByRole("region", { name: "Results" });
  await expect(results.locator(".output pre")).toContainText("<done/>");
  await page.getByRole("tab", { name: /Messages/ }).click();
  const first = results.locator(".message").first();
  await expect(first.locator(".code-name")).toHaveText("xsl:message");
  await expect(first.locator("pre")).toHaveText("before");
  const warning = results.locator(".message").filter({ has: page.locator(".code-name", { hasText: "mode warning" }) }).first();
  await expect(warning.locator("pre")).toHaveText(/^no template rule matches/);
});

test("says a schema in a stylesheet tab is not a stylesheet, without running it", async ({ page }) => {
  await login(page);
  await page.getByRole("button", { name: "Query", exact: true }).click();
  await newStylesheetTab(page);
  await typeAll(
    page,
    `<?xml version="1.0" encoding="UTF-8"?>
<!-- a comment first, as editors leave them -->
<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" elementFormDefault="qualified">
  <xs:element name="TEI" type="xs:string"/>
</xs:schema>`,
  );
  await editor(page).press(`${mod}+Enter`);
  const message = page.getByRole("region", { name: "Results" }).getByRole("alert");
  await expect(message).toContainText("This is an XML Schema, not an XSLT stylesheet");
  await expect(message).toContainText("xsi:noNamespaceSchemaLocation");
  // Nothing went to the server, so there is no XSLT error code.
  await expect(message.locator(".code-name")).toHaveCount(0);
  await expect(page.locator(".statusline")).toContainText("Not run");
});

test("opens a stored stylesheet from Browse and runs it where it is stored", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("sheets");
  await c.createCollection("sheets", "xsl");
  await c.createCollection("sheets", "data");
  await c.storeDocument("sheets", "data/l7.xml", LETTER);
  // The main stylesheet imports a module next to it, by a relative URI.
  await c.storeDocument(
    "sheets",
    "xsl/common.xsl",
    `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"><xsl:template match="to">Dear <xsl:value-of select="."/></xsl:template></xsl:stylesheet>`,
  );
  await c.storeDocument(
    "sheets",
    "xsl/main.xsl",
    `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"><xsl:import href="common.xsl"/><xsl:output method="text"/><xsl:template match="/letter"><xsl:apply-templates select="to"/></xsl:template></xsl:stylesheet>`,
  );
  c.close();

  await login(page);
  await openCollection(page, "sheets", "xsl");
  await page.getByRole("row", { name: /main\.xsl/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Open as stylesheet" }).click();
  await expect(page.getByRole("button", { name: /^sheets \/ xsl\/main\.xsl/ })).toBeVisible();
  await expect(page.getByRole("button", { name: /^Save/ })).toBeDisabled();

  await page.getByRole("button", { name: /^Source none/ }).click();
  const source = page.getByRole("form", { name: "Source document" });
  await source.getByLabel("Database").fill("sheets");
  await source.getByLabel("Document path").fill("data/l7.xml");
  await source.getByRole("button", { name: "Apply" }).click();
  await page.getByRole("button", { name: /^Run/ }).click();
  const principal = page.getByRole("region", { name: "Results" }).getByRole("listitem", { name: "Principal result" });
  await expect(principal.locator(".meta")).toContainText("text");
  await expect(principal.locator("pre")).toHaveText("Dear Ada");
});

test("runs in an initial mode over an open tab's unsaved text", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("xslt-tab");
  await c.createCollection("xslt-tab", "letters");
  await c.storeDocument("xslt-tab", "letters/l7.xml", LETTER);
  c.close();

  await login(page);
  await openCollection(page, "xslt-tab", "letters");
  await page.getByRole("row", { name: /l7\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();
  await expect(editor(page)).toContainText("Ada");
  // Changed, not saved: the run sees the text as it is now.
  await typeAll(page, '<letter n="8"><to>Grace</to></letter>');

  await newStylesheetTab(page);
  await typeAll(
    page,
    `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="text"/>
  <xsl:template match="/">default</xsl:template>
  <xsl:template match="/" mode="names">Hello <xsl:value-of select="letter/to"/></xsl:template>
</xsl:stylesheet>`,
  );
  await page.getByRole("button", { name: /^Source none/ }).click();
  await page.getByRole("form", { name: "Source document" }).getByRole("group", { name: "Open tabs" }).getByRole("button", { name: /l7\.xml/ }).click();
  await expect(page.getByRole("button", { name: /^Source tab .*l7\.xml/ })).toBeVisible();

  // A run starts in a template or a mode, not both.
  await page.getByRole("button", { name: /^Parameters none/ }).click();
  const params = page.getByRole("form", { name: "Stylesheet parameters" });
  await params.getByLabel("Initial template").fill("main");
  await params.getByLabel("Initial mode").fill("names");
  await expect(params.getByRole("alert")).toContainText("not both");
  await expect(params.getByRole("button", { name: "Apply" })).toBeDisabled();
  await params.getByLabel("Initial template").fill("");
  await params.getByRole("button", { name: "Apply" }).click();
  await expect(page.getByRole("button", { name: /^Parameters mode names/ })).toBeVisible();

  await page.getByRole("button", { name: /^Run/ }).click();
  const principal = page.getByRole("region", { name: "Results" }).getByRole("listitem", { name: "Principal result" });
  await expect(principal.locator("pre")).toHaveText("Hello Grace");
});

test("transforms a document from Browse with a new stylesheet", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("xslt-browse");
  await c.createCollection("xslt-browse", "letters");
  await c.storeDocument("xslt-browse", "letters/l7.xml", LETTER);
  c.close();

  await login(page);
  await openCollection(page, "xslt-browse", "letters");
  await page.getByRole("row", { name: /l7\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Transform with XSLT" }).click();
  await expect(page.getByRole("button", { name: /^Source xslt-browse \/ letters\/l7\.xml/ })).toBeVisible();
  // The new stylesheet copies its source unchanged.
  await page.getByRole("button", { name: /^Run/ }).click();
  const principal = page.getByRole("region", { name: "Results" }).getByRole("listitem", { name: "Principal result" });
  await expect(principal.locator("pre")).toContainText("<b>tables</b>");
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

test("checks a collection against the schemas its documents name", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("checks");
  await c.createCollection("checks", "xsd");
  await c.createCollection("checks", "letters");
  await c.createCollection("checks", "letters/old");
  await c.storeDocument("checks", "xsd/letters.xsd", LETTERS_XSD);
  const head = (up: string) => `<letters xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="${up}xsd/letters.xsd">`;
  await c.storeDocument("checks", "letters/good.xml", `${head("../")}<letter n="1"><to>Ada</to></letter></letters>`);
  await c.storeDocument("checks", "letters/bad.xml", `${head("../")}\n<letter n="1"><to>Ada</to></letter>\n<letter n="0"><to>Bo</to></letter>\n</letters>`);
  await c.storeDocument("checks", "letters/plain.xml", "<letters/>");
  await c.storeDocument("checks", "letters/old/older.xml", `${head("../../")}<letter n="2"><to>Cy</to></letter></letters>`);
  c.close();

  await login(page);
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "checks" }).click();
  await page.getByRole("row", { name: /letters Collection/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Check against schema…" }).click();
  const dialog = page.getByRole("dialog", { name: "Check documents against their schema" });
  await dialog.getByRole("button", { name: "Check", exact: true }).click();

  await expect(dialog.getByRole("status")).toHaveText("Checked 4 of 4 documents · 2 valid · 1 invalid · 1 not checked");
  const results = dialog.getByRole("list", { name: "Schema check results" });
  const bad = results.locator(".check-result.invalid");
  await expect(bad.locator(".path")).toHaveText("letters/bad.xml");
  await expect(bad.locator(".verdict")).toHaveText("1 issue");
  await expect(bad.locator(".issues .where")).toHaveText(/^line 3, column \d+$/);
  await expect(bad.locator(".issues .constraint")).toHaveText(/^cvc-/);
  await expect(results.locator(".check-result.valid .path")).toHaveText(["letters/good.xml", "letters/old/older.xml"]);

  // Only the documents that need a look.
  await dialog.getByLabel("Only show problems").check();
  await expect(results.locator(".check-result")).toHaveCount(2);

  // A schema named in the dialog is used for every document.
  await dialog.getByRole("textbox", { name: /^Schema/ }).fill("/checks/xsd/letters.xsd");
  await dialog.getByLabel("Include sub-collections").uncheck();
  await dialog.getByRole("button", { name: "Check again" }).click();
  await expect(dialog.getByRole("status")).toHaveText("Checked 3 of 3 documents · 1 valid · 2 invalid");

  // Open takes the document to the editor, which lists the same problem.
  await results.getByRole("button", { name: "Open letters/bad.xml" }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByRole("tab", { name: /bad\.xml/ })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("button", { name: "Problems", exact: true })).toHaveText("1 problem");
});
