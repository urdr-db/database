# Tutorial: search the text of a corpus

A **full-text search** finds words inside running text, the way a search
engine does. It ignores case and accents, and ranks the best matches
first. That is different from a comparison such as `[. = 'river']`,
which only matches an element whose whole value is exactly `river`. This
tutorial searches the letters of the
[TEI corpus tutorial](tei-corpus.md), then adds an index so the same
searches stay fast on a large corpus.

If you have used **eXist-db**, read the
[section for eXist users](#coming-from-exist-db) at the end first: the
ideas are the same, but the function names and the query syntax differ.

Every query here starts with
`declare default element namespace 'http://www.tei-c.org/ns/1.0';` so that
`p` means TEI's `p`. The tutorial on [loading the corpus](tei-corpus.md#3-the-namespace-trap)
explains why.

## 1. Search and rank

`ft:search(nodes, query)` gives back the nodes that contain the words,
best match first. `ft:score` says how good each match was:

```
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> for $hit in ft:search(collection('edition/letters')//p, 'river')
   ..> return round(ft:score($hit), 3) || '  ' || document-uri(root($hit));
1.2  /edition/letters/l002.xml
0.888  /edition/letters/l001.xml
```

Both letters mention the river once, but the paragraph in `l002.xml` is
shorter, so the word weighs more there. That is **BM25**, the ranking most
search engines use. A word counts for more when it appears more often,
when the text around it is short, and when few other paragraphs contain
it.

The first argument decides **what counts as one result**. Here it is each
`p`, so a hit is a paragraph. Search `//body` instead, and each letter's
whole body is one result.

## 2. Show the words in context

`ft:snippet` cuts out about 160 bytes around the first match and marks
every matching word, ready to show in a list of results:

```
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> for $hit in ft:search(collection('edition/letters')//p, 'mill*')
   ..> return ft:snippet($hit, 'mill*');
<snippet>My regards to Mr Novak at the <mark>mill</mark>.</snippet>
<snippet>The new <mark>mill</mark> wheel turns at last, and the garden is green with your seedlings.</snippet>
<snippet>Dear friend, the river has frozen again and the <mark>mill</mark> stands still. I send you the seeds of the botanical garden as promised.</snippet>
```

`mill*` is a **prefix** search: it finds every word starting with `mill`.

Look at the last snippet. The source has
`<choice><abbr>bot.</abbr><expan>botanical</expan></choice>`, and the
snippet reads `botanical`. For TEI's `choice`, Urdr reads the expanded or
corrected reading, so a search for `botanical` finds this letter. The
[full-text page](../full-text.md#tei-choice-readings) says which reading
is used and how to change that.

## 3. The search language

The second argument is written like text in a search box:

```
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> ft:search(collection('edition/letters')//p, '"mill wheel"') ! document-uri(root(.));
/edition/letters/l003.xml
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> ft:search(collection('edition/letters')//p, 'river NOT flooded') ! document-uri(root(.));
/edition/letters/l001.xml
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> ft:search(collection('edition/letters')//p, 'harvest OR seedlings', map { 'limit': 2 }) ! document-uri(root(.));
/edition/letters/l001.xml
/edition/letters/l003.xml
```

| Write | To find |
| --- | --- |
| `river` | the word, in any case, with or without accents |
| `"mill wheel"` | the words next to each other, in this order |
| `mill*` | words starting with `mill` |
| `river mill` | paragraphs with both words (the same as `river AND mill`) |
| `harvest OR seedlings` | either word |
| `river NOT flooded` | the first word without the second |
| `(harvest OR seeds) river` | brackets to group |

`AND`, `OR` and `NOT` must be in capitals. `map { 'limit': 2 }` keeps
only the best two results, which is how you show the first page of
results. A search text Urdr cannot read, such as a `"` without its
partner, fails with `urdr:FTQY0001` and says what is wrong.

## 4. Searching for what a user typed

When the search words come from a person, for example from a search box
on a web site, pass them as an **external variable**. Never paste them
into the query text: a stray quote in the input would then change the
query itself. Over HTTP:

```sh
curl --cacert urdr-data/tls/server.crt -u "admin:$URDR_PASSWORD" \
  -H 'Content-Type: application/json' \
  -d '{"query": "declare default element namespace \"http://www.tei-c.org/ns/1.0\"; declare variable $q external; ft:search(collection(\"edition/letters\")//p, $q) ! document-uri(root(.))",
       "variables": {"q": "seed*"}}' \
  https://localhost:7878/v1/query
```

```json
["\/edition\/letters\/l002.xml","\/edition\/letters\/l003.xml","\/edition\/letters\/l001.xml"]
```

## 5. Make it fast with an index

Everything above works without any setup. Urdr reads each paragraph and
searches it on the spot. That is fine for three letters, but for
thousands of documents you want a **full-text index**. Like the index at
the back of a book, it lists, for every word, where it occurs, so a
search reads only the paragraphs that match.

An index belongs to a collection and names its **units**, the elements
that are search results. The shell cannot declare one yet, so this
example uses the TypeScript client (`npm install @urdr/client`). Save it
as `make-index.mjs` next to `urdr-data` and run it with
`node make-index.mjs`:

```js
import { readFileSync } from "node:fs";
import { connect } from "@urdr/client";

const db = await connect({
  host: "localhost",
  username: "admin",
  password: process.env.URDR_PASSWORD,
  ca: readFileSync("urdr-data/tls/server.crt", "utf8"),
});
await db.createFullTextIndex("edition", "letters", "text", {
  units: ["//Q{http://www.tei-c.org/ns/1.0}p"],
  language: "en",
});
db.close();
```

Note the unit `//Q{http://www.tei-c.org/ns/1.0}p`. An index definition
has no namespace declarations, so a TEI element is written with its
namespace in braces. A plain `//p` would mean `p` in no namespace, and
the index would cover nothing in a TEI corpus. `*:p` matches `p` in any
namespace, but a search written as TEI's `p` will not use such an index.
Use the braces form.

`\indexes` shows the index, and `\explain` shows whether a search uses
it. Look for `FullTextScan` in the plan:

```
urdr> \indexes edition letters
letters: value index on
  full-text text: //Q{http://www.tei-c.org/ns/1.0}p; language en
urdr> \explain declare default element namespace "http://www.tei-c.org/ns/1.0"; ft:search(collection("edition/letters")//p, "river")
Program (0 functions)
  FullTextScan #0 fulltext-index text //Q{http://www.tei-c.org/ns/1.0}p
    From
      Call fn:collection#1
        Literal xs:string "edition/letters"
    Query
      Literal xs:string "river"
```

The answers are the same with or without the index. Only the speed
changes. For the index to be used, three things must hold:

- **Search the units from `collection(...)` or `doc(...)`**, as
  `ft:search(collection('edition/letters')//p, ...)`. A filter such as
  `//p[ft:search(., 'river')]` gives the same answer but checks each
  paragraph one by one.
- **The collection has no sub-collections.** A search of a collection
  that has sub-collections reads the documents directly, without an
  index. So keep a corpus you search as a whole in one collection, or
  search each sub-collection on its own.
- **The search text is a string or an external variable**, not something
  computed inside the query.

`language: "en"` sets the language of text without an `xml:lang`. It
decides which common words are left out and, for Latin, spelling rules.
The [full-text page](../full-text.md#options-of-a-full-text-index) lists
every option: which elements to skip (notes, apparatus), which count as
part of the surrounding word, and more.

## Coming from eXist-db

eXist-db searches with Lucene. Urdr has its own full-text engine, so the
calls and the query syntax are different:

| eXist-db | Urdr |
| --- | --- |
| `ft:query($nodes, $query)` | `ft:search($nodes, $query)`; `ft:query` does not exist and gives `err:XPST0017` |
| `//p[ft:query(., 'river')]` | `ft:search(collection(...)//p, 'river')`; the filter form works but does not use the index |
| `ft:score($hit)` | `ft:score($hit)` |
| `kwic:summarize($hit, ...)` | `ft:snippet($hit, $query)` |
| Lucene query syntax: `river AND mill`, `mill*`, `"mill wheel"` | The same forms work: `river mill` or `river AND mill`, `mill*`, `"mill wheel"` |
| `river~` (fuzzy), `"river mill"~5` (proximity), `boost^2` | Not supported |
| XML queries: `<query><wildcard>mill*</wildcard></query>`, `<near slope="10">` | Not supported. Pass a string. |
| `collection.xconf` with `<lucene><text qname="tei:p"/></lucene>` | `createFullTextIndex(db, collection, name, { units: ["//Q{http://www.tei-c.org/ns/1.0}p"] })` |
| Analyzers configured per index | `language` per index, and `xml:lang` in the text |

A word of warning about XML queries: passing one does **not** fail.
`ft:search` reads the element's text as a plain search string, so
`<query><wildcard>mill*</wildcard></query>` happens to work as `mill*`.
But `<near slope="10">river mill</near>` becomes `river mill`, meaning
both words anywhere in the paragraph, not within ten words of each
other. Rewrite such queries as strings so they mean what they say.

## Next

- [Check the corpus](validation.md) against RELAX NG and Schematron.
- [Full-text search](../full-text.md), the reference for indexes and
  their options.
