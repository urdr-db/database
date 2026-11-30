// Element actions as in Oxygen XML Editor, and the keymap presets that
// put them on keys (issue #666): Surround with Tags with the schema's
// list split in two, Surround with the Last Tag, Delete Element Tags,
// Split, Join and Rename; the Keys setting; the Oxygen and XMLSpy keys.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";

async function login(page: Page) {
  await page.goto("./");
  await page.evaluate(() => {
    localStorage.removeItem("urdr-studio.tabs");
    localStorage.removeItem("urdr-studio.history");
    localStorage.removeItem("urdr-studio.keymap");
  });
  await page.reload();
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
}

/** The editor's text, without any ghost text drawn in it. */
const text = (page: Page) =>
  page.getByRole("textbox", { name: "Document" }).evaluate((el) => {
    const copy = el.cloneNode(true) as HTMLElement;
    copy.querySelectorAll(".cm-ghost").forEach((g) => g.remove());
    return [...copy.querySelectorAll(".cm-line")].map((l) => l.textContent).join("\n");
  });

/** Replaces the document's text, with the cursor right after `at`, or
 * `at` selected when `select` is set. */
async function setDoc(page: Page, doc: string, at: string, select = false) {
  const editor = page.getByRole("textbox", { name: "Document" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  const i = doc.indexOf(at) + at.length;
  // The text after the cursor first, then what goes before it, which
  // leaves the cursor in place.
  await page.keyboard.insertText(doc.slice(i));
  await page.keyboard.press("ControlOrMeta+Home");
  await page.keyboard.insertText(doc.slice(0, i));
  if (select) for (let k = 0; k < at.length; k++) await page.keyboard.press("Shift+ArrowLeft");
}

const SCHEMA = `<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="p"><xs:complexType mixed="true"><xs:choice minOccurs="0" maxOccurs="unbounded">
    <xs:element ref="hi"/><xs:element ref="name"/><xs:element ref="date"/>
  </xs:choice></xs:complexType></xs:element>
  <xs:element name="hi"><xs:complexType mixed="true"><xs:choice minOccurs="0" maxOccurs="unbounded">
    <xs:element ref="name"/>
  </xs:choice><xs:attribute name="rend" use="required"/></xs:complexType></xs:element>
  <xs:element name="name" type="xs:string"/>
  <xs:element name="date" type="xs:string"/>
</xs:schema>`;

/** A schema that documents its element and attribute, as TEI's do. */
const DOC_SCHEMA = `<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="p"><xs:annotation><xs:documentation>A paragraph of prose.</xs:documentation></xs:annotation>
    <xs:complexType mixed="true"><xs:choice minOccurs="0" maxOccurs="unbounded"><xs:element ref="hi"/></xs:choice></xs:complexType></xs:element>
  <xs:element name="hi"><xs:complexType mixed="true">
    <xs:attribute name="rend" use="required"><xs:annotation><xs:documentation>How the text looks.</xs:documentation></xs:annotation></xs:attribute>
  </xs:complexType></xs:element>
</xs:schema>`;

/** A paragraph whose lang takes a few values. */
const VALUES_SCHEMA = `<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="p"><xs:complexType mixed="true"><xs:attribute name="lang" use="required"><xs:simpleType>
    <xs:restriction base="xs:string"><xs:enumeration value="cs"/><xs:enumeration value="de"/><xs:enumeration value="en"/><xs:enumeration value="la"/><xs:enumeration value="cs-x-middle"/></xs:restriction>
  </xs:simpleType></xs:attribute></xs:complexType></xs:element>
</xs:schema>`;

const DOC = `<p xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="p.xsd">Dear <name>Ann</name> and all</p>`;

/** A list of people that another document points into. */
const PERSONS = `<TEI xmlns="http://www.tei-c.org/ns/1.0"><text><body><listPerson>
<person xml:id="cy"/>
<person xml:id="dee"/>
</listPerson></body></text></TEI>`;

async function openDoc(page: Page) {
  const c = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  if (!(await c.listDatabases()).includes("elements")) {
    await c.createDatabase("elements");
    await c.createCollection("elements", "box");
    await c.storeDocument("elements", "box/p.xsd", SCHEMA);
    await c.storeDocument("elements", "box/one.xml", DOC);
    await c.storeDocument("elements", "box/persons.xml", PERSONS);
    await c.storeDocument("elements", "box/doc.xsd", DOC_SCHEMA);
    await c.storeDocument("elements", "box/v.xsd", VALUES_SCHEMA);
  }
  await c.close();

  await login(page);
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "elements" }).click();
  await page.getByRole("row", { name: /box Collection/ }).click();
  await page.getByRole("row", { name: /one\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();
  await expect(page.getByRole("textbox", { name: "Document" })).toContainText("Dear");
}

async function chooseKeys(page: Page, preset: "Studio" | "Oxygen" | "XMLSpy") {
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type(`Keys: ${preset}`);
  await page.keyboard.press("Enter");
}

test("Oxygen keys: surround with a schema-aware list, delete tags, split, join, rename", async ({ page }) => {
  await openDoc(page);
  await chooseKeys(page, "Oxygen");

  // Ctrl/⌘+E lists what may wrap the selection: hi may also hold the
  // selected <name>, so it comes first; date and name only fit the place.
  await setDoc(page, DOC, "<name>Ann</name>", true);
  const list = page.getByRole("listbox", { name: "Elements allowed here" });
  await expect
    .poll(async () => {
      // The outline arrives after the first check of the text.
      await page.keyboard.press("ControlOrMeta+e");
      const shown = await list.getByRole("option", { name: /^hi/ }).isVisible();
      await page.keyboard.press("Escape");
      return shown;
    })
    .toBe(true);
  await page.keyboard.press("ControlOrMeta+e");
  await expect(list.getByText("Fits the selection")).toBeVisible();
  await expect(list.getByText("Also allowed here")).toBeVisible();
  await expect(list.getByRole("option")).toHaveText([/^hi/, /^date/, /^name/]);
  await expect(list.getByRole("option", { name: /^hi/ })).toContainText("needs rend");
  await page.keyboard.press("Enter");
  // Its required attribute is left to fill, with the cursor in it.
  await page.keyboard.type("i");
  await expect.poll(() => text(page)).toContain('Dear <hi rend="i"><name>Ann</name></hi> and all');

  // Ctrl/⌘+/ wraps with the last tag again.
  await setDoc(page, DOC, "all", true);
  await page.keyboard.press("ControlOrMeta+/");
  await expect.poll(() => text(page)).toContain('and <hi rend="">all</hi></p>');

  // A name typed with attributes is used as typed.
  await setDoc(page, DOC, "Dear", true);
  await page.keyboard.press("ControlOrMeta+e");
  await page.getByRole("combobox", { name: "Element name" }).fill('date when="1750"');
  await page.keyboard.press("Enter");
  await expect.poll(() => text(page)).toContain('<date when="1750">Dear</date> <name>');

  // Delete Element Tags keeps the content.
  await setDoc(page, DOC, "An");
  await page.keyboard.press(process.platform === "darwin" ? "Meta+Alt+x" : "Alt+Shift+x");
  await expect.poll(() => text(page)).toContain("Dear Ann and all</p>");

  // Split and join.
  const two = DOC.replace("<name>Ann</name>", "<name>Ann Smith</name>");
  await setDoc(page, two, "Ann");
  await page.keyboard.press(process.platform === "darwin" ? "Control+Alt+d" : "Alt+Shift+d");
  await expect.poll(() => text(page)).toContain("<name>Ann</name><name> Smith</name>");
  await page.keyboard.press(process.platform === "darwin" ? "Meta+Alt+j" : "Alt+Shift+j");
  await expect.poll(() => text(page)).toContain("<name>Ann Smith</name>");

  // F2 selects both tag names, so typing renames the element.
  await setDoc(page, DOC, "An");
  await page.keyboard.press("F2");
  await page.keyboard.type("persName");
  await expect.poll(() => text(page)).toContain("<persName>Ann</persName>");

  // Ctrl/⌘+Shift+P formats; Ctrl/⌘+L goes to a line.
  await page.keyboard.press("ControlOrMeta+l");
  await expect(page.locator(".cm-panel input[name=line]").first()).toBeVisible();
  await page.keyboard.press("Escape");

  // The right-click menu names Oxygen's keys.
  await page.getByRole("textbox", { name: "Document" }).click({ button: "right" });
  await expect(page.getByRole("menuitem", { name: /Surround with tags/ })).toContainText(process.platform === "darwin" ? "⌘E" : "Ctrl+E");
  await page.keyboard.press("Escape");
});

test("Studio keys keep Emmet on Ctrl+E; the actions stay in the menu; XMLSpy keys", async ({ page }) => {
  await openDoc(page);
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Studio", exact: true }).click();
  const keys = page.getByRole("radiogroup", { name: "Keys" });
  await expect(keys.getByRole("radio", { name: "Studio" })).toHaveAttribute("aria-checked", "true");
  await keys.getByRole("radio", { name: "XMLSpy" }).click();
  await expect(keys.getByRole("radio", { name: "XMLSpy" })).toHaveAttribute("aria-checked", "true");
  await keys.getByRole("radio", { name: "Studio" }).click();

  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
  // Ctrl/⌘+E still expands an Emmet abbreviation.
  await setDoc(page, `${DOC}\nnote`, "note");
  await page.keyboard.press("ControlOrMeta+e");
  await expect.poll(() => text(page)).toContain("<note></note>");

  // Surround from the menu.
  await setDoc(page, DOC, "and all", true);
  await page.getByRole("textbox", { name: "Document" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: /Surround with tags/ }).click();
  await page.getByRole("combobox", { name: "Element name" }).fill("date");
  await page.keyboard.press("Enter");
  await expect.poll(() => text(page)).toContain("<date>and all</date>");

  // XMLSpy: F8 checks the text now and shows its problems.
  await chooseKeys(page, "XMLSpy");
  await setDoc(page, DOC.replace("</name>", "</nam>"), "Dear");
  await page.keyboard.press("F8");
  await expect(page.getByRole("tab", { name: /Problems/ })).toHaveAttribute("aria-selected", "true");
});

test("the caret's path, Copy XPath, Select Element, Go to Matching Tag, schema-aware Format and XPath colours", async ({ page, context }) => {
  await context.grantPermissions(["clipboard-write"]);
  await openDoc(page);
  const status = page.locator(".statusline");

  // The status line names the element the cursor is in; a click copies it.
  const two = `<p xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="p.xsd"><name>Ann</name><name>Bo</name></p>`;
  await setDoc(page, two, "<name>B");
  const path = status.getByRole("button", { name: /^Copy XPath/ });
  await expect(path).toHaveText("/p/name[2]");
  await path.click();
  await expect(status).toContainText("Copied /p/name[2]");
  // So does Copy XPath in the right-click menu.
  await setDoc(page, two, "<name>A");
  await page.getByRole("textbox", { name: "Document" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Copy XPath" }).click({ timeout: 5000 });
  await expect(status).toContainText("Copied /p/name[1]");
  await setDoc(page, two, "<name>B");

  // Select Element, from the menu, selects <name>Bo</name>; again, <p>.
  const editor = page.getByRole("textbox", { name: "Document" });
  const selected = () => page.evaluate(() => getSelection()?.toString() ?? "");
  await editor.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Select element" }).click({ timeout: 5000 });
  await expect.poll(selected).toBe("<name>Bo</name>");

  // Go to Matching Tag (Ctrl+Shift+\) goes from the start tag to the end tag's name.
  await setDoc(page, two, "<name>Ann</name><na");
  await page.keyboard.press("ControlOrMeta+Shift+Backslash");
  await expect(status).toContainText(`Col ${two.lastIndexOf("</name>") + 3}`);
  // And back to the start tag's name.
  await page.keyboard.press("ControlOrMeta+Shift+Backslash");
  await expect(status).toContainText(`Col ${two.indexOf("<name>Bo") + 2}`);

  // Format keeps <p> as written: the schema lets it hold text, so a line
  // break between its children would add text. Once the schema is read.
  await expect(async () => {
    await setDoc(page, two, "<name>B");
    await page.keyboard.press("Shift+Alt+F");
    await expect(status).toContainText("Formatted");
    expect(await text(page)).toBe(two);
  }).toPass({ timeout: 10_000 });

  // An expression attribute is coloured as XPath, its parts apart.
  await setDoc(page, `<p><name select="count(//name) + 1"/></p>`, "<p>");
  await expect(editor.locator(".cm-line span", { hasText: /^count$/ })).toHaveCount(1);
  await expect(editor.locator(".cm-line span", { hasText: /^1$/ })).toHaveCount(1);
});

const TEI = `<TEI xmlns="http://www.tei-c.org/ns/1.0"><text><body><p><persName ref="#ada">Ada</persName> met <persName ref="#bo">Bo</persName> and <persName ref="#ada">her</persName>.</p><listPerson><person xml:id="ada"/><person xml:id="bo"/></listPerson></body></text></TEI>`;

test("TEI id links: go to an id, find its pointers, rename it with them; Evaluate XPath", async ({ page }) => {
  await openDoc(page);
  const status = page.locator(".statusline");
  const checks = page.getByRole("region", { name: "Checks" });

  // F12 on a pointer goes to the element with that id.
  await setDoc(page, TEI, '<persName ref="#a');
  await page.keyboard.press("F12");
  await expect(status).toContainText(`Col ${TEI.indexOf('xml:id="ada"') + 9}`);

  // Shift+F12 lists the pointers under Found; a click goes to one.
  await page.keyboard.press("Shift+F12");
  await expect(checks.getByRole("tab", { name: /Found/ })).toHaveAttribute("aria-selected", "true");
  await expect(checks).toContainText("Pointers to #ada");
  const entries = checks.locator(".message.found");
  await expect(entries).toHaveCount(2);
  await entries.nth(1).click();
  await expect(status).toContainText(`Col ${TEI.lastIndexOf("#ada") + 2}`);

  // F2 on the id selects it and its pointers: typing renames them all.
  await page.keyboard.press("F2");
  await page.keyboard.type("anna");
  await expect.poll(() => text(page)).toBe(TEI.replaceAll("#ada", "#anna").replace('xml:id="ada"', 'xml:id="anna"'));

  // Evaluate XPath, from the menu, on the text as it is now; names
  // without a prefix are in the document's namespace.
  await page.getByRole("textbox", { name: "Document" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Evaluate XPath…" }).click();
  const xpath = checks.getByRole("textbox", { name: "XPath expression" });
  await xpath.fill("//persName[@ref = '#anna']");
  await xpath.press("Enter");
  await expect(checks).toContainText("2 results");
  // Paths as people read them: no namespaces, and no [1].
  await expect(entries.first().locator(".code-name")).toHaveText("/TEI/text/body/p/persName");
  await expect(entries.nth(1).locator(".code-name")).toHaveText("/TEI/text/body/p/persName[3]");
  await entries.nth(1).click();
  await expect(status).toContainText("Ln 1");
  await expect(page.locator(".statusline .caret-path")).toHaveText("/TEI/text/body/p/persName[3]");

  // A value is listed too, and an error says what is wrong.
  await xpath.fill("count(//person)");
  await xpath.press("Enter");
  await expect(entries.first()).toContainText("2");
  await xpath.fill("//persName[");
  await xpath.press("Enter");
  await expect(checks.getByRole("alert")).toBeVisible();
});

test("TEI id links into another document: F12 on persons.xml#dee opens it at the id", async ({ page }) => {
  await openDoc(page);
  const status = page.locator(".statusline");
  const doc = `<TEI xmlns="http://www.tei-c.org/ns/1.0"><text><body><p><persName ref="persons.xml#dee">Dee</persName> and <persName ref="persons.xml#nobody">X</persName></p></body></text></TEI>`;

  // A pointer to an id the other document lacks says so, and stays.
  await setDoc(page, doc, 'ref="persons.xml#no');
  await page.keyboard.press("F12");
  await expect(status).toContainText("No element in persons.xml has the id nobody");

  // F12 on the pointer opens the document next to this one, at the id.
  await setDoc(page, doc, 'ref="persons.xml#d');
  await page.keyboard.press("F12");
  await expect(page.getByRole("tab", { name: /persons\.xml/ })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("textbox", { name: "Document" })).toContainText('xml:id="dee"');
  await expect(status).toContainText("Ln 3");
  await expect(status).toContainText(`Col ${'<person xml:id="'.length + 1}`);
});

/** Points the mouse at the `k`th character of the first `needle` in the
 * editor's text. */
async function hoverAt(page: Page, needle: string, k: number) {
  const box = await page.locator(".cm-content").evaluate(
    (content, [needle, k]) => {
      const walker = document.createTreeWalker(content, NodeFilter.SHOW_TEXT);
      const nodes: Text[] = [];
      for (let n = walker.nextNode(); n; n = walker.nextNode()) nodes.push(n as Text);
      const all = nodes.map((n) => n.data).join("");
      let at = all.indexOf(needle as string) + (k as number);
      for (const n of nodes) {
        if (at < n.data.length) {
          const r = document.createRange();
          r.setStart(n, at);
          r.setEnd(n, at + 1);
          const b = r.getBoundingClientRect();
          return { x: b.x + b.width / 2, y: b.y + b.height / 2 };
        }
        at -= n.data.length;
      }
      return null;
    },
    [needle, k] as const,
  );
  if (!box) throw new Error(`${needle} is not in the editor`);
  await page.mouse.move(box.x, box.y);
  return box;
}

test("hovers: an element's documentation, attributes and content; an attribute's documentation", async ({ page }) => {
  await openDoc(page);
  const doc = `<p xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="doc.xsd">Some <hi rend="b">bold</hi> text</p>`;
  await setDoc(page, doc, "Some ");
  const card = page.locator(".cm-attrHint");

  // The outline and the schema's text come after the first check.
  await expect.poll(async () => {
    await page.mouse.move(0, 0);
    await hoverAt(page, "<hi", 2);
    // The card opens a moment after the mouse stops.
    await card.waitFor({ timeout: 1_000 }).catch(() => undefined);
    return (await card.isVisible()) && ((await card.textContent()) ?? "").includes("rend");
  }, { timeout: 15_000 }).toBe(true);
  await expect(card).toContainText("<hi>");
  await expect(card.getByText("rend", { exact: true })).toHaveClass(/cm-attrHint-current/);

  /** Points at `needle`'s `k`th character until the card says `text`. */
  const cardFor = (needle: string, k: number, text: string) =>
    expect
      .poll(async () => {
        await page.mouse.move(0, 0);
        await hoverAt(page, needle, k);
        await card.waitFor({ timeout: 1_000 }).catch(() => undefined);
        return (await card.isVisible()) && ((await card.textContent()) ?? "").includes(text);
      })
      .toBe(true);

  await cardFor("<p", 1, "A paragraph of prose.");
  await expect(card).toContainText("May contain");
  await expect(card).toContainText("hi, and text");

  await cardFor("rend", 1, "How the text looks.");
  await expect(card).toContainText("required");
});

test("quick fixes for schema problems: a required attribute, an element the parent does not allow", async ({ page }) => {
  await openDoc(page);
  const checks = page.getByRole("region", { name: "Checks" });
  const head = `<p xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="p.xsd">`;
  await setDoc(page, `${head}Dear <hi>Ann</hi> and <nam>Bo</nam></p>`, "Dear");
  await page.getByRole("button", { name: "Problems", exact: true }).click();

  // The fixes come from the schema's outline at each problem: hi needs
  // rend; p does not allow nam, and name is the closest it does.
  const add = checks.getByRole("button", { name: "Add the required attribute rend" });
  await expect(add).toBeVisible({ timeout: 15_000 });
  await add.click();
  await expect.poll(() => text(page)).toBe(`${head}Dear <hi rend="">Ann</hi> and <nam>Bo</nam></p>`);

  const rename = checks.getByRole("button", { name: "Change to <name>" });
  await expect(rename).toBeVisible({ timeout: 15_000 });
  await rename.click();
  await expect.poll(() => text(page)).toBe(`${head}Dear <hi rend="">Ann</hi> and <name>Bo</name></p>`);
  await expect(checks.locator(".message.problem")).toHaveCount(0);
});

test("hover card: a problem on an attribute with its quick fixes, the values folded under it", async ({ page }) => {
  await openDoc(page);
  // Long enough to scroll, with the cursor at the end, far from the problem.
  const filler = Array.from({ length: 120 }, (_, i) => `<!-- line ${i} -->`).join("\n");
  const doc = `<p xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="v.xsd" lang="cze">Dear</p>\n${filler}`;
  await setDoc(page, doc, filler);
  const scroller = page.locator(".cm-scroller");
  const card = page.locator(".cm-attrHint");

  // The outline, and so the fixes, come after the first check.
  await expect
    .poll(
      async () => {
        await scroller.evaluate((s) => (s.scrollTop = 0));
        await page.mouse.move(0, 0);
        await hoverAt(page, 'lang="cze"', 1);
        await card.waitFor({ timeout: 1_000 }).catch(() => undefined);
        return (await card.isVisible()) && (await card.locator(".cm-attrHint-fix").count()) > 0;
      },
      { timeout: 15_000 },
    )
    .toBe(true);

  // One card: the problem first, its fixes as buttons, the editor's own
  // problem box hidden; the allowed values fold behind a button.
  await expect(card.locator(".cm-attrHint-problem")).toContainText("cze");
  await expect(page.locator(".cm-tooltip-lint")).toBeHidden();
  // No line above the card's head, where the hidden problem list sits.
  expect(await card.evaluate((c) => getComputedStyle(c).borderTopWidth)).toBe("0px");
  await expect(card.getByRole("button", { name: "cs-x-middle" })).toBeHidden();
  await card.getByRole("button", { name: /^Show all 5 allowed values/ }).click();
  // Sorted, in even columns; the long value spans two.
  await expect(card.locator(".cm-attrHint-value")).toHaveText(["cs", "cs-x-middle", "de", "en", "la"]);

  // A fix changes the value where the pointer is, and the view stays.
  const top = await scroller.evaluate((s) => s.scrollTop);
  await card.locator(".cm-attrHint-fix").filter({ hasText: /^Use / }).first().click();
  await expect.poll(() => text(page)).toMatch(/ lang="(cs|de|en|la)">Dear/);
  expect(await scroller.evaluate((s) => s.scrollTop)).toBe(top);
});

test("problem popups: a gutter dot shows its line's problems as the hover card's blocks", async ({ page }) => {
  await openDoc(page);
  const doc = `<p xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="v.xsd" lang="cze">Dear</p>`;
  await setDoc(page, doc, "Dear");
  const dot = page.locator(".cm-gutter-lint .cm-lint-marker-error").first();
  const popup = page.locator(".cm-tooltip-lint");

  // The outline, and so the fixes, come after the first check.
  await expect
    .poll(
      async () => {
        await page.mouse.move(0, 0);
        await dot.hover({ timeout: 1_000 }).catch(() => undefined);
        await popup.waitFor({ timeout: 1_000 }).catch(() => undefined);
        return (await popup.isVisible()) && (await popup.locator(".cm-attrHint-fix").count()) > 0;
      },
      { timeout: 15_000 },
    )
    .toBe(true);

  // The same block as in the hover card: the message, its kind, three
  // fixes and the rest behind "+N more"; none of CodeMirror's own buttons.
  const block = popup.locator(".cm-attrHint-problem");
  await expect(block).toContainText("cze");
  await expect(block.locator(".cm-attrHint-source")).toHaveText("schema");
  await expect(block.locator(".cm-attrHint-fix:visible")).toHaveCount(3);
  await expect(block.getByRole("button", { name: "+2 more" })).toBeVisible();
  await expect(popup.locator(".cm-diagnosticAction:visible")).toHaveCount(0);

  // A fix changes the value on the dot's line.
  await block.locator(".cm-attrHint-fix").filter({ hasText: /^Use / }).first().click();
  await expect.poll(() => text(page)).toMatch(/ lang="(cs|de|en|la)">Dear/);
});

test("hover card: stays open while the pointer heads for it, closes when it stops short or turns away", async ({ page }) => {
  await openDoc(page);
  const filler = Array.from({ length: 40 }, (_, i) => `<!-- line ${i} -->`).join("\n");
  const doc = `<p xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="v.xsd" lang="cs"/>\n${filler}`;
  await setDoc(page, doc, filler);
  const scroller = page.locator(".cm-scroller");
  const card = page.locator(".cm-tooltip-hover");

  /** Points at the lang attribute until its card opens; where the pointer is. */
  const open = async () => {
    let at = { x: 0, y: 0 };
    await expect
      .poll(
        async () => {
          await scroller.evaluate((s) => (s.scrollTop = 0));
          await page.mouse.move(0, 0);
          at = await hoverAt(page, 'lang="cs"', 1);
          await card.waitFor({ timeout: 1_000 }).catch(() => undefined);
          return (await card.isVisible()) && ((await card.textContent()) ?? "").includes("lang");
        },
        { timeout: 15_000 },
      )
      .toBe(true);
    const box = (await card.boundingBox())!;
    // The card's edge facing the pointer, above or below the line.
    const above = box.y + box.height < at.y;
    const near = above ? box.y + box.height : box.y;
    // Its far left corner: the card reaches out to the left of the
    // attribute, so the way there leaves the attribute before it reaches
    // the card, the bug this test is for.
    expect(box.x).toBeLessThan(at.x - 40);
    return { at, box, near, gap: above ? 5 : -5, to: { x: box.x + 8, y: near + (above ? -8 : 8) } };
  };

  // Heading straight for the card keeps it open, past the grace.
  const { at, to } = await open();
  await page.mouse.move(to.x, to.y, { steps: 40 });
  await expect(card).toBeVisible();
  await page.waitForTimeout(600);
  await expect(card).toBeVisible();

  // Stopping on the way, between the line and the card but past the end
  // of the line, closes it after the grace.
  const { box, near, gap } = await open();
  await page.mouse.move(at.x + (box.x + box.width - at.x) * 0.7, near + gap, { steps: 4 });
  await expect(card).toBeVisible();
  await expect(card).toBeHidden({ timeout: 2_000 });

  // Turning away closes it as before.
  await open();
  await page.mouse.move(at.x, at.y - 40, { steps: 4 });
  await expect(card).toBeHidden({ timeout: 1_000 });
});

test("hover card: unfolding more of it keeps it on its side, under the pointer", async ({ page }) => {
  await openDoc(page);
  const before = Array.from({ length: 60 }, (_, i) => `<!-- above ${i} -->`).join("\n");
  const after = Array.from({ length: 60 }, (_, i) => `<!-- below ${i} -->`).join("\n");
  const doc = `${before}\n<p xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="v.xsd" lang="cze">Dear</p>\n${after}`;
  await setDoc(page, doc, after);
  const scroller = page.locator(".cm-scroller");
  const card = page.locator(".cm-tooltip-hover");
  const fold = card.getByRole("button", { name: /^Show all 5 allowed values/ });

  /** Scrolls the attribute's line to `y` in the window (cards may use
   * all of it) and points at it until its card, with its fold, opens. */
  const open = (y: number) =>
    expect
      .poll(
        async () => {
          await page.mouse.move(0, 0);
          await scroller.evaluate((s, y) => {
            const line = [...s.querySelectorAll(".cm-line")].find((l) => l.textContent?.includes('lang="cze"'));
            if (!line) s.scrollTop = s.scrollHeight / 2 - s.clientHeight / 2;
            else s.scrollTop += line.getBoundingClientRect().top - y;
          }, y);
          await hoverAt(page, 'lang="cze"', 1);
          await card.waitFor({ timeout: 1_000 }).catch(() => undefined);
          return (await card.isVisible()) && (await fold.isVisible());
        },
        { timeout: 15_000 },
      )
      .toBe(true);

  // Folded, the card fits above the line; unfolded, it would not.
  await open(300);
  const folded = (await card.boundingBox())!;
  await page.mouse.move(0, 0);
  await expect(card).toBeHidden();
  await open(folded.height + 12);
  expect(await card.evaluate((c) => c.classList.contains("cm-tooltip-above"))).toBe(true);

  // On the card and unfolding it, the card stays above, under the pointer.
  const b = (await fold.boundingBox())!;
  await page.mouse.move(b.x + 10, b.y + b.height / 2, { steps: 10 });
  await page.mouse.down();
  await page.mouse.up();
  await expect(card.locator(".cm-attrHint-value")).toHaveCount(5);
  await page.waitForTimeout(100);
  expect(await card.evaluate((c) => c.classList.contains("cm-tooltip-above"))).toBe(true);
  await page.mouse.move(b.x + 12, b.y + b.height / 2 + 2);
  await page.waitForTimeout(500);
  await expect(card).toBeVisible();
  await expect(card.getByRole("button", { name: "cs-x-middle" })).toBeVisible();
});
