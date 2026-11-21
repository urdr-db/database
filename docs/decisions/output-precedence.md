# Output precedence

Taken on 21 Nov 2026.

A query can declare how its results are serialized (`declare option
output:method "json";`), and a request can ask for an output method and
parameters too. For server results, the query's declarations apply by
default, and whatever the request sets explicitly wins over them. A
request that leaves the output method unspecified gets the query's
method, or `xml` when the query declares none.

Clients that always sent a method would otherwise hide the query's own
declaration, and clients that need a fixed format can still ask for one.
The Rust and TypeScript clients send a method only when the caller
chooses one.

This reverses the sentence in `spec/protocol` that gave the query prolog
precedence; that sentence changes in its own pull request, as protocol
changes need the maintainer's review.
