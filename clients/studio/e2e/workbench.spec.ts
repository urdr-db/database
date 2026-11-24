// The workbench keeps each tab's results and plan, names tabs from their
// query, renames them on double-click, clears history and messages, and
// downloads JSON results as valid JSON (Studio after 0.1.0, ST-03).
import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";
import { choose, newStylesheetTab } from "./controls";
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

async function type(page: Page, query: string) {
  // Studio opens on Home; the rail's Query button opens the workbench.
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
  const editor = page.getByRole("textbox", { name: "Query" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  await editor.pressSequentially(query);
}

const queryTabs = (page: Page) => page.getByRole("tablist", { name: "Queries" }).getByRole("tab");

test("names tabs from their query until the user renames them", async ({ page }) => {
  await login(page);
  await type(page, "count((<a><b/><b/></a>)//b)");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".result pre")).toHaveText(["2"]);
  await expect(queryTabs(page).first().locator(".title")).toHaveText("count b");

  // Double-click renames; the name then stays whatever runs.
  await queryTabs(page).first().locator(".title").dblclick();
  const input = page.getByRole("textbox", { name: "Tab name" });
  await input.fill("Two bees");
  await input.press("Enter");
  await expect(queryTabs(page).first().locator(".title")).toHaveText("Two bees");
  await type(page, "1 + 1");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".result pre")).toHaveText(["2"]);
  await expect(queryTabs(page).first().locator(".title")).toHaveText("Two bees");

  // An empty name hands naming back to the query.
  await queryTabs(page).first().locator(".title").dblclick();
  await page.getByRole("textbox", { name: "Tab name" }).fill("");
  await page.getByRole("textbox", { name: "Tab name" }).press("Enter");
  await expect(queryTabs(page).first().locator(".title")).toHaveText("1 + 1");

  // Escape keeps the old name.
  await queryTabs(page).first().locator(".title").dblclick();
  await page.getByRole("textbox", { name: "Tab name" }).fill("Not this");
  await page.getByRole("textbox", { name: "Tab name" }).press("Escape");
  await expect(queryTabs(page).first().locator(".title")).toHaveText("1 + 1");
});

test("keeps a tab's results and plan until the tab closes", async ({ page }) => {
  await login(page);
  await type(page, "(1, 2, 3) ! (. * 2)");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.locator(".result pre")).toHaveText(["2", "4", "6"]);
  await page.getByRole("button", { name: "Explain" }).click();
  await expect(page.locator(".plan")).not.toBeEmpty();
  await expect(page.getByText(/^Planned in/)).toBeVisible();
  const plan = await page.locator(".plan").textContent();

  // Explaining kept the results; running again keeps the plan.
  await page.getByRole("tab", { name: "Results" }).click();
  await expect(page.locator(".result pre")).toHaveText(["2", "4", "6"]);
  await page.keyboard.press("ControlOrMeta+Enter");
  await page.getByRole("tab", { name: "Plan" }).click();
  await expect(page.locator(".plan")).toHaveText(plan!);

  // Another tab has its own; going back finds them again.
  await page.getByRole("button", { name: "New tab" }).click();
  await expect(page.getByText("Run a query to see its results.")).toBeVisible();
  await queryTabs(page).first().click();
  await page.getByRole("tab", { name: "Results" }).click();
  await expect(page.locator(".result pre")).toHaveText(["2", "4", "6"]);
});

test("clears the history and the messages", async ({ page }) => {
  await login(page);
  await type(page, "$nope");
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.getByRole("alert")).toContainText("XPST0008");
  const history = page.getByRole("complementary", { name: "History" });
  await expect(history.getByRole("button", { name: "$nope" })).toBeVisible();

  await page.getByRole("tabpanel").getByRole("alert").waitFor();
  await page.getByRole("button", { name: "Clear" }).last().click();
  await expect(page.getByText("No messages.")).toBeVisible();

  await history.getByRole("button", { name: "Clear" }).click();
  await expect(history.getByText("Queries you run appear here.")).toBeVisible();
  await page.reload();
  await page.getByRole("navigation", { name: "Main" }).waitFor();
  expect(await page.evaluate(() => localStorage.getItem("urdr-studio.history"))).toBeNull();
});

