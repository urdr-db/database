# The server checks the origin of WebSocket upgrades

Taken on 21 Nov 2026, for track ST (work package ST-05).

A browser page of any site can open a WebSocket to any server, and the
browser says which site with the `Origin` header. The server now refuses
an upgrade whose `Origin` is neither its own origin (`https://` and the
request's `Host`) nor one listed with `--allow-origin` or `origins` under
`[websocket]` in `urdr.toml`, answering `403`. An upgrade without `Origin`
is not from a browser page and is accepted, so other clients need no
change.

Logging in needs the password on every connection and no cookie is used,
so a foreign page never acts as a logged-in user. The check still keeps
such a page from trying passwords from a visitor's browser, and from
reaching a server that only that browser can reach, such as one on
`localhost` or a private network. It replaces the rule in spec/protocol
§1 that the server does not check `Origin`.

Studio served by the server (decision `studio-serving`) is on the
server's own origin and needs nothing listed. Studio served from anywhere
else, such as `npm run dev`, needs its origin listed.
