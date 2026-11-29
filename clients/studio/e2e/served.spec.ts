// Studio served by the server itself under /studio/, as in the container:
// it loads under the server's content security policy, suggests the
// server's own address and connects to it (work package ST-05). Under
// that policy it also runs its own WebAssembly in the browser: the other
// tests that use it run under `vite preview`, which sends no policy.
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { connect } from "@urdr/client";
import { PASSWORD } from "./server";

test("the server serves Studio, which connects to it", async ({ page }) => {
  const problems: string[] = [];
  page.on("console", (m) => {
    if (m.type() === "error") problems.push(m.text());
  });
  page.on("pageerror", (e) => problems.push(e.message));

  const host = `localhost:${process.env.URDR_PORT}`;
  const response = await page.goto(`https://${host}/studio/`);
  expect(response?.headers()["content-security-policy"]).toContain("frame-ancestors 'none'");
  await expect(page.getByLabel("Address")).toHaveValue(host);
  // The login screen's ink draws under the policy.
  await expect(page.locator(".connect-ink canvas")).toHaveAttribute("data-ink", /still|moving/);
  await expect(page.locator(".connect-ink canvas")).toHaveCSS("opacity", "1");
  await page.getByLabel("User").fill("admin");
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Connect", exact: true }).click();
  await expect(page.getByText("Connected", { exact: true })).toBeVisible();

  // It opens on Home; the rail leads to the workbench.
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Query", exact: true }).click();
  const editor = page.getByRole("textbox", { name: "Query" });
  await editor.click();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.press("Delete");
  await editor.pressSequentially("6 * 7");
  await page.getByRole("button", { name: /^Run/ }).click();
  await expect(page.locator(".result pre")).toHaveText(["42"]);

  // Evaluate XPath runs in the browser, on Studio's WebAssembly module,
  // which the policy must let it compile.
  const c = await connect({
    port: Number(process.env.URDR_PORT),
    ca: readFileSync(join(process.env.URDR_DATA_DIR!, "tls", "server.crt"), "utf8"),
    username: "admin",
    password: PASSWORD,
  });
  if (!(await c.listDatabases()).includes("served")) {
    await c.createDatabase("served");
    await c.createCollection("served", "box");
    await c.storeDocument("served", "box/letter.xml", "<letter><p>One</p><p>Two</p></letter>");
  }
  await c.close();
  await page.getByRole("navigation", { name: "Main" }).getByRole("button", { name: "Browse", exact: true }).click();
  await page.getByRole("tree", { name: "Databases" }).getByRole("button", { name: "served" }).click();
  await page.getByRole("row", { name: /box Collection/ }).click();
  await page.getByRole("row", { name: /letter\.xml/ }).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Edit as XML" }).click();
  const document = page.getByRole("textbox", { name: "Document" });
  await expect(document).toContainText("Two");
  await document.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Evaluate XPath…" }).click();
  const checks = page.getByRole("region", { name: "Checks" });
  const xpath = checks.getByRole("textbox", { name: "XPath expression" });
  await xpath.fill("//p");
  await xpath.press("Enter");
  await expect(checks).toContainText("2 results");
  expect(problems).toEqual([]);
});
