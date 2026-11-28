- `urdr-compare`: `urdr-xslt-run` finds the files under its root when the root
  is reached through a symbolic link, such as macOS's temporary folder
  (`/var` is `/private/var`). It refused every document there with
  `FODC0002`, which failed three `xslt_run` tests in the 0.5.0 release run on
  macOS.
