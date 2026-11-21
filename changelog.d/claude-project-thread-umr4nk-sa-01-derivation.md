- `urdr-xml-validate`: complex types derived from other types, through
  `xs:complexContent` and `xs:simpleContent` extensions and restrictions;
  a restriction must allow only what its base allows
  (`derivation-ok-restriction`, checked on the content models' automata)
  and an extension must be allowed (`cos-ct-extends`). The `block` of
  element declarations is read for that check, and particles with
  `maxOccurs="0"` are left out, as XSD 1.1 says (SA-01, SA-03).
