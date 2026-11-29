// The editing keys people know from VS Code (ST-12): pairs that wrap a
// selection, comments, line moves, several cursors, Emmet, tag pairs
// renamed together, find and go to line.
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
  });
  await page.reload();
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
}

/** The editor's text, without any ghost text drawn in it. */
const text = (page: Page, name: string) =>
  page.getByRole("textbox", { name }).evaluate((el) => {
    const copy = el.cloneNode(true) as HTMLElement;
    copy.querySelectorAll(".cm-ghost").forEach((g) => g.remove());
    return [...copy.querySelectorAll(".cm-line")].map((l) => l.textContent).join("\n");
  });

/** Replaces the query tab's text without typing it, then puts the cursor at the end. */
async function setQuery(page: Page, query: string) {
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
  const editor = page.getByRole("textbox", { name: "Query" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.insertText(query);
}

test("pairs, comments, lines and cursors in a query tab", async ({ page }) => {
  await login(page);

  // A quote or bracket typed over a selection wraps it.
  await setQuery(page, "concat(abc, def)");
  await page.keyboard.press("Home");
  for (let i = 0; i < "concat(".length; i++) await page.keyboard.press("ArrowRight");
  for (let i = 0; i < "abc".length; i++) await page.keyboard.press("Shift+ArrowRight");
  await page.keyboard.type('"');
  await expect.poll(() => text(page, "Query")).toBe('concat("abc", def)');

  // An opening bracket brings its closing one; Backspace takes both.
  await setQuery(page, "count");
  await page.keyboard.type("(");
  await expect.poll(() => text(page, "Query")).toBe("count()");
  await page.keyboard.press("Backspace");
  await expect.poll(() => text(page, "Query")).toBe("count");

  // Ctrl/⌘+/ comments the line out and back in.
  await setQuery(page, "1 + 1");
  await page.keyboard.press("ControlOrMeta+/");
  await expect.poll(() => text(page, "Query")).toBe("(: 1 + 1 :)");
  await page.keyboard.press("ControlOrMeta+/");
  await expect.poll(() => text(page, "Query")).toBe("1 + 1");

  // Alt+↑ moves a line, Shift+Alt+↓ copies it, Ctrl/⌘+Shift+K deletes it.
  await setQuery(page, "let $a := 1\nlet $b := 2\nreturn $a");
  await page.keyboard.press("Alt+ArrowUp");
  await expect.poll(() => text(page, "Query")).toBe("let $a := 1\nreturn $a\nlet $b := 2");
  await page.keyboard.press("Shift+Alt+ArrowDown");
  await expect.poll(() => text(page, "Query")).toBe("let $a := 1\nreturn $a\nreturn $a\nlet $b := 2");
  await page.keyboard.press("ControlOrMeta+Shift+k");
  await expect.poll(() => text(page, "Query")).toBe("let $a := 1\nreturn $a\nlet $b := 2");

  // Ctrl/⌘+D selects the next match, so typing changes both.
  await setQuery(page, "$x + $x");
  await page.keyboard.press("Home");
  await page.keyboard.press("Shift+ArrowRight");
  await page.keyboard.press("Shift+ArrowRight");
  await page.keyboard.press("ControlOrMeta+d");
  await page.keyboard.type("$y");
  await page.keyboard.press("Escape");
  await expect.poll(() => text(page, "Query")).toBe("$y + $y");

  // Ctrl/⌘+F finds, Ctrl+G goes to a line.
  await page.keyboard.press("ControlOrMeta+f");
  await expect(page.getByRole("textbox", { name: "Find" })).toBeFocused();
  await page.keyboard.press("Escape");
  await page.getByRole("textbox", { name: "Query" }).click();
  await page.keyboard.press("Control+g");
  await expect(page.locator(".cm-gotoLine, .cm-panel input[name=line]").first()).toBeVisible();
});

test("Emmet, tag pairs and comments in a document tab", async ({ page }) => {
  const c = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  await c.createDatabase("keys");
  await c.createCollection("keys", "box");
  await c.storeDocument("keys", "box/one.xml", "<letters><letter>Dear</letter></letters>");
  await c.close();

  await login(page);
  await page.getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "keys" }).click();
  await page.getByRole("row", { name: /box Collection/ }).click();
  await page.getByRole("row", { name: /one\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();
  const editor = page.getByRole("textbox", { name: "Document" });
  await expect(editor).toContainText("Dear");

  // Renaming an opening tag renames its closing tag.
  await editor.click();
  await page.keyboard.press("ControlOrMeta+Home");
  for (let i = 0; i < "<letters><letter".length; i++) await page.keyboard.press("ArrowRight");
  await page.keyboard.type("x");
  await expect.poll(() => text(page, "Document")).toBe("<letters><letterx>Dear</letterx></letters>");
  await page.keyboard.press("Backspace");
  await expect.poll(() => text(page, "Document")).toBe("<letters><letter>Dear</letter></letters>");

  // Ctrl/⌘+E expands an abbreviation; Tab moves to the next place to fill.
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.press("Enter");
  await page.keyboard.type("note[type=gloss]>p");
  await page.keyboard.press("Escape");
  await page.keyboard.press("ControlOrMeta+e");
  await expect.poll(() => text(page, "Document")).toBe('<letters><letter>Dear</letter></letters>\n<note type="gloss">\n  <p></p>\n</note>');
  await page.keyboard.type("Hi");
  await expect.poll(() => text(page, "Document")).toContain("<p>Hi</p>");

  // Ctrl/⌘+/ makes an XML comment.
  await page.keyboard.press("ControlOrMeta+/");
  await expect.poll(() => text(page, "Document")).toContain("<!-- <p>Hi</p> -->");
});

test("a firm trackpad press places the cursor instead of looking up the word", async ({ page }) => {
  await login(page);
  await setQuery(page, 'for $letter in collection("letters")//letter return $letter');
  // WebKit on a Mac announces a force click with these events; cancelled,
  // macOS does not select the word and open its Look Up card.
  const cancelled = await page
    .getByRole("textbox", { name: "Query" })
    .locator(".cm-line")
    .first()
    .evaluate((line) =>
      ["webkitmouseforcewillbegin", "webkitmouseforcedown"].map((type) => {
        const e = new MouseEvent(type, { bubbles: true, cancelable: true });
        line.dispatchEvent(e);
        return e.defaultPrevented;
      }),
    );
  expect(cancelled).toEqual([true, true]);
  // A plain click still only places the cursor.
  const line = page.getByRole("textbox", { name: "Query" }).locator(".cm-line").first();
  await line.click({ position: { x: 40, y: 5 } });
  expect(await page.evaluate(() => getSelection()?.toString())).toBe("");
});
