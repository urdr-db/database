# Coverage tracking

Taken on 24 Nov 2026 by Martin.

Test coverage, the share of lines that run while the tests run, is
measured once a night in `nightly.yml` and charted in the maintainer's
chart notebook, like the QT3 pass rate. It covers the Rust workspace, with
all fetched test data, and the TypeScript client's unit and live tests. It
never fails CI: coverage is a way to find untested code, not a score to
meet.

Other options considered: measuring every pull request and failing when
coverage drops (each pull request about 20 minutes slower, and a number
to meet rewards tests that run code without checking it), or measuring
only by hand when asked.
