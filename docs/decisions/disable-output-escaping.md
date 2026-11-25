# `disable-output-escaping` marks text nodes

Taken on 25 Nov 2026 for work package X-05, after Martin chose to add the
optional XSLT feature `disabling_output_escaping`.

XSLT 3.0 (section 20.2) lets `xsl:text` and `xsl:value-of` write text
that the serializer does not escape, so `&lt;p&gt;` comes out as `<p>`.
Urdr marks such text in the data model, as the specification describes:

- The in-memory tree (`urdr-xml-parse`) keeps a flag on a text node,
  set with `TreeBuilder::text_unescaped` or `text_root_unescaped`. A
  marked text node is never merged with the text next to it.
  `TreeSource::escaping_disabled` reads the flag; it is `false` for
  every other tree, stored documents among them.
- `urdr:unescaped-text($text as xs:string?) as text()?`, a public
  function in `urn:urdr` like `urdr:analyze-string`, makes a marked text
  node. Element and document constructors keep the mark when they copy
  one, so it reaches the result tree.
- The serializer writes a marked text node as it is with every method,
  also inside a `cdata-section-elements` element. The XSLT streaming
  executor does the same.
- `urdr-xslt` calls `urdr:unescaped-text` for `disable-output-escaping="yes"`,
  except in temporary output state (variables, functions, keys, and
  templates they call), where the attribute has no effect.
  `CompileOptions::ignore_disable_output_escaping` turns it off, as for a
  processor without the feature.

The alternative was the marker processing instructions some processors
put around such text. They would show up in the result as nodes, so a
template declared `as="text()"` could not return the text.
