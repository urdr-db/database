// Shows the HTML output Studio sends from its preview frame (decision
// `preview-page`). Studio frames this page sandboxed, without its origin,
// and sends the output once this page says it is ready, and again after
// each refresh. The output replaces this page's document; its scripts do
// not run, because the page's policy allows only this file. The page
// stays this page: links do not leave it, and a refresh tag is dropped,
// so that the next output comes here and nowhere else.
addEventListener("message", (e) => {
  if (e.source !== parent || !e.data || typeof e.data.html !== "string") return;
  const x = scrollX;
  const y = scrollY;
  const page = new DOMParser().parseFromString(e.data.html, "text/html");
  for (const m of page.querySelectorAll("meta[http-equiv]")) if (/^\s*refresh\s*$/i.test(m.getAttribute("http-equiv") ?? "")) m.remove();
  document.replaceChild(document.adoptNode(page.documentElement), document.documentElement);
  scrollTo(x, y);
});
addEventListener(
  "click",
  (e) => {
    const a = e.target instanceof Element ? e.target.closest("a[href]") : null;
    if (a && !a.getAttribute("href").startsWith("#")) e.preventDefault();
  },
  true,
);
parent.postMessage({ previewReady: true }, "*");
