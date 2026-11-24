# Tutorial: correct the letters with XQuery Update

The [validation tutorial](validation.md) found two faults in the
letters. In `l003.xml` the date is `spring 1821`, which is not a date. In
`l002.xml`, Mr Novak is named without saying who he is. This tutorial
fixes both in the database, without editing and re-importing the files.

**XQuery Update** adds a few expressions to XQuery that change stored
documents: `insert node`, `delete node`, `replace node`,
`replace value of node` and `rename node`. You say what should change,
and the server changes it and keeps the indexes up to date. A
**transaction** groups several changes so that either all of them are
saved or none is.

You need the `edition` database and the schemas from the
[TEI corpus](tei-corpus.md) and [validation](validation.md) tutorials.

## 1. Try a change without saving it

`copy … modify … return` makes a copy of a document, changes the copy
and gives it back. The stored document is not touched, so it is a safe
way to see what a change would do. In TEI, a date that is only known
roughly keeps its words as text, and puts what is known in `@when`:

```
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> copy $l := doc('edition/letters/l003.xml')
   ..> modify replace node $l//correspAction[@type = 'sent']/date
   ..>        with <date when="1821">spring 1821</date>
   ..> return $l//correspAction[@type = 'sent'];
<correspAction xmlns="http://www.tei-c.org/ns/1.0" type="sent">
  <persName ref="#brandt">Anna Brandt</persName>
  <placeName>Brno</placeName>
  <date when="1821">spring 1821</date>
</correspAction>
```

The new `date` is in the TEI namespace because of the
`declare default element namespace` line. Without it, the new element
would have no namespace, and the letter would hold a `date` that no TEI
query finds.

## 2. Save it

Drop the `copy`, and the same change is made to the stored letter:

```
urdr> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> replace node doc('edition/letters/l003.xml')//correspAction[@type = 'sent']/date
   ..>   with <date when="1821">spring 1821</date>;
(1 document changed, saved)
```

The shell says how many documents changed. `\get` shows the whole
letter, with only the date changed:

```
urdr> \get edition letters/l003.xml
<TEI xmlns="http://www.tei-c.org/ns/1.0">
  <teiHeader>
    <fileDesc>
      <titleStmt><title>Letter from Anna Brandt to Josef Holub</title></titleStmt>
      <publicationStmt><p>Sample data for the Urdr guide.</p></publicationStmt>
      <sourceDesc><p>Invented.</p></sourceDesc>
    </fileDesc>
    <profileDesc>
      <correspDesc>
        <correspAction type="sent"><persName ref="#brandt">Anna Brandt</persName><placeName>Brno</placeName><date when="1821">spring 1821</date></correspAction>
        <correspAction type="received"><persName ref="#holub">Josef Holub</persName></correspAction>
      </correspDesc>
    </profileDesc>
  </teiHeader>
  <text>
    <body>
      <p>The new mill wheel turns at last, and the garden is green with your seedlings.</p>
    </body>
  </text>
</TEI>
```

The other forms work the same way:

| Write | To |
| --- | --- |
| `insert node <note/> into $p` | add a child at the end (`as first into`, `before`, `after` place it elsewhere) |
| `insert node attribute ref { '#x' } into $e` | add an attribute |
| `delete node $p` | remove a node |
| `replace node $d with <date/>` | put a new node in place of the old one |
| `replace value of node $d/@when with '1821'` | change only the text of an element or attribute |
| `rename node $e as 'name'` | give an element or attribute a new name |

## 3. Undo with a transaction

`\begin` starts a transaction. Changes inside it are seen by the later
steps of the same transaction, but by nobody else, and `\rollback`
throws them all away. The prompt shows when one is open. Here `*:`
stands in for the namespace declaration, to keep the lines short:

```
urdr> \begin edition
transaction begun on edition
urdr [txn edition]> delete node doc('edition/letters/l002.xml')//*:body/*:p[2];
(1 document changed, in the transaction)
urdr [txn edition]> count(doc('edition/letters/l002.xml')//*:body/*:p);
1
urdr [txn edition]> \rollback
rolled back
urdr> count(doc('edition/letters/l002.xml')//*:body/*:p);
2
```

That is a good way to try a change on the real data and look at the
result before deciding.

