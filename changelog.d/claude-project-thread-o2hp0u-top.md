- `urdr-engine`: a top-N lookup keeps the first N hits as it goes
  through them, mostly with one collation comparison per hit, and
  `ValueIndex::eq_valued` and `starts_with_valued` no longer sort hits
  nobody needs sorted. At 100 MB in `urdr-compare`, prefix lookups with
  12,000 to 26,000 hits are about 25% faster and others about 15%.
