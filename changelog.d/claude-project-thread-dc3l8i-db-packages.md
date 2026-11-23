- `urdr-engine`: stylesheets run in the server use XSLT packages stored in the `packages`
  collection of their database: `xsl:use-package` takes the highest matching version the
  user may read, for `Transform` and `fn:transform`, and kept compiled stylesheets notice a
  changed package (decision `stylesheet-packages`, X-04).
