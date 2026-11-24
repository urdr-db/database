// Completion in the editor (ST-11): a drop-down of what fits at the
// cursor, with the highlighted entry previewed as ghost text. Query tabs
// suggest the server's functions, the query's own variables and
// functions, and names on the server inside collection("…"); document
// tabs suggest what the document's schema allows, as the server outlines
// it, and the element and attribute names the document uses.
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

async function login(page: Page) {
  await page.goto("./");
  await page.evaluate(() => {
    localStorage.removeItem("urdr-studio.tabs");
    localStorage.removeItem("urdr-studio.history");
  });
  await page.reload();
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
}

const list = (page: Page) => page.getByRole("listbox");
const option = (page: Page, name: string) =>
  list(page)
    .getByRole("option")
    .filter({ has: page.locator(".cm-completionLabel").getByText(name, { exact: true }) });
/** Takes the highlighted entry. The drop-down ignores keys for a moment
 * after it opens, so that a key meant for the text does not take one. */
async function take(page: Page, key = "Enter") {
  await expect(list(page)).toBeVisible();
  await page.waitForTimeout(150);
  await page.keyboard.press(key);
}
const ghost = (page: Page) => page.locator(".cm-ghost");
/** The editor's text, without the ghost text drawn in it. */
const text = (page: Page, name: string) =>
  page.getByRole("textbox", { name }).evaluate((el) => {
    const copy = el.cloneNode(true) as HTMLElement;
    copy.querySelectorAll(".cm-ghost").forEach((g) => g.remove());
    return [...copy.querySelectorAll(".cm-line")].map((l) => l.textContent).join("\n");
  });

async function query(page: Page, typed: string) {
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
  const editor = page.getByRole("textbox", { name: "Query" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  await editor.pressSequentially(typed);
}

test("suggests functions with ghost text, and Tab takes one", async ({ page }) => {
  await login(page);
  await query(page, "subst");
  await expect(option(page, "substring")).toBeVisible();
  // The highlighted entry shows as ghost text after the cursor.
  await expect(ghost(page)).toHaveText(/^ring/);
  await expect(list(page).getByRole("option", { selected: true })).toContainText("argument");
  await take(page, "Tab");
  await expect(list(page)).toBeHidden();
  await expect(ghost(page)).toHaveCount(0);
  // The call's brackets come with it, the cursor between them.
  await expect.poll(() => text(page, "Query")).toMatch(/^substring[\w-]*\(\)$/);
  await page.keyboard.type('"abc", 2');
  await expect.poll(() => text(page, "Query")).toMatch(/^substring[\w-]*\("abc", 2\)$/);

  // A prefix lists its namespace's functions, Urdr's own among them.
  await query(page, "ft:s");
  await expect(option(page, "ft:search")).toBeVisible();
  await expect(option(page, "ft:snippet")).toBeVisible();
  await expect(option(page, "fn:")).toHaveCount(0);

  // Esc closes the list and its ghost text.
  await page.keyboard.press("Escape");
  await expect(list(page)).toBeHidden();
  await expect(ghost(page)).toHaveCount(0);
});

test("suggests the query's variables and functions", async ({ page }) => {
  await login(page);
  await query(page, "declare function local:twice($n) { $n * 2 };\nlet $total := 3\nfor $item at $i in (1, 2)\nreturn $");
  await expect(option(page, "$total")).toBeVisible();
  await expect(option(page, "$item")).toBeVisible();
  await expect(option(page, "$i")).toBeVisible();
  // A function's parameter is offered too, as the query has no scopes here.
  await page.keyboard.type("to");
  await expect(option(page, "$total")).toBeVisible();
  await expect(option(page, "$item")).toHaveCount(0);
  await take(page);
  await page.keyboard.type(" + local:");
  await expect(option(page, "local:twice")).toBeVisible();
  await take(page);
  await page.keyboard.type("$i");
  await page.keyboard.press("Escape");
  await expect.poll(() => text(page, "Query")).toMatch(/return \$total \+ local:twice\(\$i\)$/);
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".result pre")).toHaveText(["5", "7"]);
});

test("Ctrl/⌘. asks for suggestions where nothing is typed", async ({ page }) => {
  await login(page);
  await query(page, "let $total := 3\nreturn ");
  await expect(list(page)).toBeHidden();
  await page.keyboard.press("ControlOrMeta+Period");
  // The variables in scope come first, then functions and keywords.
  await expect(option(page, "$total")).toBeVisible();
  await expect(list(page).getByRole("option", { selected: true })).toContainText("$total");
  await expect(option(page, "count")).toBeVisible();
  await take(page);
  await expect.poll(() => text(page, "Query")).toMatch(/return \$total$/);
});

