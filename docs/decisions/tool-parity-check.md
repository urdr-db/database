# Every protocol field says which tools offer it

Taken on 25 Nov 2026 by Martin, after the second feature-parity audit
found a protocol field (full-text `lemmas`, protocol 1.14) that the shell
and both clients offered and Studio did not. It extends decision
`tool-parity` to Studio and the TypeScript client.

- **A list.** `docs/parity/protocol-fields.txt` names every field of every
  message of the wire protocol, with, for each of the shell, the Rust
  client, the TypeScript client, Studio and the HTTP API, `yes`, `n/a`
  (not meant to have it) or `gap` (should, and does not yet). Fields that
  existed on 25 Nov 2026 say `audited`, which the audit of that day
  covered.
- **A check.** `cargo xtask check-parity <base-ref>` fails a pull request
  when the protocol has a field the list lacks, the list names a field
  the protocol dropped, or a new line says `audited`. It runs in CI beside
  the changelog check. It checks that someone decided per tool, not that
  the code works: tests prove that.
- **A checklist.** CLAUDE.md's "Every tool gets the feature" rule names
  Studio and the TypeScript client too, and asks for a look at features
  that change no protocol field but change what a tool must show (such as
  a new kind of message), which no check can see.

Rejected: a checklist alone (the lemmas gap slipped past the existing
rule), a check alone (it cannot see display gaps), and generated tests per
tool (heavy for what they add).
