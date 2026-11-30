// The installable offline app (ST-13 part 4, decisions `studio-projects`,
// ST-D22 and ST-D24): the build in dist-app opens its start screen, with
// the projects beside the login, and edits a project with no server and
// no network. Running waits for a login, which then works from the
// app's own address.
import { expect, test, type Page } from "@playwright/test";
import { APP_PORT, PASSWORD } from "./server";

test.use({ baseURL: `http://localhost:${APP_PORT}/` });

const rail = (page: Page, name: string) => page.getByRole("navigation", { name: "Main" }).getByRole("button", { name, exact: true });
const panel = (page: Page) => page.locator(".page:not([hidden])").getByRole("complementary", { name: "Project" });
const dialog = (page: Page) => page.getByRole("dialog");
const start = (page: Page) => page.getByRole("region", { name: "Your projects" });

test("the offline app edits a project with no server, and runs it after a login", async ({ page, context }) => {
  await page.goto("./");
  await expect(page.locator('link[rel="manifest"]')).toHaveAttribute("href", "./manifest.webmanifest");
  const manifest = (await (await page.request.get("./manifest.webmanifest")).json()) as { display: string; icons: unknown[] };
  expect(manifest.display).toBe("standalone");
  expect(manifest.icons).toHaveLength(3);

  // The start screen: the login, and the projects, none yet.
  await expect(page.getByRole("form", { name: "Connect to a server" })).toBeVisible();
  await start(page).getByRole("button", { name: "Start without a server" }).click();

  // Without a server: Query, Projects and Guides, and no database pages.
  await expect(page.getByText("Not logged in", { exact: true })).toBeVisible();
  await expect(rail(page, "Browse")).toHaveCount(0);
  await expect(rail(page, "Settings")).toHaveCount(0);
  // Home works without a server: the projects in place of the databases,
  // the saved servers to log in to, and no Server band.
  await expect(page.getByRole("heading", { name: /^Good (morning|afternoon|evening)$/ })).toBeVisible();
  await expect(page.getByRole("region", { name: "Projects", exact: true })).toBeVisible();
  await expect(page.getByRole("region", { name: "Your servers" })).toContainText("Servers you log in to appear here.");
  await expect(page.getByRole("region", { name: "Server", exact: true })).toHaveCount(0);
  await page.getByRole("button", { name: "New project" }).first().click();
  await dialog(page).getByLabel("Name").fill("Field notes");
  // Kept in the browser: a test cannot answer the folder picker.
  await dialog(page).getByRole("radio", { name: "This browser" }).click();
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await panel(page).getByRole("button", { name: "New file" }).click();
  await dialog(page).getByLabel("Name").fill("sum");
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
  const query = page.getByRole("textbox", { name: "Query" });
  await query.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  await query.pressSequentially("1 + 2");
  await page.keyboard.press("ControlOrMeta+s");
  await expect(page.locator(".statusline")).toContainText("Kept in the project");
  const run = page.locator(".page:not([hidden])").getByRole("button", { name: /^Run/ });
  await expect(run).toBeDisabled();
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".statusline")).toContainText("Log in to run");

  // With no network at all, the app opens from its own copy, and the
  // project is there.
  await page.evaluate(async () => {
    await navigator.serviceWorker.ready;
  });
  await context.setOffline(true);
  await page.reload();
  await start(page).getByRole("button", { name: "Open Field notes" }).click();
  await expect(panel(page).getByRole("button", { name: "Project Field notes" })).toBeVisible();
  await panel(page).getByRole("tree", { name: "Project files" }).getByRole("button", { name: "sum.xq" }).click();
  await expect(query).toHaveText("1 + 2");
  await context.setOffline(false);

  // Logging in keeps the page, and the file runs.
  await page.getByRole("banner").getByRole("button", { name: "Log in" }).click();
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
  await expect(rail(page, "Browse")).toBeVisible();
  await expect(query).toHaveText("1 + 2");
  await run.click();
  await expect(page.getByRole("region", { name: "Results" })).toContainText("3");
});

const GRAMMAR = `<grammar xmlns="http://relaxng.org/ns/structure/1.0" xmlns:sch="http://purl.oclc.org/dsdl/schematron">
  <start><element name="letters"><oneOrMore><element name="letter">
    <attribute name="n"/>
    <sch:pattern><sch:rule context="letter"><sch:assert test="@n castable as xs:integer">n must be a number</sch:assert></sch:rule></sch:pattern>
    <text/>
  </element></oneOrMore></element></start>
</grammar>`;

