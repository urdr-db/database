- `urdr-xml-parse`: a node of a parsed or constructed tree takes 32 bytes instead of 48. A tree has each
  of its names once and a node holds the place of its name; an element's links and another node's value
  share three numbers. Reading a 20 MB document takes 107 ms instead of 116 ms and 30 MB less memory;
  the `identity` workload of the XSLT comparison takes 0.28 s instead of 0.31 s (X-02).
