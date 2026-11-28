# Urdr's own functions

XQuery comes with a large standard library of functions: `count`,
`string-join`, `format-date`, `parse-json` and some two hundred more.
They behave in Urdr as the W3C describes them in
[XPath and XQuery Functions and Operators 3.1](https://www.w3.org/TR/xpath-functions-31/).
`format-dateTime` and its date and time variants know every time zone by
its IANA name in their `$place` argument, such as `'Europe/Prague'` or
`'America/New_York'`, with its daylight-saving history; the time zone
list is built into Urdr, so the answer does not depend on the machine.

Urdr adds a few functions of its own, for things the standard does not
cover: searching text, checking documents against RELAX NG and
Schematron, and deleting or moving stored documents. Each group has its
own **namespace**, a name that keeps it apart from the standard
functions, much like a surname keeps two people called Ada apart. The
prefixes below are already declared in every query, so you can write
`ft:search(...)` without a `declare namespace` line.

| Prefix | Namespace | For |
| --- | --- | --- |
| `ft` | `urn:urdr:ft` | Full-text search |
| `validate` | `urn:urdr:validate` | RELAX NG and Schematron checks |
| `xpath` | `urn:urdr:xpath` | Running XPath given as a string |
| `urdr` | `urn:urdr` | Unparsed entities of a document; deleting and renaming documents in update queries |
| `file` | `http://expath.org/ns/file` | Reading files and listing folders the server opens: the [EXPath File Module](https://expath.org/spec/file/4.0) |

## Full-text search (`ft:`)

How searching works, and how to set up an index for it:
[Full-text search](full-text.md).

| Function | What it gives |
| --- | --- |
| `ft:search($nodes, $query)` | The nodes among `$nodes` that match the search `$query`, best match first. |
| `ft:search($nodes, $query, map { 'limit': 20 })` | The same, only the best 20. |
| `ft:score($node)` | How well the node matched the last search that found it, as a number; `0` if none did. |
| `ft:snippet($node, $query)` | A `<snippet>` element with about 160 bytes of the node's text around the first match, each matching word in `<mark>`. |
| `ft:snippet($node, $query, map { 'width': 300 })` | The same, about 300 bytes. |
| `ft:locate($node, $query)` | A `<location>` element for each matching word of the node, in text order, with its `page`, `column`, `line` and `word` number ([where a hit is](full-text.md#where-a-hit-is-folio-column-and-line)). |

The options map of `ft:search` takes:

| Option | Default | What it does |
| --- | --- | --- |
| `limit` | all hits | Keep only the best so many. |
| `boost` | none | A map from element names to factors (0 or more) that multiply their units' scores, such as `map { 'term': 3 }`. |
| `lemma` | `false()` | Search each word by its dictionary form in Czech and Latin text ([lemmas](full-text.md#lemmas)). |
| `language` | the index's default language, else none | Language of text without `xml:lang`, such as `'cs'` or `'la'`. |

`ft:snippet` and `ft:locate` take `lemma` and `language` too, so they mark
the same words the search found. A `<snippet>` also carries `page`,
`column` and `line` attributes when the text marks them.

```xquery
for $hit in ft:search(collection('library')//blurb, 'whale OR love', map { 'limit': 10 })
return <hit score="{ ft:score($hit) }">{ ft:snippet($hit, 'whale OR love') }</hit>
```

A search text that is not valid, such as a `"` without its partner,
answers `urdr:FTQY0001`.

## Schema checks (`validate:`)

What each schema language is for, and examples:
[Checking documents against a schema](validation.md#relax-ng-and-schematron-in-queries).

| Function | What it gives |
| --- | --- |
| `validate:rng($doc, $schema)` | `true` if `$doc` is valid against the RELAX NG schema, else `false`. |
| `validate:rng($doc, $schema, map { 'syntax': 'compact' })` | The same, with `$schema` a string in RELAX NG compact syntax. |
| `validate:rng-report($doc, $schema)` | A `validate:report` element listing every problem with its path. Takes the same options. |
| `validate:schematron($doc, $schema)` | `true` if no Schematron rule fails, else `false`. Warnings and notes do not count. |
| `validate:schematron($doc, $schema, map { 'phase': 'ID' })` | The same, for one phase of the schema. |
| `validate:schematron-report($doc, $schema)` | The SVRL report, Schematron's standard report. Takes the same options. |

## Evaluating XPath from a string (`xpath:`)

`xpath:evaluate` runs an XPath expression that is only known when the
query runs, for example one stored in a document.

| Function | What it does |
| --- | --- |
| `xpath:evaluate($expression)` | Runs the XPath 3.1 expression in the string `$expression`, with no context item. |
| `xpath:evaluate($expression, $options)` | The same, with the options below. |

The options are a map:

| Option | Gives |
| --- | --- |
| `'context-item'` | The item `.` stands for. |
| `'variables'` | Variables, as `map { xs:QName('max'): 10 }`, read as `$max`. |
| `'namespaces'` | Prefixes, as `map { 'tei': 'http://www.tei-c.org/ns/1.0' }`. The entry `''` sets the namespace of unprefixed element names. |
| `'base-uri'` | The base URI that relative URIs resolve against. |
| `'default-collation'` | The collation for comparing strings. |
| `'functions'` | Your own functions the expression may call by name, such as `(local:price#1, local:price#2)`. |
| `'schema-aware'` | `true()` lets the expression use the types of the schemas your query imports. Without it they are unknown to it. |
| `'function-lookup'` | A function of a name and an arity, such as `function($name as xs:QName, $arity as xs:integer) as function(*)? { … }`. When `fn:function-lookup` in the expression finds no function of its own, it asks this one and returns what it gives. |

For example,
`xpath:evaluate('count(entry[@lang = $l])', map { 'context-item': $dict, 'variables': map { xs:QName('l'): 'cs' } })`
counts the Czech entries of `$dict`. The expression runs with the query's
own permissions and limits. A mistake in it fails with its own error
code, such as `err:XPST0003` for a syntax error.

## Unparsed entities (`urdr:`)

A DTD can declare an **unparsed entity**, a name for a file that is not
XML, such as an image: `<!ENTITY logo SYSTEM "logo.gif" NDATA gif>`. An
attribute then names the entity, as in `<figure src="logo"/>`. These
functions find the file for such a name.

| Function | What it gives |
| --- | --- |
| `urdr:unparsed-entity-uri($name, $node)` | The location of the entity `$name` of the document `$node` is in, as an absolute URI, such as `http://example.com/docs/logo.gif`. |
| `urdr:unparsed-entity-public-id($name, $node)` | The entity's public identifier, if it has one. |

Both give an empty string when there is no such entity. They work on
documents read with `fn:doc` or `fn:parse-xml`; documents stored in a
database keep no DTD, so for them the answer is always empty. For
example, `$doc//figure ! urdr:unparsed-entity-uri(@src, .)` lists the
files a document's figures show.

## Matches of zero length (`urdr:analyze-string`)

`fn:analyze-string` refuses a regular expression that can match an empty
string, such as `^\s*$` for an empty line (`err:FORX0003`), as XPath 3.1
asks. `urdr:analyze-string($input, $regex, $flags)` takes the same
arguments and gives the same `fn:analyze-string-result` element, but
allows such matches, as XPath 4.0 and XSLT 3.0 do: each is an empty
`fn:match` element. A zero-length match right where the previous match
ended is not reported. For example,
`urdr:analyze-string("a\n\nb", "^$", "m")` has a non-match `a\n`, an
empty match and a non-match `\nb`. XSLT's `xsl:analyze-string` runs on it.

## Validating as XSLT does (`urdr:validate`)

`urdr:validate($node, $mode)` returns a copy of a document, element or
attribute node, validated against the in-scope schema definitions the way
XSLT validates the nodes its instructions build. `$mode` is `strict`,
`lax`, or a type as an EQName such as `Q{http://www.w3.org/2001/XMLSchema}date`.
Unlike the `validate { }` expression it takes an attribute on its own,
and an element's IDs and IDREFs are not checked against each other (a
document's are). `urdr:validate(attribute code { '7' }, 'Q{http://www.w3.org/2001/XMLSchema}integer')`
gives an attribute whose typed value is the integer 7. An invalid node is
`XQDY0027`, `strict` on an element without a declaration `XQDY0084`
(unless it has an `xsi:type`, which it is then validated against).
The type `Q{http://www.w3.org/2001/XMLSchema}untypedAtomic`, which no
schema has, gives a node that is valid as an `xs:string` and annotated
`xs:untypedAtomic`. XSLT's `validation` and `type` attributes run on it.

## Accumulators for XSLT (`urdr:use-accumulators`)

XSLT's `accumulator-before` and `accumulator-after` run on two functions
that say which accumulators apply to a tree (XSLT 3.0, section 18.2.2).
Accumulators are named as EQNames, `Q{uri}local`.

| Function | What it does |
| --- | --- |
| `urdr:use-accumulators($items, $names)` | Returns `$items`, after making only the accumulators in `$names` apply to the trees of its nodes. |
| `urdr:accumulator-applicable($node, $name)` | Whether the accumulator `$name` applies to the tree of `$node`. It is true for a tree that `urdr:use-accumulators` never named. |
| `urdr:copy-accumulators($copies, $originals)` | Returns `$copies`, after recording each node in it as a copy of the node at the same position in `$originals`, so that it keeps that node's accumulator values. |
| `urdr:accumulator-original($node)` | The node whose accumulator values `$node` has: the node at the same place in the original, for a node inside a recorded copy, and otherwise `$node`. |

The marks last for one query or transformation.

## Circularities (`urdr:guard`)

`urdr:guard($key, $code, $f)` returns `$f()`, the result of a function
of no arguments. If a call with the same `$key` is being evaluated
already, it raises the error `$code` in the `err` namespace instead, so a
circularity is an error rather than recursion that runs out of stack.
XSLT uses it for `XTDE3400`, an accumulator rule that needs its own
accumulator's value at the node it is computing (the key names the
accumulator, the node and the phase), and `XTDE0640`, a key whose pattern
or values need the key itself.

```xquery
declare function local:f($n) {
  urdr:guard('f', 'XTDE0640', function() { if ($n gt 0) then local:f($n - 1) else 0 })
};
local:f(1)   (: raises err:XTDE0640 :)
```

## Attributes in element content, as XSLT has them (`urdr:attributes-first`)

`urdr:attributes-first($content)` returns `$content` under XSLT's rules
for the attributes an element's content adds (XSLT 3.0, section 11.1.3).
Among the attribute and namespace nodes at the start, an attribute
replaces an earlier one of the same name. An attribute after any other
item raises `err:XTDE0410`. Everything else comes back as it is. XQuery's
own constructors differ: two attributes of one name are `XQDY0025` there.
XSLT's literal result elements, `xsl:element` and `xsl:copy` run on it.

Where the call is the content of an element constructor, as XSLT writes
it, the content is not computed whole and handed to the function: its
nodes are built straight into the element and the same rules are applied
as the items come ([evaluation](../query/evaluation.md#node-constructors)).
The element is the same. Only when the content has two errors may the
other one be reported, the one whose item comes first.

```xquery
<e>{ urdr:attributes-first((attribute a { 1 }, attribute b { 2 }, attribute a { 3 }, 'x')) }</e>
(: <e b="2" a="3">x</e> :)
```

## Result documents that outlive a caught error (`urdr:result-document`)

`urdr:result-document($uri, $result)` returns `$result`, one item, after
noting for the rest of the query or transformation that the result
document `$uri` is finished. A second call with the same `$uri` raises
`err:XTDE1490` where it stands. `urdr:result-documents()` returns every
`$result` noted so far, in the order of the calls.

The note is kept beside the values, not in them. When `catch` takes an
error, everything its `try` had evaluated is gone, but what was noted
stays:

```xquery
(try { (urdr:result-document('a.xml', <a/>), error()) } catch * { 'caught' },
 urdr:result-documents())
(: "caught", <a/> :)
```

XSLT's `xsl:result-document` runs on it, so that a result document
finished inside `xsl:try` stays when a later error is caught, and a
second one with the same URI fails where its instruction is (decision
`result-documents-in-try`).

## An element's namespaces as declared (`urdr:in-scope-namespaces`)

`urdr:in-scope-namespaces($element)` returns a namespace node for each
namespace in scope for `$element`, other than `xml`: the element's own
declarations first, in the order they are written, then those of its
ancestors that still hold. These are the nodes of XPath's namespace axis,
which XQuery does not have and which lists them by prefix instead. Put in
the content of a constructor, they make the new element declare the
namespaces the original does, in the same order. XSLT's `xsl:copy` runs
on it. The argument must be one element.

```xquery
let $e := <r xmlns:z="urn:z" xmlns:b="urn:b"/>
return urdr:in-scope-namespaces($e) ! name()   (: "z", "b" :)
```

## XML as far as the first start tag (`urdr:xml-starts`)

`urdr:xml-starts($text)` is true when `$text` is well-formed XML as far
as the start tag of its outermost element. What follows that tag is not
read, so a text that goes wrong later still gives true. The empty
sequence gives false. XSLT's `fn:stream-available` runs on it.

```xquery
urdr:xml-starts('<a><b></a>')    (: true :)
urdr:xml-starts('not XML')       (: false :)
```

## Numbers as `xsl:number` writes them (`urdr:format-numbers`)

`urdr:format-numbers($numbers, $format, $lang, $ordinal,
$grouping-separator, $grouping-size)` writes a sequence of integers the
way XSLT's `xsl:number` does, and `xsl:number` runs on it. The last five
arguments are the values of the attributes of the same names, as strings;
the empty sequence or `""` stands for an attribute that is not there.

- `$format` is read as format tokens (runs of letters and digits, each
  as in `fn:format-integer`: `1`, `001`, `a`, `I`, `w`) with punctuation
  around them. The first number takes the first token, the second the
  next, and the last token serves any numbers left. The punctuation
  before a token separates its number from the one before; `.` is used
  when the format has none.
- What stands before the first token and after the last is written
  before and after the numbers. A format with no token writes the
  numbers as `1` does, with the whole format on both sides.
- With `$grouping-separator` and `$grouping-size`, a token of decimal
  digits groups its digits.
- `$ordinal` is `yes` for ordinal numbers, or names a variant of them;
  `$lang` is the language of numbers written as words.

```xquery
urdr:format-numbers((2, 3, 1), 'A.1-i)', (), '', (), ())   (: "B.3-i)" :)
urdr:format-numbers(1234567, '1', (), '', ',', '3')         (: "1,234,567" :)
```

A `$lang` that is not a language code is the error `XTDE0030`, and a
`$grouping-size` that is not an integer is `FORG0001`.

## Content as one string, as XSLT makes it (`urdr:simple-content`)

`urdr:simple-content($items, $separator)` gives the string XSLT makes of
the content of an attribute, text node, comment or processing
instruction, and `xsl:value-of` and `xsl:attribute` run on it.

- Text nodes with no characters are dropped.
- Text nodes that then follow one another count as one value.
- Every other item is atomized, and each value becomes its string.
- The strings are joined with `$separator` between them.

```xquery
urdr:simple-content((1, 2, 'a'), ' ')                         (: "1 2 a" :)
urdr:simple-content((text { 'a' }, text { 'b' }, 1), '-')     (: "ab-1" :)
```

A function item or a map among the items is the error `FOTY0013`.

## Groups by key (`urdr:group-by`, `urdr:group-adjacent`)

`xsl:for-each-group` finds its groups with these two functions when it
compares keys by codepoints (no `collation`). Both take the items to
group and, for each item, its grouping keys: one array holding them, or
one atomic value for an item with that key alone. Both give one array
for each group, in the order of the groups' first items:

- the first member is the group's key, that of its first item;
- the second member is the group's items, in their order.

`urdr:group-by($items, $keys)` puts an item in the group of each of its
keys (once, if it has a key twice). Keys are equal as `fn:distinct-values`
has them: numbers by value whatever their type, `NaN` equal to `NaN`, an
untyped value as a string.

`urdr:group-adjacent($items, $keys)` puts items that follow one another
in one group while their keys are `fn:deep-equal`. A key may be several
values, which are compared as a whole.

```xquery
urdr:group-by(1 to 6, (1 to 6) ! [. mod 3])
(: [1, (1, 4)], [2, (2, 5)], [0, (3, 6)] :)

urdr:group-adjacent(('a', 'b', 'c', 'd'), (['x'], ['x'], ['y'], ['x']))
(: ['x', ('a', 'b')], ['y', 'c'], ['x', 'd'] :)

urdr:group-by(1 to 6, (1 to 6) ! (. mod 3))
(: the same groups as the first call: each key is one atomic value :)
```

A different number of items and of arrays or atomic values is the error
`XPTY0004`, and so is a node, a map or a function item in place of one;
a function item or a map among the keys in an array is `FOTY0013`.

## Text written without escaping (`urdr:unescaped-text`)

`urdr:unescaped-text($text)` makes a text node that the serializer
writes exactly as it is, without turning `<` into `&lt;` or `&` into
`&amp;`. It is what XSLT's `disable-output-escaping="yes"` runs on
([Running XSLT stylesheets](xslt.md#writing-text-as-it-is-disable-output-escaping)).
The empty sequence gives the empty sequence. Element and document
constructors keep the mark when they copy the node, so it reaches the
output:

```xquery
<p>{ urdr:unescaped-text('<b>bold</b>') }</p>
```

writes `<p><b>bold</b></p>`. The result is only well-formed if the
text is.

## Deleting and moving documents (`urdr:`)

These change the database, so they may only be used in an update query,
like `insert node` or `fn:put`:
[Changing documents](updates.md).

| Function | What it does |
| --- | --- |
| `urdr:delete-document($uri)` | Deletes the stored document at `$uri`, such as `'/library/books/old.xml'`. |
| `urdr:rename-document($from, $to)` | Moves a document to another name or collection of the same database. It keeps its indexes. |

The standard `fn:put($node, $uri)` stores a new document, or replaces
one. One query may do only one of these three things to each document,
or it fails with `urdr:UPD0001`.

## Files and folders (`file:`)

The EXPath File Module, as BaseX and eXist-db ship it, reads files and
lists folders, but only in folders the server opens, and only for users
with the `files` grant ([Reading files with
`file:`](security.md#reading-files-with-file)). Paths are native
(`/srv/tei/a.xml`, `C:\tei\a.xml`) or `file:` URIs, and must be
absolute.

| Function | Gives |
| --- | --- |
| `file:exists($path)`, `file:is-dir($path)`, `file:is-file($path)` | Whether something, a folder or a plain file is there. |
| `file:size($path)`, `file:last-modified($path)` | Its size in bytes (0 for a folder), and when it last changed, in UTC. |
| `file:list($dir)`, `file:list($dir, true())`, `file:list($dir, true(), '*.xml')` | The names in a folder, sorted; with `true()` also those in its sub-folders, as relative paths; with a pattern only names that match it (`*` any characters, `?` one). A folder's name ends with the separator. |
| `file:children($dir)`, `file:descendants($dir)` | The same as full paths, one level or all of them. |
| `file:read-text($file)`, `file:read-text($file, 'ISO-8859-1')`, `file:read-text($file, 'UTF-8', true())` | The text of a file, in UTF-8 or the encoding named; with `true()`, bytes that do not decode become `�` instead of an error. |
| `file:read-text-lines($file, ...)` | The same, one string per line. |
| `file:read-binary($file)`, `file:read-binary($file, $offset, $length)` | The bytes, as `xs:base64Binary`, or a part of them. |
| `file:path-to-native($path)` | The path of something that exists, with `.` and `..` taken out. |
| `file:name($path)`, `file:parent($path)`, `file:resolve-path($path, $base)`, `file:path-to-uri($path)`, `file:is-absolute($path)` | Work on the text of a path, touch no file and need no grant. |
| `file:dir-separator()`, `file:path-separator()`, `file:line-separator()`, `file:base-dir()` | The server's separators, and the folder of the query's base URI when that is a `file:` URI. |

Errors have the module's own codes, which `try`/`catch` can catch by name:
`file:not-found`, `file:is-dir`, `file:no-dir`, `file:is-relative`,
`file:unknown-encoding`, `file:out-of-range`, and `file:io-error` for a
path outside the opened folders or without the grant.

In folders the server opens for writing (`--allow-folder-write`; see
[Writing files with `file:`](security.md#writing-files-with-file)),
these change files at once, as the query runs, and return nothing:

| Function | Does |
| --- | --- |
| `file:write($file, $items)`, `file:write($file, $items, map { 'method': 'json' })` | Writes `$items` serialized, as `fn:serialize` does, replacing the file. |
| `file:write-text($file, $text, $encoding?)`, `file:write-text-lines($file, $lines, $encoding?)` | Writes text, or lines each ended by the server's line separator. |
| `file:write-binary($file, $bytes)` | Writes an `xs:base64Binary` or `xs:hexBinary`. |
| `file:append`, `file:append-text`, `file:append-text-lines`, `file:append-binary` | The same, after what the file holds. |
| `file:create-dir($dir)` | Creates the folder and any missing folders above it. |
| `file:copy($from, $to)`, `file:move($from, $to)` | Copies or moves a file or folder; into `$to` if that is a folder. |
| `file:delete($path)`, `file:delete($path, true())` | Deletes a file or an empty folder; with `true()` a folder with everything in it. |

Further errors: `file:exists` when a file is in the way of a new folder.
`file:current-dir`, `file:temp-dir` and the temporary-file functions
are left out, since the server's own folders are none of a query's
business, and `file:write-binary` takes no offset yet.

## See also

- [Error codes](errors.md), for what each error means.
- [`docs/query/full-text.md`](../query/full-text.md) and
  [`docs/query/validation.md`](../query/validation.md), the exact
  signatures and types.
