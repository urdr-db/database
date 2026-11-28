- `urdr-compare`: the XSLT comparison measured again on `main` with the source read on several
  threads (#823): when both run the same transformation again, Urðr is ahead of Saxon-HE on six of
  the ten workloads and of BaseX with Saxon on all seven measured inside the database. The parser's
  page sets the reader beside `quick-xml` (X-02).