test("suggests databases, collections and documents inside collection() and doc()", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("completing");
  await c.createCollection("completing", "letters");
  await c.storeDocument("completing", "letters/haller.xml", "<letter/>");
  await c.close();

  await login(page);
  await query(page, 'collection("compl');
  await expect(option(page, "completing")).toBeVisible();
  await take(page);
  // Taking a database opens its collections at once.
  await expect(option(page, "letters")).toBeVisible();
  // collection() names collections, not documents. The quote and bracket
  // typed first brought their closing partners.
  await take(page);
  await expect.poll(() => text(page, "Query")).toBe('collection("completing/letters/")');
  await page.keyboard.press("Escape");

  await query(page, 'doc("completing/letters/');
  await expect(option(page, "haller.xml")).toBeVisible();
  await take(page);
  await page.keyboard.type('")/*/name()');
  await page.keyboard.press("Escape");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".result pre")).toHaveText(["letter"]);
});

test("suggests the names a document already uses", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("completing-xml");
  await c.createCollection("completing-xml", "box");
  await c.storeDocument("completing-xml", "box/one.xml", '<letters><letter n="1" type="draft"><p>Dear</p></letter></letters>');
  await c.close();

  await login(page);
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "completing-xml" }).click();
  await page.getByRole("row", { name: /box Collection/ }).click();
  await page.getByRole("row", { name: /one\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();
  const editor = page.getByRole("textbox", { name: "Document" });
  await expect(editor).toContainText("Dear");

  // Under <letters>, the children seen under it.
  await editor.click();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.press("ArrowLeft");
  for (let i = 0; i < "</letters>".length - 1; i++) await page.keyboard.press("ArrowLeft");
  await page.keyboard.type("<");
  await expect(option(page, "letter")).toBeVisible();
  await expect(option(page, "p")).toHaveCount(0);
  await expect(ghost(page)).toHaveText("letter");
  await take(page);

  // On <letter>, its attributes, and then the values they had.
  await page.keyboard.type(" ");
  await page.keyboard.press("ControlOrMeta+Space");
  await expect(option(page, "n")).toBeVisible();
  await expect(option(page, "type")).toBeVisible();
  await page.keyboard.type("ty");
  await take(page);
  await expect(option(page, "draft")).toBeVisible();
  await take(page);
  await page.keyboard.press("Escape");
  await expect.poll(() => text(page, "Document")).toContain('</letter><letter type="draft"');
});

