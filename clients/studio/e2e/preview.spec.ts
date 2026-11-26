// A stylesheet's HTML output shown as a page (decision `preview-page`):
// opened from an XML document's xml-stylesheet instruction, with its https
// styles loaded and its scripts not run, and refreshed as the document or
// the stylesheet is edited.
import { readFileSync } from "node:fs";
import { createServer, type Server } from "node:http";
import { join } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";

/** A site the output links its stylesheet from, which counts the requests. */
let site: Server;
let asked = 0;
test.beforeAll(async () => {
  site = createServer((_, res) => {
    asked++;
    res.writeHead(200, { "content-type": "text/css", "access-control-allow-origin": "*" });
    res.end("p { color: rgb(1, 2, 3); }");
  });
  await new Promise<void>((ok) => site.listen(0, "127.0.0.1", ok));
});
test.afterAll(() => site.close());

const LETTER = `<?xml-stylesheet type="text/xsl" href="preview.xsl"?>\n<letter><p>Hello</p></letter>`;
const sheet = (heading: string) =>
  `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="html"/>
  <xsl:template match="/letter"><html><head><link rel="stylesheet" href="http://127.0.0.1:${(site.address() as { port: number }).port}/s.css"/>
  <script>document.documentElement.setAttribute("data-ran", "yes")</script></head>
  <body><h1>${heading}</h1><xsl:copy-of select="p"/></body></html></xsl:template>
</xsl:stylesheet>`;

async function login(page: Page) {
  const c = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  if ((await c.listDatabases()).includes("previews")) await c.dropDatabase("previews");
  await c.createDatabase("previews");
  await c.createCollection("previews", "letters");
  await c.storeDocument("previews", "letters/letter.xml", LETTER);
  await c.storeDocument("previews", "letters/preview.xsl", sheet("Letter"));
  await c.close();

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

/** Opens letter.xml from Browse in a document tab. */
async function openLetter(page: Page) {
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "previews" }).click();
  await page.getByRole("row", { name: /letters Collection/ }).click();
  await page.getByRole("row", { name: /letter\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();
  await expect(page.getByRole("textbox", { name: "Document" })).toContainText("Hello");
}

/** Replaces the text of the active document or stylesheet tab. */
async function retype(page: Page, text: string) {
  await page.getByRole("textbox", { name: "Document" }).click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.insertText(text);
}

test("previews a document through its xml-stylesheet, with web styles, and refreshes as either is edited", async ({ page }) => {
  await login(page);
  await openLetter(page);

  // The document's menu opens its stylesheet with it as Source, runs it
  // and shows the page.
  await page.getByRole("textbox", { name: "Document" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Preview with its stylesheet" }).click();
  await expect(page.getByRole("tab", { name: /preview\.xsl/ })).toHaveAttribute("aria-selected", "true");
  const frame = page.frameLocator('iframe[title="Preview of Principal result"]');
  await expect(frame.locator("h1")).toHaveText("Letter", { timeout: 15_000 });
  await expect(page.locator('iframe[title="Preview of Principal result"]')).toHaveAttribute("src", /preview\.html$/);

  // The stylesheet from the web applies; the output's script does not run.
  await expect(frame.locator("p")).toHaveCSS("color", "rgb(1, 2, 3)");
  expect(asked).toBeGreaterThan(0);
  await expect(frame.locator("html")).not.toHaveAttribute("data-ran", "yes");

  // Editing the stylesheet refreshes the page.
  await retype(page, sheet("A letter"));
  await expect(frame.locator("h1")).toHaveText("A letter", { timeout: 10_000 });

  // So does editing the document, from its own tab.
  await page.getByRole("tab", { name: /letter\.xml/ }).click();
  await retype(page, LETTER.replace("Hello", "Hello again"));
  await page.getByRole("tab", { name: /preview\.xsl/ }).click();
  await expect(frame.locator("p")).toHaveText("Hello again", { timeout: 10_000 });

  // Show source turns the preview, and its refreshing, off.
  await page.getByRole("button", { name: "Show source" }).click();
  await expect(page.locator(".output pre")).toContainText("Hello again");
});

test("shows the output inline where the preview page cannot be framed", async ({ page }) => {
  // As from a server that sends the page with Studio's own policy.
  await page.route("**/preview.html", (route) => route.fulfill({ status: 200, contentType: "text/html", headers: { "x-frame-options": "DENY" }, body: "<!doctype html>" }));
  await login(page);
  await openLetter(page);
  await page.getByRole("textbox", { name: "Document" }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Preview with its stylesheet" }).click();
  const frame = page.locator('iframe[title="Preview of Principal result"]');
  await expect(frame).toHaveAttribute("srcdoc", /Letter/, { timeout: 15_000 });
  await expect(page.frameLocator('iframe[title="Preview of Principal result"]').locator("h1")).toHaveText("Letter");
});
