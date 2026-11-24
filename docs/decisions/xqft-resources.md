# Full Text thesauri and stop-word lists are stored documents

Taken on 24 Nov 2026 by Martin, for work package FT-06.

`using thesaurus at "uri"` and `using stop words at "uri"` in W3C XQuery
Full Text find their resource the way `fn:doc` finds a document: a
thesaurus is an XML document (in the format of the W3C test suite) and a
stop-word list a text resource, stored in a database and read with the
caller's permissions. Users manage the lists like their other data, they
are versioned with it, and every tool reaches them without a server
change. The test runner provides the suite's lists through the same
lookup.

Other options considered: a server configuration file mapping URIs to
files on disk (only administrators could add a list, and it changes the
server configuration), and built-in lists only (no thesauri, so many
suite tests would fail).
