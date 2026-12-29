- `urdr-engine`: fix wrong answers of a path from the root (`//k`) asked
  inside an entry that an index found in another path, as in
  `doc("d/c/x")//e[@id = "5"]/count(//k)`. It saw only that entry, not the
  whole document (decision `partial-reads`). The same for `xpath:evaluate`
  and the `validate:` functions given such an entry.
