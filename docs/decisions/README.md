# Decisions, one file each

Decisions 1 to 78 are numbered rows in [`../decisions.md`](../decisions.md) and keep their numbers.

New decisions get a file here instead, so pull requests made in parallel never claim the same number or conflict at the end of one table:

- **Name:** `docs/decisions/<slug>.md`, a short lowercase name with hyphens that says what was decided, such as `xml-to-json.md`. Pick a slug no other file uses.
- **Citing:** write "decision `xml-to-json`" in code, docs and changelog fragments, as numbered decisions are cited as "decision 75".
- **Content:** a title, the date, then the choice in a few sentences, and what it updates or replaces, if anything. Add a row to the list below in the same pull request, kept in alphabetical order.

| Decision | Date | Choice |
| --- | --- | --- |
| [`decision-files`](decision-files.md) | 2026-11-20 | New decisions are one file each, named by slug |
| [`xml-to-json`](xml-to-json.md) | 2026-11-20 | A direct XML-to-JSON mapping with no XML strings |
