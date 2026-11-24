# Client parity: close the client-only gaps first

Taken on 24 Nov 2026 by Martin, after the feature-parity audit of every
tool (shell, Rust client, TypeScript client, Studio and HTTP API).

The gaps that users hit in normal work and that need no server change
(priority 1) are closed first, before the smaller ones:

1. Studio shows `xsl:message` and `xsl:assert` output (#447).
2. Studio binds external variables of a query (#447).
3. The Rust client and the shell run XPath and set the language version
   and serialization parameters (#444).
4. The Rust client and the shell cancel running queries (Ctrl+C in the
   shell) and stream results as they arrive (#449).
5. The shell's `\transform` takes local files, sources in other
   databases, initial templates and modes, and typed parameters (#444).

Priority 2 follows later: Studio's initial mode and sent source text for
transforms, saves inside a transaction, login tokens for scripts,
namespaced variables in the TypeScript client, and create-only or
replace-only stores in the shell. Gaps that need a protocol change (a
per-query implicit timezone) wait for Martin's approval. This applies
decision `tool-parity` to features that came before it.
