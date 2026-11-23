- `urdr-protocol`: protocol 1.5 adds `DescribeSchema`, which answers a
  document's XML Schema or RELAX NG schema as an outline of elements,
  attributes and values (decision `describe-schema`); the Rust and
  TypeScript clients offer it as `describe_schema` and `describeSchema`,
  and `urdr shell` as `\describe-schema` and `\describe-schema-file`.
- `urdr-studio`: document tabs suggest the elements, attributes and values
  the document's schema allows (ST-11 part 2).
