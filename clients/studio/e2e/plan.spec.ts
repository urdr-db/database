// The plan as a tree of coloured steps, with the legend pinned under it
// (Studio 0.1.1).
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";

test("shows the plan as a tree that folds, with a legend, or as text", async ({ page }) => {
  const setup = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  await setup.createDatabase("planets");
  await setup.createCollection("planets", "inner");
  await setup.storeDocument("planets", "inner/a.xml", '<planets><planet key="venus"/><planet key="mars"/></planets>');
  await setup.close();

  await page.goto("./");
  await page.evaluate(() => localStorage.removeItem("urdr-studio.tabs"));
  await page.reload();
  await page.getByLabel("Address").fill(`localhost:${process.env.URDR_PORT}`);
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
  const editor = page.getByRole("textbox", { name: "Query" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  await editor.pressSequentially('collection("planets/inner")//planet[@key = "mars"]');
  await page.getByRole("button", { name: "Explain" }).click();

  const tree = page.getByRole("tree", { name: "Plan" });
  const scan = tree.getByRole("treeitem", { name: /^IndexScan/ });
  await expect(scan).toBeVisible();
  await expect(scan.locator("> .plan-step")).toHaveClass(/\bindex\b/);
  await expect(tree.getByRole("treeitem", { name: /^Filter/ }).locator("> .plan-step")).toHaveClass(/\bfilter\b/);
  await expect(tree.getByRole("treeitem", { name: /^Call fn:collection/ }).locator("> .plan-step")).toHaveClass(/\bscan\b/);
  await expect(page.getByRole("note", { name: "Plan colours" })).toHaveText(/Reads documents.*Uses an index.*Filters.*Builds the result/);

  // Folding hides the steps under a step.
  await expect(scan).toHaveAttribute("aria-expanded", "true");
  await scan.getByRole("button", { name: "Fold" }).first().click();
  await expect(scan).toHaveAttribute("aria-expanded", "false");
  await expect(tree.getByRole("treeitem", { name: /^Call fn:collection/ })).toHaveCount(0);
  await scan.getByRole("button", { name: "Unfold" }).click();
  await expect(tree.getByRole("treeitem", { name: /^Call fn:collection/ })).toBeVisible();

  // As text, it is the server's plan, and the legend goes.
  await page.getByRole("button", { name: "Show as text" }).click();
  await expect(page.locator("pre.plan")).toContainText("IndexScan #0 path-index");
  await expect(page.getByRole("note", { name: "Plan colours" })).toHaveCount(0);
  await page.getByRole("button", { name: "Show as tree" }).click();
  await expect(tree).toBeVisible();
});
