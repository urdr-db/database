- `urdr-server`: Studio served by the server may compile its own WebAssembly
  module again: its content security policy now allows `'wasm-unsafe-eval'`
  (WebAssembly only, not `eval`), so Evaluate XPath in the Found panel, offline
  checks and offline transforms no longer fail in the browser.
