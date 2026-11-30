// Live checks of query tabs (decision `live-query-check`): a moment after
// the user stops typing, the server explains the query without running
// it, and its syntax and static errors are marked where they are, with
// plain words for common slips. Studio's own hints flag an element given
// to ft:search as its query. Checks wait for a pause, so typing quickly
// sends few of them, and they stay out of the Logs page.
import { expect, test, type Page } from "@playwright/test";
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
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
}

const editor = (page: Page) => page.getByRole("textbox", { name: "Query" });

/** Replaces the query's whole text without typing it. */
async function setQuery(page: Page, text: string) {
  await editor(page).click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.insertText(text);
}

const errors = (page: Page) => page.locator(".cm-lintRange-error");
const warnings = (page: Page) => page.locator(".cm-lintRange-warning");

const HALLER = `xquery version "3.1";

let $search-query := "vod"
let $wildcard-query := <query><wildcard>{$search-query}*</wildcard></query>
let $hits := ft:search(collection("NajdiSlovo/Haller")//lemma, $wildcard-query)
let $sorted := for $hit in $hits
  let $custom = greatest
  let $score := ft:score($hit)
  order by $score descending
  return $hit
return $sorted
`;

test("marks a syntax error as the user stops typing, and clears it when fixed", async ({ page }) => {
  await login(page);
  await setQuery(page, HALLER);
  // The server's error, at its place, with how to fix it.
  await expect(errors(page)).toHaveCount(1);
  await expect(errors(page)).toHaveText("=");
  await errors(page).hover();
  const tip = page.locator(".cm-tooltip-lint");
  await expect(tip).toContainText("expected ':=', found '='");
  await expect(tip).toContainText("a single = compares two values");
  await expect(page.locator(".cm-gutter-lint .cm-lint-marker-error")).toHaveCount(1);
  // Studio's hint: an element is no query for ft:search.
  await expect(warnings(page)).toHaveText("$wildcard-query");

  // Fixing the slip clears the error; the hint stays.
  await setQuery(page, HALLER.replace("let $custom = greatest", "let $custom := 1"));
  await expect(errors(page)).toHaveCount(0);
  await expect(warnings(page)).toHaveCount(1);

  // A static error: a variable that was never bound.
  await setQuery(page, "let $a := 1\nreturn $b");
  await expect(errors(page)).toHaveText("b");
  await errors(page).hover();
  await expect(page.locator(".cm-tooltip-lint")).toContainText("not declared");
  await expect(page.locator(".cm-tooltip-lint")).toContainText("Bind it with let or for");

  // An element constructor straight in the call is flagged as well; a
  // string query is not.
  await setQuery(page, 'ft:search(//p, <query><near>a b</near></query>)');
  await expect(warnings(page)).toHaveText("<query><near>a b</near></query>");
  await setQuery(page, 'ft:search(//p, "vod*")');
  await expect(warnings(page)).toHaveCount(0);
  await expect(errors(page)).toHaveCount(0);
});

test("waits for a pause in typing and keeps checks out of Logs", async ({ page }) => {
  await login(page);
  await editor(page).click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  // Count the frames sent to the server while typing quickly.
  await page.evaluate(() => {
    const w = window as unknown as { sentFrames: number };
    w.sentFrames = 0;
    const send = WebSocket.prototype.send;
    WebSocket.prototype.send = function (this: WebSocket, data) {
      w.sentFrames++;
      return send.call(this, data);
    };
  });
  await editor(page).pressSequentially("for $x in 1 to 3 return $x * 2 + 1", { delay: 40 });
  await expect(errors(page)).toHaveCount(0);
  // Let the one check after the pause go out.
  await page.waitForTimeout(1500);
  const frames = await page.evaluate(() => (window as unknown as { sentFrames: number }).sentFrames);
  // Typing 35 keys sent a check or two, not one per key.
  expect(frames).toBeGreaterThanOrEqual(1);
  expect(frames).toBeLessThanOrEqual(4);

  await setQuery(page, "1 +");
  await expect(errors(page)).toHaveCount(1);
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Logs", exact: true }).click();
  await expect(page.getByText("Explain query")).toHaveCount(0);
});
