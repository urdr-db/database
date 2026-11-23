# User guide in docs/guide, refreshed daily

Taken on 20 Nov 2026 by Martin.

Documentation for people who run Urdr lives in `docs/guide/` as plain
Markdown, read on GitHub. It covers every setting, how each feature works,
and how Urdr is measured (disk size, benchmarks, QT3 pass rates). The rest
of `docs/` stays the reference for people building Urdr.

A scheduled session refreshes the guide once a day, early in the morning
Prague time: it reads what merged since the commit recorded in
`docs/user-guide-maintenance.md` (kept outside `docs/guide/` so Studio's
Guides page does not show it) and opens one pull request when anything
user-visible changed.

Chosen over an mdBook website (a search box and navigation, but one more
build to maintain, and CI changes need review) and over docs kept outside
the repository (not reviewed with the code, so they drift). Daily was
chosen over weekly (docs a week behind, larger batches) and over a refresh
after every merge (dozens of tiny pull requests a day).
