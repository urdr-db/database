- `urdr-security`: `Sandbox::open_file` opens a file from the allowed
  folder down without following any symbolic link, so a link swapped in
  after the check cannot lead out of it (P1-21).
- `urdr-engine`: files queries read count toward the query's memory limit
  together with everything else it holds, not only one at a time (P1-21).