test("suggests what the document's schema allows", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("completing-schema");
  await c.createCollection("completing-schema", "box");
  await c.storeDocument(
    "completing-schema",
    "box/letters.xsd",
    `<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" targetNamespace="urn:letters" xmlns="urn:letters" elementFormDefault="qualified">
  <xs:element name="letters"><xs:complexType><xs:sequence>
    <xs:element ref="letter" maxOccurs="unbounded"/>
  </xs:sequence></xs:complexType></xs:element>
  <xs:element name="letter"><xs:complexType><xs:sequence>
    <xs:element name="opener" type="xs:string" minOccurs="0"/>
    <xs:element name="closer" type="xs:string" minOccurs="0"/>
  </xs:sequence>
    <xs:attribute name="status" use="required"><xs:simpleType><xs:restriction base="xs:token">
      <xs:enumeration value="draft"/><xs:enumeration value="sent"/>
    </xs:restriction></xs:simpleType></xs:attribute>
  </xs:complexType></xs:element>
</xs:schema>`,
  );
  await c.storeDocument(
    "completing-schema",
    "box/one.xml",
    `<l:letters xmlns:l="urn:letters" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="urn:letters letters.xsd">
</l:letters>`,
  );
  await c.close();

  await login(page);
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "completing-schema" }).click();
  await page.getByRole("row", { name: /box Collection/ }).click();
  await page.getByRole("row", { name: /one\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();
  const editor = page.getByRole("textbox", { name: "Document" });
  await expect(editor).toContainText("l:letters");

  // The document uses no <letter> yet; the schema names it, with the
  // prefix the document binds to its namespace.
  await editor.click();
  await page.keyboard.press("ControlOrMeta+Home");
  await page.keyboard.press("ArrowDown");
  await expect.poll(async () => {
    // The outline comes after the first check of the text.
    await page.keyboard.type("<");
    await page.waitForTimeout(300);
    const shown = await option(page, "l:letter").isVisible();
    await page.keyboard.press("Escape");
    await page.keyboard.press("Backspace");
    return shown;
  }).toBe(true);
  await page.keyboard.type("<");
  await take(page);

  // Its required attribute, and the values the schema lists.
  await page.keyboard.type(" ");
  await page.keyboard.press("ControlOrMeta+Space");
  await expect(option(page, "status")).toBeVisible();
  await take(page);
  await expect(option(page, "draft")).toBeVisible();
  await expect(option(page, "sent")).toBeVisible();
  await page.keyboard.type("se");
  await take(page);
  await page.keyboard.press("Escape");
  // Past the closing quote.
  await page.keyboard.press("ArrowRight");
  await page.keyboard.type("><");
  // Inside <letter>, the children the schema allows there.
  await expect(option(page, "l:opener")).toBeVisible();
  await expect(option(page, "l:closer")).toBeVisible();
  await expect(option(page, "l:letters")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect.poll(() => text(page, "Document")).toContain('<l:letter status="sent"><');

  // Pointing at the attribute shows the values the schema allows, and
  // that it is required; clicking one sets it.
  await page.locator(".cm-content").getByText("status", { exact: true }).hover();
  const card = page.locator(".cm-attrHint");
  await expect(card).toContainText("Allowed by the schema");
  await expect(card).toContainText("required");
  await expect(card.getByText("sent", { exact: true })).toHaveClass(/cm-attrHint-current/);
  await card.getByRole("button", { name: "draft" }).click();
  await expect.poll(() => text(page, "Document")).toContain('<l:letter status="draft"><');

  // Ctrl/⌘. inside a value offers every value, not only those starting
  // with what is before the cursor, and replaces the whole value.
  await page.mouse.move(0, 0);
  await page.keyboard.press("ControlOrMeta+Home");
  await page.keyboard.press("ArrowDown");
  // Into the value, after "dr": past `<l:letter status="dr`.
  for (let i = 0; i < '<l:letter status="dr'.length; i++) await page.keyboard.press("ArrowRight");
  await page.keyboard.press("ControlOrMeta+Period");
  await expect(option(page, "draft")).toBeVisible();
  await expect(option(page, "sent")).toBeVisible();
  // As in take(): the list ignores keys for a moment after it opens.
  await page.waitForTimeout(150);
  await page.keyboard.press("ArrowDown");
  await take(page);
  await expect.poll(() => text(page, "Document")).toContain('<l:letter status="sent"><');

  // The tag has its status now, so it is not offered again.
  await page.keyboard.press("ControlOrMeta+Home");
  await page.keyboard.press("ArrowDown");
  for (let i = 0; i < "<l:letter".length; i++) await page.keyboard.press("ArrowRight");
  await page.keyboard.type(" ");
  await page.keyboard.press("ControlOrMeta+Period");
  await page.waitForTimeout(300);
  await expect(option(page, "status")).toHaveCount(0);
  await page.keyboard.press("Escape");
});

test("the context form suggests databases, collections and documents as the user types", async ({ page }) => {
  const c = await admin();
  await c.createDatabase("context-picks");
  await c.createCollection("context-picks", "letters");
  await c.storeDocument("context-picks", "letters/haller.xml", "<letter><to>Haller</to></letter>");
  c.close();
  await login(page);
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
  await page.getByRole("button", { name: /^Context/ }).click();
  const form = page.getByRole("form", { name: "Context document" });
  const database = form.getByRole("combobox", { name: "Database" });
  await database.pressSequentially("context-p");
  const databases = page.getByRole("listbox", { name: "Database" });
  await expect(databases.getByRole("option", { name: "context-picks" })).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(database).toHaveValue("context-picks");
  await expect(databases).toBeHidden();

  // One level at a time: taking a collection lists what is in it.
  const path = form.getByRole("combobox", { name: "Document path" });
  await path.click();
  await page.keyboard.press("ArrowDown");
  const paths = page.getByRole("listbox", { name: "Document path" });
  await expect(paths.getByRole("option", { name: /letters\// })).toBeVisible();
  await page.keyboard.press("Tab");
  await expect(path).toHaveValue("letters/");
  await expect(paths.getByRole("option", { name: /haller\.xml/ })).toBeVisible();
  // Escape closes the list but not the form; a click takes an entry.
  await page.keyboard.press("Escape");
  await expect(paths).toBeHidden();
  await expect(form).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await paths.getByRole("option", { name: /haller\.xml/ }).click();
  await expect(path).toHaveValue("letters/haller.xml");
  await expect(paths).toBeHidden();
  await page.keyboard.press("Enter");
  await expect(form).toBeHidden();
  await expect(page.getByRole("button", { name: /^Context/ })).toContainText("context-picks / letters/haller.xml");

  await page.getByRole("textbox", { name: "Query" }).click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.insertText("string(//to)");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".result pre")).toHaveText("Haller");
});
