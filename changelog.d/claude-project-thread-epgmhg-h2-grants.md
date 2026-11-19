- `urdr-security`, `urdr-engine`: a user with `manage-users` may only hand
  out grants they hold, and roles whose every grant they hold; only
  administrators give the `admin` role. Changing another user's password
  or dropping them needs every privilege that user has. Before,
  `manage-users` could give itself `admin` or the sandbox's `files`,
  `network` and `processes` (decision 72, security baseline finding H2).
