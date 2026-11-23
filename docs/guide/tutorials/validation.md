# Tutorial: check a corpus with RELAX NG and Schematron

A query over messy data gives odd answers. In the
[TEI corpus tutorial](tei-corpus.md), counting letters per year gave a
year called `spri`, because one letter is dated `spring 1821`. This
tutorial writes two small schemas that catch such faults, and a query
that checks the whole corpus with both and lists every problem.

Two schema languages work together here:

- **RELAX NG** says what a document may contain: which elements, in
  which order, and what their values look like. Here it says that a
  `date` must have a real date in `@when`.
- **Schematron** adds rules a grammar cannot easily say, written as
  XPath tests with a message for each. Here it says that a person
  named in a letter's text must point to an entry in a list of people.

TEI projects usually check against `tei_all.rng` or their own ODD
customisation. Those are large. The two schemas here are small on
purpose, so that each line is easy to follow, but the queries are the
same for a full TEI schema.

You need the `edition` database from the
[TEI corpus tutorial](tei-corpus.md).

## 1. Write the schemas

Paste this into the terminal, in the folder that holds `urdr-data`:

```sh
mkdir -p schemas
cat > schemas/letters.rng <<'XML'
<grammar xmlns="http://relaxng.org/ns/structure/1.0"
         ns="http://www.tei-c.org/ns/1.0"
         datatypeLibrary="http://www.w3.org/2001/XMLSchema-datatypes">
  <start>
    <ref name="any-element"/>
  </start>
  <!-- Any element with any attributes, except date -->
  <define name="any-element">
    <element>
      <anyName><except><name>date</name></except></anyName>
      <zeroOrMore><attribute><anyName/></attribute></zeroOrMore>
      <zeroOrMore>
        <choice><ref name="any-element"/><ref name="date"/><text/></choice>
      </zeroOrMore>
    </element>
  </define>
  <!-- A date's @when must be a real date, a year and month, or a year -->
  <define name="date">
    <element name="date">
      <attribute name="when">
        <choice><data type="date"/><data type="gYearMonth"/><data type="gYear"/></choice>
      </attribute>
      <text/>
    </element>
  </define>
</grammar>
XML
cat > schemas/letters.sch <<'XML'
<schema xmlns="http://purl.oclc.org/dsdl/schematron" queryBinding="xslt2">
  <ns prefix="tei" uri="http://www.tei-c.org/ns/1.0"/>
  <pattern>
    <rule context="tei:body//tei:persName">
      <assert id="person-ref" test="@ref">Say who "<value-of select="normalize-space(.)"/>" is: add a ref to the list of people.</assert>
    </rule>
    <rule context="tei:correspAction[@type = 'sent']">
      <assert id="sent-date" test="tei:date">A sent letter needs a date.</assert>
    </rule>
  </pattern>
</schema>
XML
```

The RELAX NG grammar accepts any element, except that a `date` must
carry a `when` that is a date (`1820-03-14`), a month (`1820-03`) or a
year (`1820`), the same forms TEI allows. Inside, a `date` may hold
text, such as the date as the letter writes it. `ns` on the `grammar` puts
every name in the TEI namespace.

The Schematron schema has two rules. A `rule` picks elements with its
`context`, and each `assert` inside it is a test that must be true. When
it is false, the message is reported. `<value-of>` puts the element's
own text into the message. The `ns` line declares the `tei` prefix the
tests use.

## 2. Store them

