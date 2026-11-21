# Any user may read their own privileges

Taken on 21 Nov 2026, for work package ST-04.

The Ratatoskr protocol gets `ShowPrivileges`, which any logged-in user may
send. The server answers with `Privileges` frames: the user's name, their
roles, and every grant that applies to them, their own and their roles',
each once. Clients use it to offer only what the user may do: Studio hides
upload, delete and drop for a reader. The answer only informs; the server
still checks every request. The built-in `admin` role allows everything
and lists no grants, so a client treats a user with it as allowed
everything. The shell shows the same with `\whoami`.

Chosen, with the maintainer, over showing every action and explaining the
server's refusal (readers would see buttons that always fail) and over
guessing from what a user can list (an editor who may not manage users
would lose upload). Letting `ListUsers` answer for the caller alone was
also possible, but it would need `ListRoles` too, which reveals other
roles' grants.
