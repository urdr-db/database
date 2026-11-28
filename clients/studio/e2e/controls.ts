// Studio's own controls, driven the way a user drives them.
import type { Locator, Page } from "@playwright/test";

/** Opens a Studio drop-down and picks the option named `name`. */
export async function choose(select: Locator, name: string): Promise<void> {
  await select.click();
  await select.page().getByRole("listbox").getByRole("option", { name, exact: true }).click();
}

/** Opens a new tab with the tab bar's + menu, of `kind` (XQuery, XPath or
 * XSLT stylesheet), as a user does. */
export async function newTab(page: Page, kind = "XQuery"): Promise<void> {
  await page.locator(".page:not([hidden])").getByRole("button", { name: "New tab" }).click();
  await page.getByRole("menu", { name: "New tab" }).getByRole("menuitem", { name: kind, exact: true }).click();
}

/** Opens a new tab with the tab bar's + and makes it a stylesheet with
 * the status line's language picker, as a user does. */
export async function newStylesheetTab(page: Page): Promise<void> {
  await newTab(page);
  await choose(page.locator(".statusline").getByRole("combobox", { name: "Language" }), "XSLT 3.0");
}

/** Notes every binary frame the page sends on a WebSocket from now on,
 * as hex, for [`sentWith`]. Call before the page is opened. */
export async function noteSent(page: Page): Promise<void> {
  await page.addInitScript(() => {
    const sent: string[] = [];
    (window as unknown as { urdrSent: string[] }).urdrSent = sent;
    const send = WebSocket.prototype.send;
    WebSocket.prototype.send = function (data: string | ArrayBufferLike | Blob | ArrayBufferView) {
      if (typeof data !== "string" && !(data instanceof Blob)) {
        const bytes = ArrayBuffer.isView(data) ? new Uint8Array(data.buffer, data.byteOffset, data.byteLength) : new Uint8Array(data);
        sent.push(Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join(""));
      }
      send.call(this, data);
    };
  });
}

/** The frames the page sent that hold `text`, oldest first, as hex
 * ([`noteSent`]). */
export async function sentWith(page: Page, text: string): Promise<string[]> {
  const hex = Buffer.from(text, "utf8").toString("hex");
  const sent = await page.evaluate(() => (window as unknown as { urdrSent: string[] }).urdrSent);
  return sent.filter((frame) => frame.includes(hex));
}
