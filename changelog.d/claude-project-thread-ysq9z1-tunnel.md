- `urdr-xslt`: a template called in temporary output state passes its tunnel map on as it is
  instead of building it again for every call it makes, and the line of an error in a
  stylesheet is found from the lines of its module, which are found once, instead of by
  counting line ends from the start of the module for every error raised (X-02).
- `urdr-compare`: the XSLT comparison with Saxon measured again, after the faster serializer
  and parser: ahead of cold Saxon on nine of the ten workloads (X-02).
