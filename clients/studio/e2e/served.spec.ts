// Studio served by the server itself under /studio/, as in the container:
// it loads under the server's content security policy, suggests the
// server's own address and connects to it (work package ST-05).
import { expect, test } from "@playwright/test";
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
  // The login screen's particles run in a worker, which the policy allows.
  await expect(page.locator(".hero canvas")).toHaveAttribute("data-water", /still|moving/);
  await expect(page.locator(".hero canvas")).toHaveCSS("opacity", "1");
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
  expect(problems).toEqual([]);
});
