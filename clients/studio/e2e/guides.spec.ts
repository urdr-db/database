// The user guide inside Studio (Studio 0.1.1): the pages in the README's
// order and groups, the outline, search, links between pages, and examples
// that open in a new query tab.
import { expect, test, type Page } from "@playwright/test";
import { PASSWORD } from "./server";

async function login(page: Page) {
  await page.goto("./");
  await page.evaluate(() => localStorage.removeItem("urdr-studio.tabs"));
  await page.reload();
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();
}

const pages = (page: Page) => page.getByRole("navigation", { name: "Guide pages" });
const article = (page: Page) => page.locator("article.guide-text");
const queryTabs = (page: Page) => page.getByRole("tablist", { name: "Queries" }).getByRole("tab");

test("reads the guide, in the README's order and groups", async ({ page }) => {
  await login(page);
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Guides", exact: true }).click();
  await expect(article(page).getByRole("heading", { level: 1 })).toHaveText("Getting started");
  await expect(pages(page).getByRole("button", { name: "Getting started" })).toHaveAttribute("aria-current", "page");
  // The page's own styles apply (in 0.1.1 an unclosed rule above them
  // left the guide unstyled).
  await expect(article(page)).toHaveCSS("padding-left", "48px");
  await expect(page.getByRole("navigation", { name: "On this page" })).toBeVisible();

  // Groups start folded and open only when the user opens them.
  const querying = pages(page).getByRole("button", { name: "Querying" });
  await expect(querying).toHaveAttribute("aria-expanded", "false");
  await expect(pages(page).getByRole("button", { name: "Full-text search" })).toHaveCount(0);
  await querying.click();
  await expect(querying).toHaveAttribute("aria-expanded", "true");
  await expect(pages(page).getByRole("button", { name: "Full-text search" })).toBeVisible();
  await querying.click();
  await expect(pages(page).getByRole("button", { name: "Full-text search" })).toHaveCount(0);
  // A link into a folded group shows the page and leaves the group folded.
  await pages(page).getByRole("button", { name: "Your first database" }).click();
  await article(page).getByRole("link", { name: "Searching collections" }).first().click();
  await expect(article(page).getByRole("heading", { level: 1 })).toHaveText("Searching collections");
  await expect(querying).toHaveAttribute("aria-expanded", "false");
  // An opened group stays open after leaving the guides and coming back.
  await querying.click();
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Logs", exact: true }).click();
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Guides", exact: true }).click();
  await expect(pages(page).getByRole("button", { name: "Querying" })).toHaveAttribute("aria-expanded", "true");

  // The outline lists the page's sections.
  await pages(page).getByRole("button", { name: "Searching collections" }).click();
  const outline = page.getByRole("navigation", { name: "On this page" });
  await expect(outline.getByRole("link", { name: "Which lookups stay fast" })).toBeVisible();

  // An XQuery example opens in a new query tab.
  await article(page).locator(".guide-code").filter({ hasText: "declare variable $shelf external" }).getByRole("button", { name: "Open in a new query" }).click();
  await expect(queryTabs(page)).toHaveCount(2);
  await expect(page.getByRole("textbox", { name: "Query" })).toContainText("declare variable $shelf external;");

  // A shell example opens with the context its session set.
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Guides", exact: true }).click();
  await pages(page).getByRole("button", { name: "Your first database" }).click();
  await article(page).locator(".guide-code").filter({ hasText: "urdr> //book[@id = 'b3']/title;" }).getByRole("button", { name: "Open in a new query" }).click();
  await expect(page.getByRole("textbox", { name: "Query" })).toHaveText("//book[@id = 'b3']/title");
  await expect(page.getByRole("button", { name: /^Context/ })).toContainText("library / books/catalog.xml");

  // Links between pages stay in Studio.
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Guides", exact: true }).click();
  await article(page).getByRole("link", { name: "Searching collections" }).first().click();
  await expect(article(page).getByRole("heading", { level: 1 })).toHaveText("Searching collections");

  // Search finds pages by their text.
  await page.getByLabel("Search the guides").fill("stop words");
  await expect(pages(page).getByRole("button")).toHaveText(["Full-text search"]);
  await page.getByLabel("Search the guides").fill("");

  // Home suggests pages.
  await page.getByRole("button", { name: "Home" }).click();
  await page.getByRole("region", { name: "Guides" }).getByRole("button", { name: "Using Studio" }).click();
  await expect(article(page).getByRole("heading", { level: 1 })).toHaveText("Using Studio");
});
