# Urdr

Urdr is a native XML database written in Rust. It aims for full XPath 3.1, XQuery 3.1 and XSLT 3.0 conformance, ACID transactions on its own MVCC storage engine, a binary wire protocol with a TypeScript client, and results as XML or JSON.

The name comes from Urðr, the Norn who tends Yggdrasil and carves what has been into it.

Status: pre-alpha. You can build it, store XML, and query it with XQuery 3.1 and XPath 3.1 from a shell, over HTTP or from Rust and TypeScript, with full-text search. The file format may still change between builds, and some features are missing; [What works today](docs/guide/what-works.md) lists them.

## Try it

```sh
cargo install --locked --path crates/urdr-server
export URDR_ADMIN_PASSWORD='a long passphrase'
urdr init --data-dir ./urdr-data --self-signed --hostname localhost
urdr serve --data-dir ./urdr-data
```

Then follow [Getting started](docs/guide/getting-started.md) and [Your first database](docs/guide/first-database.md).

## Documentation

To run Urdr and configure it, start with the user guide in [`docs/guide/`](docs/guide/README.md). The rest of `docs/` is the reference for people building Urdr.

## Security

To report a security flaw, please don't open a public issue: see [`SECURITY.md`](SECURITY.md) for how to report it privately and which versions get fixes.

## License

The server is licensed under the Mozilla Public License 2.0 (see `LICENSE`). Client libraries and the protocol specification are licensed under Apache-2.0.
