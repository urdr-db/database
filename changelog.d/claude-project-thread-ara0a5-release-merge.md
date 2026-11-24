- Release workflow: a one-click release no longer fails when pull requests
  are merged into `main` while it runs. `main` is fast-forwarded to the
  release commit when it has not moved, and the release commit is merged
  into it otherwise; the tag stays on the tested commit.
