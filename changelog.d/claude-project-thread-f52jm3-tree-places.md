- `urdr-xdm`: a tree made inside a `Place` scope gets a place in the
  query (which divided piece of work, which turn, which tree of the
  turn), and the order of trees and `fn:generate-id` come from places,
  so that they will be the same at every run when a query uses several
  cores (decision `query-cores`, "the same on every run"). `TreeMark`
  holds a tree's number and place; parsed, constructed, validated and
  untyped trees keep one. Nothing enters a scope yet, so every number,
  order and name is what it was (follows P1-05).
