# Keeping the user guide current

This page is for people and agents who maintain the user guide in
[`docs/guide/`](guide/README.md). It is not part of the guide, so
Studio's Guides page does not show it. The guide describes what Urdr does
today, so it has to move when Urdr does. Two things keep it current.

**1. Every pull request.** `CLAUDE.md` asks that docs move with code. A
pull request that adds or changes a setting, a limit, a default or a
measured target updates the matching page in
`docs/guide/`.

**2. A daily refresh** (decision `user-guide`). Every morning at about
05:45 Prague time, a scheduled Claude session:

1. Reads what merged into `main` since the commit recorded below: merged
   pull requests, new `changelog.d/` fragments, and new decision files.
2. Finds anything user-visible: a new or changed setting, flag, config
   key, environment variable, limit, default, index or full-text option,
   or a new measured result (QT3 pass rate from the latest `main` CI run,
   nightly benchmark results on the `bench-results` branch).
3. Updates the guide's pages, moves the marker below to the new `main`
   commit, and opens one pull request for Martin's review. When nothing
   user-visible changed, it opens no pull request.

The refresh writes only in `docs/guide/`, this page's sync marker and
its own changelog fragment.
If a merged change contradicts the guide in a way it cannot resolve from
the code, it says so in the pull request instead of guessing.

## What a page must say

- What the feature is, in plain words, before how to set it.
- Every setting with its default, its unit and where it is set (flag,
  `urdr.toml` key, shell command, HTTP route, or Rust API only).
- How it is measured, when there is a target, with the date and commit
  of each number.
- A link to the detailed reference elsewhere in `docs/`.
- A new page goes into the list in [the guide's README](guide/README.md): Studio
  builds its Guides list from it. A list item without a link is a group of
  the items under it.
- XQuery examples are code blocks marked `xquery`, and shell sessions
  start with `urdr>`: Studio opens either in a new query tab.
- Examples use made-up data, such as the `library` database of
  [Your first database](guide/first-database.md), never the names, paths or
  text of a real project's data.

## Sync marker

Last synced with `main` at commit:

<!-- guide-sync: 3d0b807 -->
`c582a39` (26 Nov 2026)
