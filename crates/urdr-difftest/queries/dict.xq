(: Queries for the dictionary documents: the Haller fixture and generated
   files shaped like it. Each query runs with one document as the context
   item. Words in generated files are made up, so queries look values up
   by position or by values taken from the document itself.
   Return atomic values or elements, not bare attribute nodes: processors
   serialize lone attributes differently. :)

(:: entry-count ::)
count(//entry)

(:: lemma-count ::)
count(//lemma)

(:: subentry-count ::)
count(//subEntry)

(:: first-entry-num ::)
data(//entry[1]/@num)

(:: last-entry-num ::)
string((//entry)[last()]/@num)

(:: slice1-lemma-lookup ::)
//lemma[. = 'všemír']/ancestor::entry/@num ! string(.)

(:: headword-lookup ::)
let $key := string((//subEntry/@search)[3])
return //subEntry[@search = $key]/ancestor::entry/@num ! string(.)

(:: third-lemma-text ::)
string((//lemma)[3])

(:: second-form ::)
(//form)[2]

(:: entries-with-many-subentries ::)
//entry[count(subEntry) > 3]/@num ! string(.)

(:: lemmas-with-usage-label ::)
count(//lemma[usg])

(:: lemmas-containing ::)
count(//lemma[contains(., 'ov')])

(:: usage-labels ::)
sort(distinct-values(//usg ! normalize-space(.)))

(:: lemmas-per-entry ::)
for $e in //entry
return count($e//lemma)

(:: last-subentry-page ::)
string((//subEntry)[last()]/@page)

(:: example-sources ::)
count(//example/source)

(:: first-cross-reference ::)
string((//xr[@href])[1]/@href)

(:: first-entry-lemmas ::)
string-join((//entry)[1]//lemma ! normalize-space(.), '|')

(:: entry-number-text ::)
//entry[@num = //entry[2]/@num]/num/text() ! string(.)

(:: commas ::)
count(//pc[. = ','])

(:: antonym-forms ::)
//form[@ant]/lemma[1] ! normalize-space(.)

(:: section-titles ::)
//section ! string(.)

(:: subentries-total ::)
sum(//entry ! count(subEntry))

(:: lemmas-starting ::)
(//lemma[starts-with(normalize-space(.), 'p')])[position() <= 5] ! normalize-space(.)

(:: whole-subentry ::)
(//entry)[2]/subEntry[1]

(:: search-keys-ordered ::)
subsequence(for $s in //subEntry order by string($s/@search) return string($s/@search), 1, 5)

(:: after-first-lemma ::)
distinct-values(//division/form[1]/lemma[1]/following-sibling::*[1] ! name(.))

(:: lemma-parents ::)
distinct-values(//lemma/parent::* ! local-name(.))

(:: nested-examples ::)
count(//lemma/example)

(:: deepest-element ::)
max(//*[not(*)] ! count(ancestor::*))

(:: variant-in-lemma ::)
(//lemma[variant])[1]

(:: stylesheet-pi ::)
/processing-instruction('xml-stylesheet') ! string(.)

(:: schema-location ::)
string(/*/@*:noNamespaceSchemaLocation)

(:: text-length ::)
string-length(string(/))

(:: entry-flwor ::)
for $e in //entry
where count($e/subEntry) = 2
order by xs:integer($e/@num) descending
return string($e/@num)

(: Path-only queries: these need no functions, so Urdr can already run
   them while the function library (P1-05) is being built. :)

(:: path-entry-by-number ::)
//entry[@num = '3']/num

(:: path-slice1-lookup ::)
//lemma[. = 'všemír']/ancestor::entry/num

(:: path-subentry-by-key ::)
//subEntry[@search = 'vesmir']/num

(:: path-antonym-forms ::)
//form[@ant]

(:: path-sections ::)
//section

(:: path-second-entry ::)
//entry[2]/num

(:: path-lemma-with-label ::)
(//lemma[usg])[4]

(:: path-parent-of-example ::)
(//example)[2]/..
