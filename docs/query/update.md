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
| `invoke updating F(args)` | Calls a function item, updating or not (section 5.5). |
| `declare updating function`, `%updating`, `%simple` | Marks a function as updating (or, explicitly, not). `declare updating function` is the 1.0 spelling of `declare %updating function`. |
| `declare revalidation skip\|strict\|lax` | How changed trees are validated again once the updates are applied (see [Revalidation](#revalidation)). `skip` is the default. |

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

## Running updates (U-02)

An updating query changes nothing while it runs. Each updating expression checks its operands, copies the nodes it inserts, and adds *update primitives* ("insert these nodes after that node", "rename this one") to a *pending update list*; then it returns the empty sequence. Only when the whole query has finished is the list checked and applied, all at once. This is like a shopping list: you write down everything first and go to the shop once, so the query never sees half of its own changes, and a list that fails its checks changes nothing at all.

- `urdr-xq-update` holds the list (`PendingUpdates`), its checks and `apply`, which applies a list to in-memory trees. In-memory trees are immutable, so applying builds a new version of each touched tree and reports which new root replaces which old one.
- `fn:put` and Urdr's document functions without a static base URI keep their URI as written, for the host to read; Urdr's engine reads it as `database/path` (see below).
- `urdr_xq_exec::evaluate_updating` runs a query and returns its result with the list, unapplied; the host decides what to apply it to. `evaluate` runs the same query and drops the list.
- `copy … modify … return` and `transform with` keep the updates of their `modify` clause in a list of their own and apply it to the copies straight away, so `return` sees the changed copies. Those updates never reach the query's list. Copies keep the in-scope namespaces of what they copy.
- `fn:put($node, $uri)` (and the 3.0 form with a third, unused parameters argument) records that `$node` is to be stored under `$uri`, resolved against the static base URI; the host stores it when it applies the list, after the other updates, so the stored node includes them. Urdr stores document and element nodes only (`FOUP0001` otherwise); an invalid URI raises `FOUP0002`, two puts to one URI `XUDY0031`. `fn:put` exists only with the Update feature.
- Copies made by `copy … modify` and `transform with`, and the copies of inserted and replacing content, follow the prolog's `copy-namespaces` mode: under `no-preserve` a copied element keeps only the namespaces its own names use.
- Under `inherit` (the default), inserted and replacing nodes also get the namespaces of their new parent, and a binding an update adds to an element (by a new name or attribute) reaches its descendants (`upd:propagateNamespace`). Under `no-inherit`, every element keeps only the namespaces it had and those its own names need; the parent's others are undeclared. A list made partly under `no-inherit` applies wholly so (`PendingUpdates::set_no_inherit`). A new version of a stored document always inherits, because XML 1.0 cannot undeclare a prefix.
- Updating functions (`declare %updating function`, `%updating function () { … }`) add to the list of whoever called them. Calling an updating function item needs `invoke updating $f(…)`; a plain dynamic call `$f(…)` raises `XUDY0038`. `invoke updating` also accepts a function that is not updating, as section 5.5 of XQuery Update 3.0 allows, and returns its result.

### Types after an update

Updating a validated tree keeps what validation found wherever the updates leave the tree alone (XQuery Update 3.0, `upd:removeType` and `upd:setToUntyped`):

- A node whose content, attributes, name or value an update changes loses its type, and so do its ancestors: an element becomes `xs:anyType`, with its string value as its untyped typed value, and is no longer nilled or an ID; an attribute becomes `xs:untypedAtomic`. That covers the parent of an element, attribute or text node that is inserted next to, deleted or replaced, and an element that gets attributes, new content, or elements or text inserted into it.
- Inserting, deleting or replacing comments and processing instructions changes no type.
- Every other node keeps its type, typed value, `nilled`, `is-id` and `is-idrefs`.
- Inserted and replacing nodes keep the types their copies have (under `construction preserve`, the originals'; under `strip`, none), unless their new parent is `xs:untyped`, in which case they are untyped too.
- The copies of `copy … modify` and `transform with` are untyped whatever the construction mode: elements `xs:untyped`, attributes `xs:untypedAtomic`, and only `xml:id` attributes are IDs.

`urdr_xq_update::apply` gives the new version of a validated tree with these properties. Stored documents keep no types (SA-D2), so this matters for in-memory trees: documents a query validates, and those a host such as the XQUTS runner validates before the query reads them.

### Revalidation

`declare revalidation strict` and `declare revalidation lax` validate each tree the updates change once they are applied (`upd:revalidate`; decision [`update-revalidation`](../decisions/update-revalidation.md)):

- An in-memory tree is validated as `validate strict { }` or `validate lax { }` would validate it, against the in-scope schema definitions and the schemas the host supplies for validation, and keeps the types validation gives it. That covers the copies of `copy … modify` too, which revalidation types afresh.
- A stored document is validated the same way before anything is saved, but stored as it is: the store keeps no types.
- A tree that is not valid raises `XQDY0027`, and nothing changes; under `strict`, a tree whose element no schema declares raises `XQDY0084`.
- The mode is that of the module whose code makes the first update of the list.

Order of application, when one list changes the same node in several ways (XQuery Update 3.0, `upd:applyUpdates`): inserts, renames and value changes first; `replace node` wins over `delete` of the same node and over any change inside it; `replace value of node` on an element replaces all its children, including inserted ones; adjacent text nodes are merged afterwards. `into` appends, after `as first into` content and before `as last into` content.

Dynamic errors raised while the query runs: `XUDY0027` (empty target), `XUTY0004`–`XUTY0008`, `XUTY0010`–`XUTY0013`, `XUTY0022`, `XUDY0009`, `XUDY0014` (`modify` changed something that is not its copy), `XUDY0025`, `XUDY0029`, `XUDY0030`, `XUDY0037`, `XUDY0038`, and the constructor errors `XQDY0026`, `XQDY0064`, `XQDY0072`, `XQDY0074`, `XQDY0096`. Raised when the list is checked or applied: `XUDY0015`, `XUDY0016`, `XUDY0017` (two renames, two replacements or two value changes of one node), `XUDY0021` (duplicate attributes), `XUDY0023`, `XUDY0024` (namespace conflicts; a binding an element inherits from its parent conflicts with a new name that gives its prefix another URI, while one it declares only for its own name may be replaced), `XUDY0031`.

## Updating stored documents (U-04)

Every XQuery query the engine runs may update stored documents (`Session::execute`; `Session::execute_update` also says how many documents changed). It works like saving a file you edited in a shared folder, with a check that nobody else saved it in the meantime:

1. The query reads one snapshot of the database, as any query does, and builds its pending update list there. Other reads and writes on the database go on meanwhile (Martin's choice over running update queries alone on the database).
2. When it has finished, the list is checked, and each stored document it changes is rebuilt in memory as its next version, as events with, for each node, the node it was (`urdr_xq_update::document_version`). Nodes the updates renamed or gave a new value keep their identity; inserted nodes, copies and new element content are new.
3. All changed documents are saved in one transaction on the database's thread (`Catalog::update_xml`, `NodeStore::store_version`). Each becomes a new version with a new version token: kept nodes keep their node IDs, new nodes get IDs between their neighbours that no earlier version used (decision U-D5), and unchanged nodes keep their entity references and CDATA sections. The path, value, range and full-text index entries of the old version are removed and those of the new one added in the same transaction (invariant 9).
   A crash test (`an_update_cut_off_by_a_crash_is_all_or_nothing` in `urdr-catalog`) cuts such a transaction off at random moments and finds it wholly there or wholly absent, index entries included.
4. If any of the documents changed after the query read it, the save fails with `urdr:TXN0001` and nothing changes; the query can be run again. If anything else fails (a range index key that fails on the new content, `urdr:INDX0001`, or a full disk), nothing changes either.

Rules:

- Saving needs `write` on the collection of every changed document (`urdr:PERM0001`); reading needs `read` as usual.
- One query changes documents of one database only (`urdr:TXN0002`, decision U-D3).
- Updates of nodes the query made itself (constructed elements, `copy` results) are checked and then dropped: they change nothing stored.
- XQuery Update 3.0 does not let one expression both return values and update (`XUST0001`), so an updating query returns the empty sequence.
- Index key expressions cannot update (`urdr:INDX0001`), and `EXPLAIN` plans an update without running it.

### Whole documents (decision U-D4)

A query can also create, replace, delete and move whole documents, in the same transaction as its other changes:

| Call | Does |
| --- | --- |
| `put($node, $uri)` | Stores `$node` as the document `$uri`, replacing any document there. An element becomes the document element of a new document. The node is stored as the query's other updates leave it, written out and read back as a file would be. |
| `urdr:delete-document($uri)` | Deletes the document `$uri`. |
| `urdr:rename-document($uri, $to)` | Moves the document `$uri` to `$to`, in its collection or another one of the same database. It keeps its version token and node IDs; its old collection's indexes drop it and its new collection's indexes take it in. |

The prefix `urdr` (namespace `urn:urdr`) is known to every query, like `fn` and `ft`, and a query cannot declare functions in it (`XQST0045`). The functions exist only with the Update feature.

A document is named as `fn:doc` names it (decision `collection-uris`): `database/path`, with or without a leading `/`, or as `urdr:/database/path`. Each is saved after the edits inside documents: renames, then deletions, then `fn:put`.

- A name that is not `database/collection/name` raises `FOUP0002` for `fn:put` and `urdr:RES0003` for the others. A missing document or collection raises `urdr:RES0001`, a rename onto an existing document or a `fn:put` onto a collection `urdr:RES0002`. Nothing changes then.
- One document may be named by only one of these operations in a query (decision U-D6): otherwise `urdr:UPD0001` (`XUDY0031` for two `fn:put`), and nothing changes. Edits inside a document go along with renaming it (the moved document has them) or deleting it.
- A document the query read must still be at that version when it is replaced, deleted or moved (`urdr:TXN0001`, as for edits). A document the query did not read is taken as it is when the query saves.
- They need `write` on every collection they change, including both collections of a move (`urdr:PERM0001`). They may not appear in `copy … modify` (`XUDY0037`).

## Not yet

- The HTTP API and the wire protocol do not report how many documents a query changed, nor map `urdr:TXN0001` to its own status (U-06).
