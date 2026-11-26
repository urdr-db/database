// A stylesheet's HTML output, shown as a browser would show it (decision
// `preview-page`): in Studio's preview page (`public/preview.html`), whose
// own policy lets the output's web styles, images and fonts load while
// none of its scripts run. The desktop app serves the page on a scheme of
// its own, `urdr-preview`, since its web view gives every page it serves
// itself the app's policy. Studio's own policy blocks those, and a frame
// of inline text would inherit it. The page is framed sandboxed, without
// Studio's origin, and gets the HTML by message once it says it is ready,
// and again whenever the output changes, keeping its scroll. Where the
// page cannot be framed (a server that sends it with Studio's policy), the
// output is shown inline as before, without what that policy blocks.
import { useEffect, useRef, useState } from "react";
import { DESKTOP } from "../lib/app";

/** Where the preview page is. The desktop app's web view names a scheme of
 * its own `urdr-preview://localhost/` on macOS and Linux, and
 * `http://urdr-preview.localhost/` on Windows, where the app itself is on
 * `tauri.localhost`. */
const PAGE = DESKTOP
  ? location.hostname.endsWith(".localhost")
    ? `${location.protocol}//urdr-preview.localhost/preview.html`
    : "urdr-preview://localhost/preview.html"
  : `${import.meta.env.BASE_URL}preview.html`;

/** How long the page may take to say it is ready. */
const READY_WAIT = 3000;

export function HtmlPreview({ html, title }: { html: string; title: string }) {
  const frame = useRef<HTMLIFrameElement>(null);
  const [inline, setInline] = useState(false);
  const ready = useRef(false);
  const latest = useRef(html);
  latest.current = html;

  useEffect(() => {
    const onMessage = (e: MessageEvent) => {
      const w = frame.current?.contentWindow;
      if (!w || e.source !== w || !(e.data && (e.data as { previewReady?: boolean }).previewReady)) return;
      ready.current = true;
      w.postMessage({ html: latest.current }, "*");
    };
    addEventListener("message", onMessage);
    const waiting = setTimeout(() => {
      if (!ready.current) setInline(true);
    }, READY_WAIT);
    return () => {
      removeEventListener("message", onMessage);
      clearTimeout(waiting);
    };
  }, []);

  useEffect(() => {
    if (ready.current) frame.current?.contentWindow?.postMessage({ html }, "*");
  }, [html]);

  if (inline) return <iframe className="output-preview" title={title} sandbox="" srcDoc={html} />;
  return <iframe ref={frame} className="output-preview" title={title} sandbox="allow-scripts" src={PAGE} />;
}