test("downloads several JSON items as one JSON array", async ({ page }) => {
  await login(page);
  await type(page, '(1, "two", map { "three": 3 })');
  await choose(page.getByRole("combobox", { name: "Output" }), "JSON");
  await page.getByRole("button", { name: /^Run/ }).click();
  await expect(page.locator(".result pre")).toHaveCount(3);
  const [download] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Download results" }).click()]);
  const text = readFileSync((await download.path())!, "utf8");
  expect(JSON.parse(text)).toEqual([1, "two", { three: 3 }]);
});

test("fits the window, with editors open, so the page never scrolls", async ({ page }) => {
  await login(page);
  await type(page, "1 + 1");
  await newStylesheetTab(page);
  // Each editor puts a box for its tooltips on <body>; it must take no room.
  const overflow = () =>
    page.evaluate(() => document.documentElement.scrollHeight - document.documentElement.clientHeight);
  expect(await overflow()).toBeLessThanOrEqual(0);
  await queryTabs(page).first().click();
  expect(await overflow()).toBeLessThanOrEqual(0);
});

test("one + opens a tab whose language follows its text or the status line", async ({ page }) => {
  await login(page);
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
  await page.getByRole("button", { name: "New tab" }).click();
  const language = page.locator(".statusline").getByRole("combobox", { name: "Language" });
  await expect(language).toContainText("XQuery 3.1");

  // A pasted stylesheet makes the tab XSLT, and the text stays as it was.
  const xsl = `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform"><xsl:template match="/"><out/></xsl:template></xsl:stylesheet>`;
  await page.getByRole("textbox", { name: "Query" }).click();
  await page.keyboard.insertText(xsl);
  await expect(language).toContainText("XSLT 3.0");
  await expect(queryTabs(page).last()).toContainText("Stylesheet");
  await expect(page.getByRole("textbox", { name: "Document" })).toHaveText(xsl);

  // Picked in the status line, the language stays, whatever the text.
  await choose(language, "XQuery 3.1");
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText(xsl);
  await page.getByRole("textbox", { name: "Query" }).click();
  await page.keyboard.press("End");
  await page.keyboard.insertText(" ");
  await page.waitForTimeout(600);
  await expect(language).toContainText("XQuery 3.1");

  // An empty tab picked as XSLT starts from the new-stylesheet text.
  await page.getByRole("button", { name: "New tab" }).click();
  await choose(language, "XSLT 3.0");
  await expect(page.getByRole("textbox", { name: "Document" })).toContainText("xsl:stylesheet");
});

test("binds a query's external variables, typed as written", async ({ page }) => {
  await login(page);
  await type(
    page,
    "declare variable $word external; declare variable $n as xs:integer external; " +
      "declare variable $doc external; declare variable $day as xs:date external; " +
      "string-join(($word, $n + 1, count($doc//b), month-from-date($day)), '|')",
  );
  await expect(page.getByRole("button", { name: /^Variables none/ })).toBeVisible();
  await page.getByRole("button", { name: /^Variables none/ }).click();
  const form = page.getByRole("form", { name: "External variables" });
  await form.getByLabel("Variables").fill("$word = x') || 'not code\nn as int = 1");
  await expect(form.getByRole("alert")).toContainText("is not a type");
  await expect(form.getByRole("button", { name: "Apply" })).toBeDisabled();
  await form
    .getByLabel("Variables")
    .fill("# input never becomes query text\n$word = x') || 'not code\nn as xs:integer = 41\ndoc as xml = <a><b/><b/></a>\nday as xs:date = 2026-11-24");
  await form.getByRole("button", { name: "Apply" }).click();
  await expect(page.getByRole("button", { name: /^Variables 4 set/ })).toBeVisible();
  await page.getByRole("textbox", { name: "Query" }).press("ControlOrMeta+Enter");
  await expect(page.locator(".result pre")).toHaveText(["x') || 'not code|42|2|11"]);

  // A wrong value is the server's error, under Messages.
  await page.getByRole("button", { name: /^Variables 4 set/ }).click();
  await form.getByLabel("Variables").fill("n as xs:integer = many");
  await form.getByRole("button", { name: "Apply" }).click();
  await page.getByRole("textbox", { name: "Query" }).press("ControlOrMeta+Enter");
  await expect(page.getByRole("region", { name: "Results" }).getByRole("alert")).toContainText("FORG0001");
});
