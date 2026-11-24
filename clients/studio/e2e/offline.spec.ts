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
