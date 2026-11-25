- `urdr-engine`: the warnings a mode asks for (`warning-on-no-match`,
  `warning-on-multiple-match`) come back among a transformation's
  messages, in order, as text starting with `warning: `, so the shell,
  the HTTP API and the clients show them (X-05).
- `urdr-xslt`: `Messages` keeps messages and warnings in one ordered
  list of `Note`s (`Messages::take_all`) (X-05).
