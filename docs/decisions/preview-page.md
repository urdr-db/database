# Studio shows a stylesheet's HTML output in a preview page with its own policy

Taken on 26 Nov 2026 by Martin, for track ST.

Studio's **Preview** shows an HTML output as a browser would: its `https`
styles, images and fonts load, and none of its scripts run. Until now the
output was framed as inline text, which inherits Studio's own policy, so
a TEI page's stylesheet from the web never loaded.

- **A page of its own.** Studio ships `preview.html`. The page's policy
  lets styles, images, fonts and media load from `https:` and `http:`,
  and runs no script but its own, named by its hash, which works in a
  sandboxed frame on every browser engine. Studio frames
  it with `sandbox="allow-scripts"`, so the output has no origin and
  reaches neither Studio's storage nor its connection, and sends it the
  HTML by message; the page swaps it in, keeping its scroll, and keeps
  links and refresh tags from taking the frame elsewhere.
- **Studio keeps its policy.** Only the preview page is looser. Each host
  lets Studio frame it: the server sends it with `frame-ancestors 'self'`
  (a core change for the maintainer's review), and the desktop app serves
  it on a scheme of its own, `urdr-preview`, since its web view gives the
  app's policy to every page it serves itself.
- **Old hosts still work.** Where the page cannot be framed, as from a
  server that sends it with Studio's policy, Studio shows the output
  inline as before, without what that policy blocks.
- **The preview follows edits.** While an output is previewed, the
  stylesheet runs again a moment after its text, its Source tab's text or
  a project file changes.

Changed on 30 Dec 2026 by Martin: the user may let one preview run its
page's own scripts.

- **Off until asked, for one preview.** A page with scripts says that they
  are off, with **Allow scripts in this preview**. The answer is forgotten
  when that preview is closed, and is never saved.
- **Still cut off.** The frame stays without an origin, so a script
  reaches neither Studio's storage nor its connection nor the login. It
  can send what the page shows to a website, which Studio's text says.
- **Inline scripts only.** Scripts a page loads from the web do not run:
  the policy the server sends with `preview.html` does not allow them, and
  it is unchanged.
- **Not in the desktop app**, whose frames share a web view with the app's
  own commands.

Options considered:

- **Loosen Studio's own policy** for styles, images and fonts from
  `https:`: one line, but every page of Studio could then load them.
- **Keep the preview inline**: no web styles, as before.
