(: Queries for the TEI documents: the Sermo fixture and generated
   editions shaped like it, all in the TEI namespace. Each query runs with
   one document as the context item. Words in generated editions are
   made up, so queries rely on structure, positions and attributes.
   Return atomic values or elements, not bare attribute nodes. :)

(:: paragraph-count ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
count(//p)

(:: milestone-count ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
count(//pb)

(:: folios ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
//pb/@n ! string(.)

(:: div-languages ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
//div ! string(@xml:lang)

(:: latin-paragraphs ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
count(//div[@xml:lang = 'lat']/p)

(:: czech-paragraphs ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
count(//div[@xml:lang = 'cze']/p)

(:: latin-title ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
//titleStmt/title[@xml:lang = 'lat'] ! string(.)

(:: translation-head ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
//div[@type = 'translation']/head ! string(.)

(:: quote-count ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
count(//quote)

(:: first-quote ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
string((//quote)[1])

(:: paragraphs-with-milestones ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
//p[pb] ! count(preceding-sibling::p)

(:: text-between-milestones ::)
let $a := (//*:pb)[1], $b := (//*:pb)[2]
return string-length(string-join(//text()[. >> $a and . << $b], ''))

(:: editor-ids ::)
//*:editor ! string(@xml:id)

(:: author-names ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
//respStmt/name[@type = 'author'] ! normalize-space(.)

(:: third-latin-paragraph ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
//div[@xml:lang = 'lat']/p[3]

(:: language-tagged ::)
count(//*[@xml:lang])

(:: origin-date ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
string(//origDate/@notBefore)

(:: facsimiles ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
//locus/@facs ! tokenize(., ' ')

(:: model-pis ::)
count(/processing-instruction('xml-model'))

(:: lang-function ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
count(//p[lang('cze')])

(:: paragraph-lengths ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
(//div[@xml:lang = 'lat']/p)[position() = 1 to 3] ! string-length(.)

(:: parallel-pair ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
let $n := 2
return (//div[@xml:lang = 'lat']/p[$n] ! substring(., 1, 40),
        //div[@xml:lang = 'cze']/p[$n] ! substring(., 1, 40))

(:: header-element ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
//publicationStmt

(:: comment-in-header ::)
count(//comment())

(:: namespace-uri ::)
namespace-uri(/*)

(:: words-in-first-paragraph ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
count(tokenize(normalize-space((//p)[1]), ' '))

(:: quotes-per-div ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
for $d in //div
return count($d//quote)

(:: keywords ::)
declare default element namespace "http://www.tei-c.org/ns/1.0";
//keywords/term[@type = 'genre'] ! concat(@xml:lang, '=', .)

(: Path-only queries: these need no functions, so Urdr can already run
   them while the function library (P1-05) is being built. :)

(:: path-czech-head ::)
//*:div[@xml:lang = 'cze']/*:head

(:: path-second-milestone ::)
(//*:pb)[2]

(:: path-titles ::)
//*:titleStmt/*:title

(:: path-latin-quote ::)
(//*:div[@xml:lang = 'lat']//*:quote)[3]

(:: path-editors ::)
//*:editor

(:: path-origin-date ::)
//*:origDate

(:: path-prefixed ::)
declare namespace tei = "http://www.tei-c.org/ns/1.0";
/tei:TEI/tei:teiHeader/tei:fileDesc/tei:publicationStmt/tei:date
