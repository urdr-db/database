# Studio's start screen

Taken on 25 Nov 2026 by Martin, from mock-ups on the design canvas "Urdr
Studio design" (Edit start boards A, A without a server, and A with the
servers listed).

- **Half and half, always.** The marbled ink takes the left half of the
  window and the work the right half, with nothing squeezed to make room.
  A window narrower than 900 px stacks them.
- **Served by a server,** the right half is the login only: the saved
  servers as one line of tabs (as many as fit, the rest under **N more**,
  then **New server**; a right-click forgets one), Address beside Server
  label, User beside Password, the colours on the left and Test and
  Connect on the right. No tagline under the heading.
- **In the offline and desktop apps** the right half lists the latest
  projects above the login, in two columns, with New project, Open a
  folder and All projects, and Start without a server centred under them
  (Martin, 29 Nov 2026: New query and New stylesheet left the start
  screen; Home and Query still offer them). The desktop app's login also
  has a Connect through SSH switch under User and Password. The app asks each
  saved server whether it answers, by opening a WebSocket and closing it
  again without logging in:
  - no saved server answers and there are projects: the projects take the
    half, ten of them, and the login folds behind **Connect to a server**;
  - a server answers, or the user opens the login: projects and login
    share the half;
  - the user hid the projects: the saved servers are listed in detail
    (address, user, last used, answering or not) above the login.
    Studio remembers this in the browser.
- **Asked to log in** (Log in in the title bar, or a server from Home's
  Your servers), the login never folds.

Pitfalls weighed: probing saved servers costs one short connection each
at start, which a server's log shows; a server that refuses the app's
address (`--allow-origin`) counts as not answering, which is also when a
login there would fail.
