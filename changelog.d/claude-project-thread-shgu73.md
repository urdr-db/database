- `urdr-studio-desktop`: connect through SSH (ST-15 part 3): a "Connect through SSH"
  switch in the connect form runs the system's `ssh -W` with the user's own config,
  agent and `known_hosts`, asks about unknown host keys in a system dialog, and never
  asks for or keeps an SSH passphrase or password.
