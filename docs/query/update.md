# XQuery Update

The XQuery Update Facility 3.0 lets a query change documents instead of only reading them (track `docs/work-packages/update.md`). It is an optional feature (invariant 12): a host turns it on with `ParseOptions::update` and `StaticContext::update`. None of its syntax is a valid XQuery 3.1 expression, so turning it on changes the meaning of no query (invariant 11).

## Syntax (U-01)

| Expression | Meaning |
| --- | --- |
| `insert node(s) S into T`, `as first into`, `as last into`, `after`, `before` | Inserts copies of `S` into or beside `T`. `into` appends, like `as last into`. |
| `delete node(s) T` | Deletes `T`. |
| `replace node T with S` | Replaces `T` by copies of `S`. |
| `replace value of node T with S` | Replaces the text, attribute value or children of `T` by the string value of `S`. |
| `rename node T as N` | Gives `T` the name `N`. |
| `copy $c := E, … modify U return R` | Changes copies of `E` with `U`, in memory, and returns `R`. Stored documents are never touched. |
| `E transform with { U }` | Short form: each item of `E` copied and changed by `U`, with the copy as context item. |
| `invoke updating F(args)` | Calls an updating function item. |
| `declare updating function`, `%updating`, `%simple` | Marks a function as updating (or, explicitly, not). `declare updating function` is the 1.0 spelling of `declare %updating function`. |
| `declare revalidation skip` | The only revalidation mode Urdr offers; `strict` and `lax` raise `XUST0026`. |

`insert`, `delete`, `replace`, `rename`, `copy`, `transform` and `invoke` stay ordinary element names wherever the keyword is not followed by `node`, `nodes`, `value of`, `$`, `with` or `updating`, so `delete/node` is still a path.

## Static rules (U-01)

Every expression is *updating* (it produces changes and the empty sequence), *simple* (it produces a value) or *vacuous* (`()` or a call of `fn:error`: neither). `urdr-xq-analyze` checks, after resolving names:

- The operands of every expression are simple (`XUST0001`), with these exceptions: the operands of `,` and the branches of `if`, `switch`, `typeswitch` and `try`/`catch` may be updating or vacuous all together, and the `return` clause of a FLWOR expression may be updating. Such an expression is updating if any part is.
- A call of a function declared `%updating`, an arrow call (`$x => local:f()`) of one, and `invoke updating` are updating. A partial application (`local:f(?)`) is simple: it makes a function item.
- `modify` in a copy expression and `transform with` must be updating or vacuous (`XUST0002`); the copies and `return` simple. The whole expression is simple.
- An `%updating` function's body must be updating or vacuous (`XUST0002`) and it may not declare a return type (`XUST0028`); any other function's body must be simple. Variable initializers are simple.
- `%updating` and `%simple` together, or twice, raise `XUST0033`; on a variable, `XUST0032`. A second `declare revalidation` raises `XUST0003`.
- The main query body may be updating.

Without the feature, `%updating` is an unknown annotation in a reserved namespace (`XQST0045`), as in XQuery 3.1.

## Not yet

Planning and running update expressions (U-02 on in-memory documents, U-04 on stored ones) come next; until then the planner answers them with `urdr:NIMP0001`. Pending update lists, `fn:put`, `urdr:delete-document`, `urdr:rename-document` and the dynamic errors (`XUDY…`, `XUTY…`) arrive with them.