Keep the schemas in their own collection, `schemas`, next to `letters`.
That keeps the `letters` collection free of sub-collections, which
matters for [full-text search](full-text-search.md#5-make-it-fast-with-an-index).
`urdr import` stores schemas too (a folder of them with `urdr import
./schemas edition schemas`); here each one is stored with `\store`:

```sh
urdr shell --ca urdr-data/tls/server.crt -c '\create-collection edition schemas'
urdr shell --ca urdr-data/tls/server.crt -c '\store edition schemas/letters.rng schemas/letters.rng'
urdr shell --ca urdr-data/tls/server.crt -c '\store edition schemas/letters.sch schemas/letters.sch'
```

## 3. Check one letter against RELAX NG

`validate:rng(document, schema)` answers `true` or `false`.
`validate:rng-report` says why:

```
urdr> validate:rng-report(doc('edition/letters/l003.xml'), doc('edition/schemas/letters.rng'));
<validate:report xmlns:validate="urn:urdr:validate" valid="false">
  <validate:error path="/TEI/teiHeader[1]/profileDesc[1]/correspDesc[1]/correspAction[1]/date[1]/@when">the value 'spring 1821' of attribute 'when' is not valid</validate:error>
</validate:report>
```

The `path` leads to the attribute. `[1]` means "the first one", so
`correspAction[1]` is the first `correspAction`, the sent one. The
prefix `validate` needs no declaration.

A letter that passes gives an empty report:

```
urdr> validate:rng-report(doc('edition/letters/l001.xml'), doc('edition/schemas/letters.rng'));
<validate:report xmlns:validate="urn:urdr:validate" valid="true"/>
```

To find the letters that fail, loop over the collection:

```
urdr> let $rng := doc('edition/schemas/letters.rng')
   ..> for $d in collection('edition/letters')
   ..> where not(validate:rng($d, $rng))
   ..> return document-uri($d);
/edition/letters/l003.xml
```

## 4. Check the rules with Schematron

`validate:schematron` and `validate:schematron-report` work the same way.
The report is **SVRL**, Schematron's standard report format. It lists
each rule that fired and each test that failed:

```
urdr> validate:schematron-report(doc('edition/letters/l002.xml'), doc('edition/schemas/letters.sch'));
<svrl:schematron-output xmlns:svrl="http://purl.oclc.org/dsdl/svrl" phase="#ALL">
  <svrl:ns-prefix-in-attribute-values prefix="tei" uri="http://www.tei-c.org/ns/1.0"/>
  <svrl:active-pattern/>
  <svrl:fired-rule context="tei:correspAction[@type = 'sent']"/>
  <svrl:fired-rule context="tei:body//tei:persName"/>
  <svrl:failed-assert test="@ref" location="/Q{http://www.tei-c.org/ns/1.0}TEI[1]/Q{http://www.tei-c.org/ns/1.0}text[1]/Q{http://www.tei-c.org/ns/1.0}body[1]/Q{http://www.tei-c.org/ns/1.0}p[2]/Q{http://www.tei-c.org/ns/1.0}persName[1]" id="person-ref">
    <svrl:text>Say who "Mr Novak" is: add a ref to the list of people.</svrl:text>
  </svrl:failed-assert>
</svrl:schematron-output>
```

`location` is the path to the `persName` that failed, with each name
written in full with its namespace. `id` is the `id` of the `assert`, so
a program can tell the rules apart.

`validate:schematron` answers `true` or `false`:

```
urdr> for $d in collection('edition/letters')
   ..> return document-uri($d) || ' ' || validate:schematron($d, doc('edition/schemas/letters.sch'));
/edition/letters/l001.xml true
/edition/letters/l002.xml false
/edition/letters/l003.xml true
```

Only a real error makes a document fail. An `assert` or `report` marked
`role="warning"`, `"info"` or `"nonfatal"` shows in the report but leaves
the answer `true`, which is how a project gives advice without blocking
anyone.

## 5. One report for the whole corpus

Put the two checks together and keep only the problems, one line each.
This is the query to run after every import:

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
l002.xml  Schematron  Say who "Mr Novak" is: add a ref to the list of people.
l003.xml  RELAX NG    the value 'spring 1821' of attribute 'when' is not valid
```

`svrl` has to be declared, because SVRL is not one of Urdr's own
prefixes. An empty answer means the corpus is clean. The
[XQuery Update tutorial](updates.md) fixes both letters, after which
this query answers nothing.

## Things to know

- **These checks run in queries only.** `\validate`, the HTTP
  `/v1/validate` and Studio's check as you type use XML Schema so far
  ([what works](../what-works.md#the-query-language)).
- **Compact syntax** (`.rnc`) is passed as a string, with
  `map { 'syntax': 'compact' }` as a third argument. A query on the
  server cannot read a stored text file with `unparsed-text`, so put the
  schema's text in the query or in an external variable.
- **`include` and `import`** inside a schema are not followed yet, and
  these functions do not download schemas from the web. To check against
  TEI's `tei_all.rng`, store it in the database first.
- A schema with a mistake in it answers `urdr:VALS0001` with the reason
  and the place. A Schematron schema that cannot run, for example
  because a test is not valid XPath, answers `urdr:VALS0002`.

[Checking documents against a schema](../validation.md) is the reference
for all of this, including XML Schema and `\validate`.

## Next

- [Correct the letters](updates.md) with XQuery Update.
- [Keep this check in a Studio project](studio-projects.md), one click
  from running.
- [Turn the letters into HTML](xslt.md) with an XSLT stylesheet.
