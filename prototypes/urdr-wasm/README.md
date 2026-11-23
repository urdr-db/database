# Urdr in the browser: feasibility spike

**Prototype only. Not for merge.** This branch checks whether Urdr's query
engine, XSLT and XSD validation run as WebAssembly in a browser on
in-memory documents.

## Run it

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.130 --locked
cd prototypes/urdr-wasm
cargo build --target wasm32-unknown-unknown --release
wasm-bindgen --target web --out-dir web/pkg target/wasm32-unknown-unknown/release/urdr_wasm.wasm
wasm-opt -Oz --all-features --strip-debug web/pkg/urdr_wasm_bg.wasm -o web/pkg/urdr_wasm_bg.wasm  # optional
node run.cjs   # needs Playwright; serves web/ and runs the page in headless Chromium
```

## Spike-only changes to core crates

Each is marked `PROTOTYPE ONLY` in the source.

- `urdr-io/src/platform.rs`, `urdr-bufmgr/src/vm.rs`: stubs that return
  `Unsupported` on targets with no file or virtual-memory API. Needed only
  because `urdr-fulltext` depends on the storage stack.
- `urdr-xq-exec/src/eval.rs`: skips `SystemTime::now` on wasm32, which panics
  there. Every evaluation reads the clock up front, even when the query never
  calls `current-dateTime()`.
- `urdr-xslt/src/transform.rs`, `call.rs`: `TransformOptions::current_datetime`
  so a host can pass the browser's clock, as XQuery's `DynamicContext` allows.

`.cargo/config.toml` gives the module an 8 MiB stack. With the 1 MiB default,
a recursive function about 150 calls deep overflows and crashes the tab.
