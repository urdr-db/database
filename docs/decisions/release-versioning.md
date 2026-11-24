# Releases stay 0.x, with no stability promise yet

Taken on 24 Nov 2026 by Martin, while listing what still blocks a public 1.0.

Urdr keeps releasing as 0.x versions (0.3.1 is the latest). No release
promises yet that the wire protocol, the on-disk data format, the HTTP API
or the Rust engine API stay compatible; any 0.x release may change them,
as decision 11 already said of the embedding API. The protocol spec keeps
its "draft" status, and a data format change goes through `urdr upgrade`
(decision `format-upgrade`), not a guarantee.

The stability promise was the first item on the 1.0 blocker list. It is
dropped for now, and the rest of that list (upgrade from 0.3 data, all
three operating systems, the benchmark gates, full text FT-04 to FT-07,
the final security sweep) is the list for the next public 0.x release.

When 1.0 comes, it must say which of the protocol, the data format, the
HTTP API and the engine API stay compatible, and freeze them. That choice
waits until then.

Other option considered: promise stability at 1.0 now, which would have
frozen the protocol and data format while full text, XSLT and the
benchmark work still change them.
