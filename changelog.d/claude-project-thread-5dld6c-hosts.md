- `urdr-engine`: queries fetch `https:` documents from the hosts the server
  opens with `--allow-host`, for users with the `network` grant:
  `fn:doc`, `fn:unparsed-text` and `fn:json-doc`, every redirect and every
  resolved address checked again. Plain `http:` and internal addresses
  only for a host the server names exactly (P1-21).
- `urdr-security`: `Sandbox::url` checks a query's fetch address; host
  patterns written `http://name[:PORT]` also allow plain `http:` (P1-21).
