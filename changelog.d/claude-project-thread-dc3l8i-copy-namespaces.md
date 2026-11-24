- `urdr-xslt`, `urdr-xq-exec`: `copy-namespaces="no"` and `inherit-namespaces="no"`
  take effect on `xsl:copy-of`, `xsl:copy`, `xsl:element` and literal result elements,
  through the new pragma `urdr:copy-namespaces`; a prefixed literal result element keeps
  the default namespace; elements below a copied element keep exactly their own
  namespaces (X-04).
