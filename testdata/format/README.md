# Databases written by earlier builds

Each folder here is a databases folder (`<data-dir>/databases`) written by
an earlier build of Urdr, kept so that every later build is tested against
it (ARCHITECTURE.md invariant 3, decision `format-upgrade`). The files are
gzipped because the log and data files are mostly preallocated zeros; the
tests unpack them into a temporary folder. Never change or regenerate a
folder: add a new one for a new format.

| Folder | Written by | Data format | Holds |
| --- | --- | --- | --- |
| `v1-before-versioning` | `main` at 7db0b3c (22 Nov 2026), before databases recorded a data-format version | 1, with no version record | Database `letters`, collection `c` with `1.xml` to `3.xml`: each with an `xml-model` processing instruction, a comment, a character reference and a CDATA section |