## 4. Several changes that belong together

Mr Novak needs a `ref`, and the `ref` needs something to point at: a
list of the people in the edition. Adding one without the other would
leave the data half-fixed, so do both in one transaction. The list goes
in a collection of its own, `people`, which has to exist first:

```sh
urdr shell --ca urdr-data/tls/server.crt -c '\create-collection edition people'
```

Then, in the shell:

```
urdr> \begin edition
transaction begun on edition
urdr [txn edition]> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> insert node attribute ref { '#novak' } into doc('edition/letters/l002.xml')//body//persName[. = 'Mr Novak'];
(1 document changed, in the transaction)
urdr [txn edition]> declare default element namespace 'http://www.tei-c.org/ns/1.0';
   ..> put(<listPerson>
   ..>   <person xml:id="brandt"><persName>Anna Brandt</persName></person>
   ..>   <person xml:id="holub"><persName>Josef Holub</persName></person>
   ..>   <person xml:id="novak"><persName>Novak</persName><occupation>miller</occupation></person>
   ..> </listPerson>, 'edition/people/people.xml');
(1 document changed, in the transaction)
urdr [txn edition]> \commit
committed
```

`put(node, path)` stores a node as a new document, or replaces the
document at that path. Both changes became visible together at
`\commit`.

If a step fails after it has begun to write, for example because the
`people` collection does not exist, the server rolls back the **whole**
transaction, the `ref` included, and says so:
`urdr:RES0001: collection people not found (the transaction was rolled back, as this step had begun to write)`.
Begin again once the cause is fixed. A step that fails before writing
anything, such as one with a typo, leaves the transaction open.

## 5. When two people change the same letter

Two editors work on the same edition. The first opens a transaction and
changes `l001.xml`, but has not committed yet:

```
urdr> \begin edition
transaction begun on edition
urdr [txn edition]> replace value of node doc('edition/letters/l001.xml')//*:correspAction[@type = 'sent']/*:placeName with 'Brünn';
(1 document changed, in the transaction)
```

The second, in another terminal, changes the same letter:

```
urdr> insert node attribute ref { '#olomouc' } into doc('edition/letters/l001.xml')//*:body//*:placeName;
urdr:TXN0001: write conflict: another transaction that has not ended changed the same data; nothing was changed, and the change can be made again once it has ended
```

Nothing is overwritten. The first change to start wins, and the second
is refused and changes nothing. Once the first editor ends their
transaction, here with `\rollback`, the second can run the same query
again:

```
urdr> insert node attribute ref { '#olomouc' } into doc('edition/letters/l001.xml')//*:body//*:placeName;
(1 document changed, saved)
```

A write conflict inside a transaction rolls that whole transaction back,
like the failed step in section 4.

## 6. Check the corpus again

Run the report from the
[validation tutorial](validation.md#5-one-report-for-the-whole-corpus)
once more:

```
urdr> declare namespace svrl = 'http://purl.oclc.org/dsdl/svrl';
   ..> let $rng := doc('edition/schemas/letters.rng')
   ..> let $sch := doc('edition/schemas/letters.sch')
   ..> for $d in collection('edition/letters')
   ..> let $name := substring-after(document-uri($d), 'letters/')
   ..> return (
   ..>   validate:rng-report($d, $rng)//validate:error ! ($name || '  RELAX NG    ' || .),
   ..>   validate:schematron-report($d, $sch)//svrl:failed-assert ! ($name || '  Schematron  ' || normalize-space(svrl:text))
   ..> );
```

It answers nothing: the corpus is clean.

## Things to know

- All the changes of one query, or one transaction, must be in one
  database (`urdr:TXN0002` otherwise). They may read others.
- Changing a document needs `write` on its collection.
- A transaction that has no step for five minutes is rolled back, and
  closing the shell rolls back one that is open.
- Over HTTP, the same transactions use the `Urdr-Transaction` header,
  and Studio has **Begin transaction** in the **…** menu of every query tab.

[Changing documents](../updates.md) is the reference, with the HTTP,
TypeScript and Rust forms.

## Next

- [Turn the corrected letters into web pages](xslt.md).
- [Keep your working files in a Studio project](studio-projects.md).
