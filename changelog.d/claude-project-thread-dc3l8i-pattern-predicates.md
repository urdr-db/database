- `urdr-xslt`: test a pattern step whose predicates do not depend on
  position on the node alone, not against all its siblings, so applying
  templates to many children of one element is no longer quadratic
  (5,000 children: 37 s to 0.2 s) (X-05).
