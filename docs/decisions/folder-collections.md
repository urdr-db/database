# A folder is a collection of its files

Taken on 28 Nov 2026, from the maintainer's answer on a decision card
("All three, with folder collections"): to build the extras the
remaining XSLT tests need, this one reviewed by the maintainer because
it adds a way for queries to read files.

- **Choice.** A `file:` URI given to `fn:collection` or
  `fn:uri-collection` names a folder, and the collection is the files in
  it:

  ```text
  file:///srv/tei/letters                            the files named *.xml
  file:///srv/tei/letters?select=1848-*.xml          those whose name matches
  file:///srv/tei/letters?select=*.xml&recurse=yes   and those in its folders
  ```

  `fn:uri-collection` gives their `file:` URIs without reading them;
  `fn:collection` gives the document `fn:doc` gives for each. A URI
  without a scheme still names a stored collection (decision
  [`collection-uris`](collection-uris.md)); nothing changes for those.
- **Parameters.** `select` is a pattern for the file's name, matched
  whole and with upper and lower case kept apart: `*` stands for any run
  of characters, `?` for one, everything else for itself. It names no
  folders (`/` is refused). Without it the pattern is `*.xml`, as a
  stored collection holds only XML documents. `recurse=yes` goes into
  the folders in the folder; the default is `no`. Parameters are
  separated by `&` (in a query's string literal, `&amp;`) or `;`. Any
  other parameter is `FODC0004`: other processors have parameters that
  change what is read (`on-error`, `xinclude`, `parser`), and reading on
  without them would give another result than the stylesheet's author
  meant.
- **Order.** Files come in the order of their paths, as the documents of
  a stored collection do.
- **Not XML.** `fn:collection` fails with `FODC0002` if a selected file
  is not well-formed XML; choose with `select`. `fn:uri-collection`
  lists any files, for `unparsed-text` or `json-doc` to read.
- **Counting.** `count(collection(...))` of a folder reads the files, so
  it fails where the collection would.
- **The sandbox decides, as before.** Nothing in `urdr-security`
  changes. Every folder is listed with `Sandbox::list`, the call behind
  `file:list`, and every file is read with the read behind `fn:doc`: the
  user needs the `files` grant, the folder must lie in one the server
  opens (`..` and links resolved) and outside the server's own, and
  each file counts toward the query's memory limit. A folder that is
  missing, closed or not a folder gives `FODC0002` either way, so a
  query cannot find out what exists outside the opened folders.
- **What is new for an attacker.** Nothing a user with the `files`
  grant could not do already with `file:list` and `fn:doc`: list an
  opened folder and read its files. A user without the grant gets
  `FODC0002`. The new surface is the parsing of the URI
  (`urdr_xq_exec::FolderCollection`), which opens no file itself.
- **Links are left out**, files and folders alike, also those that stay
  inside the opened folder. `fn:doc` does not open a file through a
  link, so a linked file could not be read anyway, and a walk that
  follows no link cannot go round in circles or leave the folder it
  names.
- **Where.** The server (`urdr-engine`), in queries and stylesheets.
  The suite runners and `urdr-xslt-run` read folders by the same rules
  through the same code, within the folder they are given
  (`urdr_qt3_runner::urdr::folder_files`). A stylesheet stored in a
  database has a base URI in that database, so a relative reference
  such as `.?select=*.xml` does not name a folder there; write the
  `file:` URI.
- **Why this form.** It is the form Saxon reads, so stylesheets written
  for it run: `uri-collection($dir || '?select=*.xml')` is the usual way
  to merge or convert a folder of files. The XSLT 3.0 test suite has
  three such tests (`merge-097`, `-097s`, `-097sf`), which its catalog
  marks as not interoperable; they pass.
- **Not offered.** The other parameters of that form (`on-error`,
  `strip-space`, `validation`, `xinclude`, `parser`, `stable`,
  `metadata`, `content-type`, `match`), files that are not XML as items
  of `fn:collection`, and `select` on stored collections.
- Rejected: teaching the form to the test runner only. The three tests
  would pass and no user could read a folder. Also rejected: following
  links that stay inside the opened folder, as `file:list` shows them;
  the reads would fail on them.
