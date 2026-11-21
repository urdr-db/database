// Studio's own controls, driven the way a user drives them.
import type { Locator } from "@playwright/test";

/** Opens a Studio drop-down and picks the option named `name`. */
export async function choose(select: Locator, name: string): Promise<void> {
  await select.click();
  await select.page().getByRole("listbox").getByRole("option", { name, exact: true }).click();
}