async function replaceDocument(page: Page, text: string) {
  const editor = page.getByRole("textbox", { name: "Document" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  // Inserted whole, as a paste would, so the editor's closing of tags as
  // they are typed does not double them.
  await page.keyboard.insertText(text);
}

async function newFile(page: Page, name: string) {
  await panel(page).getByRole("button", { name: "New file" }).click();
  await dialog(page).getByLabel("Name").fill(name);
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
}

test("the offline app checks a project file against its schema with no server", async ({ page, context }) => {
  await page.goto("./");
  await start(page).getByRole("button", { name: "Start without a server" }).click();
  await page.getByRole("button", { name: "New project" }).first().click();
  await dialog(page).getByLabel("Name").fill("Letters");
  // Kept in the browser: a test cannot answer the folder picker.
  await dialog(page).getByRole("radio", { name: "This browser" }).click();
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await page.evaluate(async () => {
    await navigator.serviceWorker.ready;
  });
  // No network at all: the validator comes from the app's own copy.
  await context.setOffline(true);

  await newFile(page, "letters.rng");
  await replaceDocument(page, GRAMMAR);
  await page.keyboard.press("ControlOrMeta+s");
  await expect(page.locator(".statusline")).toContainText("Kept in the project");

  await newFile(page, "one.xml");
  const hint = `<?xml-model href="letters.rng" schematypens="http://relaxng.org/ns/structure/1.0"?>`;
  await replaceDocument(page, `${hint}\n<letters><letter n="x">Dear Ada</letter><note/></letters>`);
  const checks = page.getByRole("region", { name: "Checks" });
  await page.getByRole("button", { name: "Problems", exact: true }).click();
  // The grammar's error and the rule it carries, each at its place.
  await expect(checks).toContainText("n must be a number");
  await expect(checks.locator(".message.problem")).toHaveCount(2);

  // Fixed, the document is valid against the project's schema.
  await replaceDocument(page, `${hint}\n<letters><letter n="1">Dear Ada</letter></letters>`);
  await expect(checks.locator(".message.problem")).toHaveCount(0);
  await expect(checks).toContainText("valid against letters.rng");
  await context.setOffline(false);
});

test("the offline app says once why a schema on the web could not be read", async ({ page }) => {
  // The site refuses browsers, as one without CORS does.
  await page.route("https://schemas.example.org/**", (route) => route.abort("accessdenied"));
  await page.goto("./");
  await start(page).getByRole("button", { name: "Start without a server" }).click();
  await page.getByRole("button", { name: "New project" }).first().click();
  await dialog(page).getByLabel("Name").fill("Web schema");
  await dialog(page).getByRole("radio", { name: "This browser" }).click();
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);

  await newFile(page, "letter.xml");
  // The schema is named twice, as TEI documents often name it.
  const xsd = "https://schemas.example.org/letters.xsd";
  await replaceDocument(
    page,
    `<?xml-model href="${xsd}" schematypens="http://www.w3.org/2001/XMLSchema"?>\n` +
      `<letters xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="${xsd}"/>`,
  );
  const checks = page.getByRole("region", { name: "Checks" });
  await page.getByRole("button", { name: "Problems", exact: true }).click();
  await expect(checks).toContainText(`${xsd} could not be downloaded; add the schema to the project instead`);
  const text = (await checks.textContent()) ?? "";
  expect(text).not.toContain("was not found");
  expect(text.split(xsd).length - 1, "the address is named once").toBe(1);
});

const MAIN = `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:include href="names.xsl"/>
  <xsl:output method="text"/>
  <xsl:template match="/letters">
    <xsl:message>letters: <xsl:value-of select="count(letter)"/></xsl:message>
    <xsl:apply-templates select="letter"/>
    <xsl:value-of select="doc('places.xml')/places/place[1]"/>
  </xsl:template>
</xsl:stylesheet>`;

const NAMES = `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:template match="letter">Dear <xsl:value-of select="upper-case(@to)"/>, </xsl:template>
</xsl:stylesheet>`;

test("the offline app runs a project stylesheet with no server", async ({ page, context }) => {
  await page.goto("./");
  await start(page).getByRole("button", { name: "Start without a server" }).click();
  await page.getByRole("button", { name: "New project" }).first().click();
  await dialog(page).getByLabel("Name").fill("Edition");
  await dialog(page).getByRole("radio", { name: "This browser" }).click();
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await page.evaluate(async () => {
    await navigator.serviceWorker.ready;
  });
  // No network at all: the processor comes from the app's own copy.
  await context.setOffline(true);

  const keep = async (name: string, text: string) => {
    await newFile(page, name);
    await replaceDocument(page, text);
    await page.keyboard.press("ControlOrMeta+s");
    await expect(page.locator(".statusline")).toContainText("Kept in the project");
  };
  await keep("places.xml", "<places><place>Bern</place></places>");
  await keep("letters.xml", '<letters><letter to="Haller"/><letter to="Gessner"/></letters>');
  await keep("main.xsl", MAIN);

  // The include is not in the project yet: the run says which file.
  await page.getByRole("button", { name: /^Source none/ }).click();
  await page.getByRole("form", { name: "Source document" }).getByRole("group", { name: "Open tabs" }).getByRole("button", { name: /letters\.xml/ }).click();
  const run = page.locator(".page:not([hidden])").getByRole("button", { name: /^Run/ });
  await expect(run).toBeEnabled();
  await run.click();
  const results = page.getByRole("region", { name: "Results" });
  await expect(results.getByRole("alert").first()).toContainText("names.xsl is not in the project");
  await expect(results.getByRole("alert").first().locator(".code-name")).toHaveText(/XTSE0165/);

  // With it, the stylesheet runs: its include and fn:doc read from the
  // project, its message counted.
  await keep("names.xsl", NAMES);
  await page.getByRole("tab", { name: /main\.xsl/ }).click();
  await run.click();
  await expect(page.locator(".statusline")).toContainText("in this browser");
  const principal = results.getByRole("listitem", { name: "Principal result" });
  await expect(principal.locator("pre")).toHaveText("Dear HALLER, Dear GESSNER, Bern");
  await page.getByRole("tab", { name: /Messages/ }).click();
  await expect(results.locator(".code-name", { hasText: "xsl:message" })).toHaveCount(1);
  await expect(results).toContainText("letters: 2");
  await context.setOffline(false);
});

test("the offline app's start screen folds the login away while no saved server answers", async ({ page }) => {
  await page.goto("./");
  // A project to list, kept in the browser.
  await start(page).getByRole("button", { name: "New project" }).click();
  await dialog(page).getByLabel("Name").fill("Gazetteer");
  await dialog(page).getByRole("radio", { name: "This browser" }).click();
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);

  // Only a server that does not answer is saved: the projects take the
  // half, and the login waits behind its toggle.
  await page.evaluate(() =>
    localStorage.setItem("urdr-studio.servers", JSON.stringify([{ name: "Gone", address: "127.0.0.1:1", user: "admin", color: "#a4521f" }])),
  );
  await page.reload();
  await expect(start(page).getByRole("button", { name: "Open Gazetteer" })).toBeVisible();
  const fold = page.getByRole("button", { name: /^Connect to a server/ });
  await expect(fold).toContainText("No saved server answered · 1 saved");
  await expect(page.getByRole("form", { name: "Connect to a server" })).toHaveCount(0);
  await fold.click();
  await expect(page.getByRole("form", { name: "Connect to a server" })).toBeVisible();

  // A saved server that answers: the login shows beside the projects,
  // its saved servers as tabs.
  await page.evaluate((port) => {
    const list = JSON.parse(localStorage.getItem("urdr-studio.servers") ?? "[]") as unknown[];
    list.unshift({ name: "Here", address: `localhost:${port}`, user: "admin", color: "#0f6b55" });
    localStorage.setItem("urdr-studio.servers", JSON.stringify(list));
  }, process.env.URDR_PORT);
  await page.reload();
  const form = page.getByRole("form", { name: "Connect to a server" });
  await expect(form).toBeVisible();
  const tabs = form.getByRole("group", { name: "Saved servers" });
  await expect(tabs.getByRole("button", { name: "Here", exact: true })).toHaveAttribute("aria-pressed", "true");
  await tabs.getByRole("button", { name: "Gone", exact: true }).click();
  await expect(page.getByLabel("Address")).toHaveValue("127.0.0.1:1");

  // Hiding the projects lists the servers in detail, and is kept.
  await start(page).getByRole("button", { name: "Hide", exact: true }).click();
  const servers = page.getByRole("group", { name: "Your servers" });
  await expect(servers.getByText("answering", { exact: true })).toHaveCount(1);
  await expect(servers.getByText("not answering", { exact: true })).toHaveCount(1);
  await page.reload();
  await expect(servers).toBeVisible();
  // A right-click forgets a server, as on the tabs.
  await servers.getByRole("button", { name: /^Gone/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Forget Gone" }).click();
  await expect(servers).not.toContainText("Gone");
  await page.getByRole("button", { name: /^Your projects/ }).click();

  // Start without a server, beside the projects too, opens Studio with no
  // login.
  await start(page).getByRole("button", { name: "Start without a server" }).click();
  await expect(page.getByText("Not logged in", { exact: true })).toBeVisible();
});

test("the offline app suggests from a project file's schema and checks XQuery and XSLT as you type", async ({ page, context }) => {
  await page.goto("./");
  await start(page).getByRole("button", { name: "Start without a server" }).click();
  await page.getByRole("button", { name: "New project" }).first().click();
  await dialog(page).getByLabel("Name").fill("Checks");
  await dialog(page).getByRole("radio", { name: "This browser" }).click();
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await page.evaluate(async () => {
    await navigator.serviceWorker.ready;
  });
  await context.setOffline(true);

  await newFile(page, "letters.rng");
  await replaceDocument(page, GRAMMAR);
  await page.keyboard.press("ControlOrMeta+s");
  await expect(page.locator(".statusline")).toContainText("Kept in the project");

  // The schema's outline, worked out in the browser, brings quick fixes:
  // the letter lacks its required n.
  await newFile(page, "one.xml");
  const hint = `<?xml-model href="letters.rng" schematypens="http://relaxng.org/ns/structure/1.0"?>`;
  await replaceDocument(page, `${hint}\n<letters><letter>Dear Ada</letter></letters>`);
  const checks = page.getByRole("region", { name: "Checks" });
  await page.getByRole("button", { name: "Problems", exact: true }).click();
  const add = checks.getByRole("button", { name: "Add the required attribute n" }).first();
  await expect(add).toBeVisible({ timeout: 15_000 });
  await add.click();
  await expect(page.getByRole("textbox", { name: "Document" })).toContainText('<letter n="">');

  // A stylesheet's compile error shows while it is typed, before any run.
  await newFile(page, "bad.xsl");
  await replaceDocument(page, `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">\n<xsl:template match="/"><xsl:value-of select="1 +"/></xsl:template>\n</xsl:stylesheet>`);
  // A stylesheet tab shows its problems under Results.
  const results = page.getByRole("region", { name: "Results" });
  await expect(page.getByRole("button", { name: /^Problems/ })).toContainText("1 problem", { timeout: 15_000 });
  await page.getByRole("button", { name: /^Problems/ }).click();
  await expect(results.locator(".message.problem")).toHaveCount(1);
  await expect(results).toContainText("XSLT");

  // A query's error too, with no server to explain it.
  await newFile(page, "sum");
  const query = page.getByRole("textbox", { name: "Query" });
  await query.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  await query.pressSequentially("1 +");
  await expect(query.locator(".cm-lintRange-error")).toHaveCount(1, { timeout: 15_000 });
  await query.pressSequentially(" 2");
  await expect(query.locator(".cm-lintRange-error")).toHaveCount(0);
  await context.setOffline(false);
});

/** A small TEI customization: a few elements of four modules. */
const ODD = `<TEI xmlns="http://www.tei-c.org/ns/1.0"><teiHeader><fileDesc><titleStmt><title>Mine</title></titleStmt>
<publicationStmt><p>Test</p></publicationStmt><sourceDesc><p>Test</p></sourceDesc></fileDesc></teiHeader>
<text><body><schemaSpec ident="mine" start="TEI">
<moduleRef key="tei"/>
<moduleRef key="core" include="p title"/>
<moduleRef key="header" include="teiHeader fileDesc titleStmt publicationStmt sourceDesc"/>
<moduleRef key="textstructure" include="TEI text body"/>
</schemaSpec></body></text></TEI>`;

test("the offline app checks a project file against a TEI ODD it names, compiled in the browser", async ({ page, context }) => {
  // The first compile of an ODD against the whole TEI source.
  test.setTimeout(300_000);
  await page.goto("./");
  await start(page).getByRole("button", { name: "Start without a server" }).click();
  await page.getByRole("button", { name: "New project" }).first().click();
  await dialog(page).getByLabel("Name").fill("Edition");
  await dialog(page).getByRole("radio", { name: "This browser" }).click();
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
  await page.evaluate(async () => {
    await navigator.serviceWorker.ready;
  });
  // No network: the TEI Stylesheets come with the app.
  await context.setOffline(true);

  await newFile(page, "mine.odd");
  await replaceDocument(page, ODD);
  await page.keyboard.press("ControlOrMeta+s");
  await expect(page.locator(".statusline")).toContainText("Kept in the project");

  await newFile(page, "one.xml");
  const hint = `<?xml-model href="mine.odd" schematypens="http://relaxng.org/ns/structure/1.0"?>`;
  const header = `<teiHeader><fileDesc><titleStmt><title>One</title></titleStmt><publicationStmt><p>x</p></publicationStmt><sourceDesc><p>x</p></sourceDesc></fileDesc></teiHeader>`;
  await replaceDocument(page, `${hint}\n<TEI xmlns="http://www.tei-c.org/ns/1.0">${header}<text><body><p>Hi</p><div/></body></text></TEI>`);
  const checks = page.getByRole("region", { name: "Checks" });
  await page.getByRole("button", { name: "Problems", exact: true }).click();
  // The customization has no div.
  await expect(checks.locator(".message.problem")).toHaveCount(1, { timeout: 240_000 });
  await expect(checks).toContainText("div");

  await replaceDocument(page, `${hint}\n<TEI xmlns="http://www.tei-c.org/ns/1.0">${header}<text><body><p>Hi</p></body></text></TEI>`);
  await expect(checks.locator(".message.problem")).toHaveCount(0, { timeout: 30_000 });
  await expect(checks).toContainText("valid against mine.odd");
  await context.setOffline(false);
});

test("the offline app suggests a stylesheet's xsl: names, the TEI or HTML it writes, and its XPath", async ({ page }) => {
  await page.goto("./");
  await start(page).getByRole("button", { name: "Start without a server" }).click();
  await page.getByRole("button", { name: "New project" }).first().click();
  await dialog(page).getByLabel("Name").fill("Stylesheets");
  await dialog(page).getByRole("radio", { name: "This browser" }).click();
  await dialog(page).getByRole("button", { name: "Create" }).click();
  await expect(dialog(page)).toHaveCount(0);
  const labels = () => page.getByRole("listbox").locator(".cm-completionLabel");
  /** Puts `text` in the editor with the cursor at `|`, asks for
   * suggestions (Ctrl/⌘.) and waits for `wanted`, asking again while the
   * schemas load. */
  const offers = async (text: string, wanted: string[]) => {
    const [before, after] = text.split("|") as [string, string];
    await expect(async () => {
      await page.keyboard.press("Escape");
      await replaceDocument(page, before + after);
      await page.keyboard.press("ControlOrMeta+Home");
      for (const _ of before.split("\n").slice(1)) await page.keyboard.press("ArrowDown");
      await page.keyboard.press("Home");
      for (let i = 0; i < before.length - before.lastIndexOf("\n") - 1; i++) await page.keyboard.press("ArrowRight");
      await page.keyboard.press("ControlOrMeta+Period");
      for (const w of wanted) await expect(labels().getByText(w, { exact: true })).toBeVisible({ timeout: 1000 });
    }).toPass({ timeout: 20_000 });
    await page.keyboard.press("Escape");
  };

  // A stylesheet that writes TEI: TEI's elements before any is used,
  // those TEI allows in a <p>, with the instructions.
  await newFile(page, "tei.xsl");
  const tei = (inside: string) =>
    `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform" xmlns="http://www.tei-c.org/ns/1.0">\n<xsl:param name="lang"/>\n<xsl:template match="/"><p>${inside}</p></xsl:template>\n</xsl:stylesheet>`;
  await offers(tei("<pers|"), ["persName"]);
  await offers(tei("<xsl:value|"), ["xsl:value-of"]);
  // In XPath: the parameters in scope and the functions.
  await offers(tei('<xsl:value-of select="$|"/>'), ["$lang"]);
  await offers(tei('<xsl:value-of select="conc|"/>'), ["concat"]);
  await offers(tei('<xsl:value-of select="current-g|"/>'), ["current-group"]);

  // HTML in no namespace, by the output method.
  await newFile(page, "page.xsl");
  await offers(
    `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">\n<xsl:output method="html"/>\n<xsl:template match="/"><table><tb|</table></xsl:template>\n</xsl:stylesheet>`,
    ["tbody"],
  );
});
