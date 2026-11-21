# Schematron's XSLT parts

Taken on 21 Nov 2026.

Schematron runs on Urdr's XPath evaluator for every query binding,
`xslt2` and `xslt3` included (package SA-12 of
`docs/work-packages/schema.md`). Rules written in plain XPath run from the
start. The parts of the XSLT bindings that need XSLT itself, such as
`xsl:key`, `xsl:function` and `xsl:copy-of` inside properties, fail with a
clear error naming the construct until the XSLT track
(`docs/work-packages/xslt.md`) provides them; Schematron then uses them
from there.

The alternatives were to build those XSLT parts inside the Schematron
package, duplicating work the XSLT track redoes, or to run Schematron by
compiling it to XSLT, as the reference implementations do, which would
leave Urdr without Schematron until the XSLT track is done.
