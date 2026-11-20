# Urdr

Urdr is a native XML database written in Rust. It aims for full XPath 3.1, XQuery 3.1 and XSLT 3.0 conformance, ACID transactions on its own MVCC storage engine, a binary wire protocol with a TypeScript client, and results as XML or JSON.

The name comes from Urðr, the Norn who tends Yggdrasil and carves what has been into it.

Status: pre-alpha, nothing usable yet.

## Documentation

To run Urdr and configure it, start with the user guide in [`docs/guide/`](docs/guide/README.md). The rest of `docs/` is the reference for people building Urdr.

## License

The server is licensed under the Mozilla Public License 2.0 (see `LICENSE`). Client libraries and the protocol specification are licensed under Apache-2.0.
