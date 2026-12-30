# Using Studio

Urðr Studio is the web app for trying queries and looking after a server.
The server serves it at `https://HOST:7878/studio/` when it is started
with `--studio` (the Docker image does this by default); see
[running Studio](https://github.com/urdr-db/studio/blob/main/docs/running.md) for how.

Studio is made and released on its own, in
[urdr-db/studio](https://github.com/urdr-db/studio), with its own
version numbers (from 0.6.0), so a new Studio can come out without a new
server. Each Studio release says which server versions it works with.
The Docker image with Studio carries one Studio release, chosen when the
image is built: the image of database 0.7.0 carries Studio 0.8.0, which
checks the indexes of a database.

The examples below use the made-up `library` database of
[Your first database](first-database.md).

## Connecting

The start screen keeps the marbled ink on its left half and the login on
its right. Give the server's address (`localhost:7878`), a user and its
password. The server label and the colour are for you: the colour marks
the title bar, so you can tell your servers apart. Studio remembers the
servers you used, but never a password; your browser's password manager
can. The saved servers sit as tabs above the form: click one to fill the
form, **N more** lists those that do not fit, **New server** empties the
form, and a right-click on a tab forgets that server.

Reloading the page keeps you logged in. After you log in, Studio asks the
server for a login token, valid for an hour and swapped for a fresh one
every half hour while the tab is open, and keeps it in that tab only: a
new tab, or the same tab once closed, asks for the password again.
**Disconnect** ends the token on the server. Changing your password ends
every token, so other tabs ask for it on their next reload. An older server
without tokens (protocol before 1.9) logs you out on a reload, as before.
While Studio checks the kept login after a reload, the window shows the
marbled ink with a line after the old Norse poems; a quick check passes
before it appears.

If the server uses a self-signed certificate, the browser refuses the
connection without saying why. Studio then links to the server's own
page: open it once, accept the certificate, and connect again.

## Edit and Manage

Studio has two views of the same app. **Edit** is for working with
documents: projects, queries, stylesheets, XML and schemas. **Manage**
adds the server's administration: **Logs**, the **Server** sections of
Settings (Users, Roles, Backups, Schema sites, Folders and hosts,
Limits, Indexes), the server's
numbers on Home, and **New database**, **Back up**, **Compact** and
**Check indexes** in Browse. A view never changes what you may do; the server decides that.

If you may manage something (the `admin` role, managing users, creating
databases, or `manage` on a database or collection), the title bar has an
**Edit** / **Manage** switch. Studio remembers your choice for each server
and user in this browser and starts in Manage the first time. Everyone
else, and the offline app, works in Edit with no switch.

From Edit, **Search Studio** still finds every page: a page only Manage
shows is marked **Manage**, and opening it switches to Manage, with
**Back to Edit** to return. An address that names **Logs** does the same.

## Home

Studio opens on Home, and the logo at the top of the left rail always
leads back to it. **Continue where you left off** reopens your last query
and the project you have open, and your recent queries show how many
items each returned, how long it took and when you ran it. **Learn**
offers a query to try and pages of this guide.

Your latest projects show as tiles, up to two rows, with **New project**
and **All projects**: above the databases in Edit, below them in Manage.

Logged in, Home says which server you are on. The databases you can read
are tiles, with how many collections each has, whether you may write it,
and **Browse** and **Query**.

In Manage, Home also names the roles you signed in with, and the
**Server** band shows the server's version, how many databases you can
read and write, your roles and this session's requests. An administrator
sees more: the band holds the server's own numbers
(uptime, open connections, requests, failures and disk), each database
tile its size and when it was last backed up, and **Activity** the
latest requests in the server's log with who sent them. The numbers are
read when Home opens; **Refresh** reads them again, and **Logs** ›
**Metrics** follows them live.

Without a server (the offline app), Home lists your projects and the
servers you have logged in to before, each with **Log in**.

## Searching Studio

The search box at the top of every page (Ctrl+K, or ⌘K on a Mac) finds
Studio's commands, such as **New query** or **Theme: dark**, your
databases, the collections and documents at their top, and the pages of
this guide. It does not read the documents themselves; the
[Search page](#searching-the-texts) does. Type a path such as `books/poems/` to list what is in that
collection, then pick a document to preview it in **Browse**. The arrow
keys move through the list, Enter picks, Esc leaves.

## Searching the texts

The **Search** page finds words in what your documents say, without a
query. Type the words and press Enter: the best hits come first, each
with the text around it and the words marked, and with its page and line
where a transcription gives them. A click opens the document at the hit.

- Two words, such as `sea storm`, must both be there. `"open sea"` finds
  them next to each other, `harb*` words that start so, `harbuor~` words
  spelled nearly so, and `sea OR ocean` either one. The guide's page on
  [full-text search](full-text.md) lists every way to ask.
- **Database** and **Collection** say where to look.
- **Each hit is in** says what one hit is: an element that a full-text
  index covers, a whole document, or elements you name, such as
  `p, head, note`.
- **All forms of a word** finds *nebe*, *nebi* and *nebesa* for one
  another, in Czech and Latin text.

The first 50 hits show; **Show more** adds the next. When no full-text
index covers the search, Studio says so: every document is then read,
which is slow in a big collection. **Open as a query** puts the same
search into a query tab, to go on from there. The search box in the title
bar offers **Search the texts for…** as its last entry.

## Find and replace in many documents

**Search**, beside the editor next to **Files**, finds a word in many
files at once. **Ctrl+Shift+F** (⇧⌘F on a Mac) opens it from anywhere,
with the text you have selected.

**In** says where to look:

- the open **project**, or one of its folders. The places show as you
  type, also in files you have not saved yet;
- a **database** or one of its collections, with its sub-collections, while
  you are connected. Press Enter to search. **Find and replace…**, in the
  menu of a collection or database in Browse and on the Search page, opens
  the panel there.

The places are listed by file. A click opens the file at the place.
**Aa** keeps capital and small letters apart, **ab** finds whole words
only, and **.\*** takes a regular expression.

To replace, open the arrow at the left of the word and type what to put in
its place. Each place shows what it becomes. Point at a place or a file
for its two buttons: the tick replaces it, and × leaves it out. **Replace
all** replaces every place still listed. In a database this needs the right
to write there.

All files are changed together or, when one cannot be, none, and Studio
names the one that stopped it. In a database that happens when someone
saved a document since you searched: search again, or leave it out.

**Undo** puts everything back as it was, until you search for something
else, unless one of the files changed since. A very large replace in a
database cannot be undone this way: Studio then shows no **Undo**.

**Look at** says which part of an XML file counts:

- **Everything** is the file as it is written, with its tags and comments.
  Replacing `note` changes every `<note>` too. A project is searched this
  way unless you choose otherwise. In a database, a change that would leave
  a document that is no longer well-formed XML is refused.
- **Text between tags** is the way a database is searched unless you choose
  otherwise. Tags and attributes cannot change. A space in what you look
  for also matches a line's end. A word with a tag inside it, such as
  `har<lb/>bour`, is not found.
- **Attribute values** are what stands in the quotes, such as `b` in
  `rend="b"`. Namespace declarations are left alone.

With a regular expression, `$1` in the replacement stands for what the
first group found and `$&` for the whole match. Such a search, and one in
everything, reads every document of a database, so it takes a while in a
big collection. More than 20,000 places are too many for one search.

A document open in a tab shows the new text. A tab with unsaved changes to
a stored document keeps them, and saving it asks you to
[compare the two versions](#when-someone-else-changed-it).

## The query workbench

The **Query** page has one tab per query. Studio names a tab from its
query, such as "count book in books", until you rename it: double-click
the name, or right-click the tab and pick **Rename**. The tabs and their
text stay in your browser between visits.

- **Run** (Ctrl+Enter, or ⌘+Enter on a Mac) streams the results. The
  first 100 items show; **Load all** shows the rest. A long item, such
  as a whole document, shows its first 5,000 characters; **Show all**
  under it shows the rest (without colours past a million characters).
  Copy and Download always take every item in full. **Cancel** (Esc)
  stops a long query.
- **Explain** (Shift+Ctrl+Enter) shows the plan the query would run with,
  without running it.
- **Context** sets a stored document that the query starts from, so
  that `//book` searches that document. As you type its database and
  path, Studio lists the databases, then the collections and documents
  one level at a time; the arrows pick one and Enter or Tab takes it.
  Queries that name their documents with `collection()` or `doc()` need
  no context.
- **Variables** gives values to the variables a query declares
  `external`, one `name = value` per line, as the shell's `\bind` does.
  A value is a string unless you name its type: `n as xs:integer = 41`,
  `day as xs:date = 2026-11-24`, `doc as xml = <a/>` or `as json`. A
  variable in a namespace is written `Q{urn:example}word = …`. A
  value is never pasted into the query text, so it cannot change what
  the query does: this is where input from other people belongs. The tab
  keeps its variables, and a query that declares none ignores them.
- **Output** picks how results are written (XML, JSON, text and so on),
  and **Timeout** how long a query may run.
- **Cores** says how many processor cores the run may use for its
  loops: **Auto** leaves it to the server (its cores, at most four,
  unless its administrator chose otherwise), and 1, 2 or 4 ask for that
  many. A run can ask for fewer than the server allows, never for more,
  and gives the same result on any number. Pick 1 to see what several
  cores gain, or to leave the others to other people's queries. The tab
  keeps its choice. A server before 1.16 ignores it.

Below the editor, **Results** lists the items, numbered. **Copy** and
**Download** take all of them; several JSON items become one JSON array.
**Show as table** sets the results in columns instead (see
[Results as a table](#results-as-a-table)).
**Plan** shows the plan as a tree, coloured by what each step does:

| Colour | The step |
|--------|----------|
| Green | reads documents |
| Blue | uses an index, so it does not read every document |
| Copper | filters |
| Purple | builds the result |

A step with steps under it folds when you click it. **Show as text**
shows the plan as the server writes it. **Messages** shows errors; an
error with a position is also marked in the editor.

### Results as a table

**Show as table**, at the right above the results, makes one row of each
item. An element's attributes become columns such as `@n`, its child
elements columns by their name (a child that occurs twice has both values
in one cell, with `;` between them), and a map's keys columns too. A
result that is one element or array holding the rows, such as
`<hits><hit/><hit/></hits>`, is opened up.

Click a column's name to sort by it, again to turn the order round, and a
third time for the results' own order. A column of numbers is sorted by
size. **Save as CSV** writes every row, also those not shown yet, in the
order you see; **Copy table** copies the same for pasting into a
spreadsheet. If a CSV file opens with everything in one column, as in
Excel set to Czech, use **Copy table** and paste, or import the file and
choose the comma.

### Errors while you type

When you stop typing for a moment, Studio has the server check the query
without running it, and marks the first mistake it finds: a red wavy
line under it and a red dot beside its line. Point at the line to read
what is wrong, with a hint for common slips, such as `let $x = 1` where
XQuery needs `:=`. The mark goes away once the query is fixed.

A yellow wavy line is a hint from Studio about code that works but
probably does not do what you meant. For example, `ft:search` takes its
query as a string, such as `"vod*"`; an element such as
`<query><wildcard>vod*</wildcard></query>`, the way eXist-db writes
queries, is turned into its text and its structure is ignored (see
[Full-text search](full-text.md)).

The checks need a login, are light on the server (each takes a few
milliseconds), wait longer between checks when the server answers
slowly, and are not listed on the Logs page. Very long queries, over
200,000 characters, are checked only when you run them.

### Suggestions while you type

As you type, a list under the cursor offers what fits there, and the
highlighted entry shows greyed after the cursor. **Enter** or **Tab**
takes it, the arrow keys pick another, **Esc** closes the list and
**Ctrl+.** (**⌘.** on a Mac) or **Ctrl+Space** opens it when it is
closed, wherever the cursor is: in a query, a document or a stylesheet,
it offers what fits at that place. In a query tab it offers:

- XQuery keywords, and every built-in function the server has, with how
  many arguments it takes: the functions of XQuery 3.1 (`fn:`, `math:`,
  `map:`, `array:`) and Urðr's own (`ft:` for full text, `validate:`).
  Taking a function puts in its brackets, the cursor between them.
- After `$`, the variables bound before the cursor, and after `local:`,
  the functions the query declares.
- Inside the string of `collection("…")` or `doc("…")`, the databases,
  collections and documents you may read, one level at a time.
- With nothing typed, the variables in scope first, then the functions
  and keywords.
- In a path, after `/`, `//`, `@` or a prefix, the elements and
  attributes of the documents, with what the schema says of each. They
  come from the TEI and HTML schemas that come with Studio, for the
  namespaces the query declares. A file of a project uses the project's
  own schemas instead, those picked with **Schemas…** in the menu of one
  of its stylesheets. For other documents, the names the query already
  uses are offered.

What may stand at that place comes first: after `//tei:app/` or in
`//tei:app[…]` the elements TEI allows in `app`, and the same after `$a/`
in `for $a in //tei:app`. The others follow, as documents may differ from
the schema. You can type `tei:` without declaring it: the name you take
adds `declare namespace tei = "http://www.tei-c.org/ns/1.0";` at the
start of the query.

In a document or stylesheet tab, opened inside an attribute's value it
offers every value the attribute may take, and the one you pick
replaces the whole value.

**Pointing at an attribute** in a document tab shows a card with what it
may hold: the values the document's schema allows (and whether the
schema requires the attribute), the ids in the document when the
attribute points to one, such as TEI's `ref="#…"`, or, without a schema,
the values the document already uses. Click a value to set it.

**Pointing at an element's name** shows what the schema says of it: its
documentation, such as the TEI Guidelines' one-line description, the
attributes it takes (required ones highlighted) and what it may contain.
An attribute's card shows its documentation too. Studio reads the
documentation from the schema itself (RELAX NG's `a:documentation`, XML
Schema's `xs:documentation`), as the Urðr-XML VS Code extension does.

Pointing at a marked problem shows its message, with a short label
under it saying what kind of problem it is: **well-formedness**,
**references**, **schema**, or a query's error code.
When the problem is on an attribute or an element's name, it shows at
the top of that card instead, with its quick fixes as buttons ("Use
`de`"); click one to apply it. The values or contents fold under "Show
all … allowed values". Applying a fix or picking a value changes the
text under the pointer and leaves your view and cursor where they were.

### Changing documents with a query

A query may change stored documents with XQuery Update (`insert node`,
`delete node`, `replace value of node`, `rename node`), `fn:put`,
`urdr:delete-document` and `urdr:rename-document`. **Run** saves its
changes at once, all of them or none, and **Results** says how many
documents it changed. Messages keeps a line for each such run.

To try changes before saving them, pick **Begin transaction** from the
toolbar's **…** menu and name
the database. A copper bar under the toolbar then shows that the tab's
runs go into the transaction: each run sees the changes of the runs
before it, but nobody else sees them, and the bar counts the steps and
the documents changed. **Commit** saves them all at once; **Roll back**
throws them all away. A transaction changes only its own database, but
its queries may read others. Each tab has its own transaction, and a dot
on the tab marks it. Closing the tab asks first, then rolls it back.

The server rolls a transaction back when it has had no run for five
minutes, or when the connection drops, so commit soon after you are
done.

When two people change the same document at the same time, the second
gets a **write conflict** (`urdr:TXN0001`). Without a transaction,
nothing was changed and you can simply run the query again. In a
transaction, the whole transaction was rolled back: begin a new one and
run its steps again. Messages explains which of the two happened.

The panel on the left is split into **sections**, as in a code editor's
side bar: the open project's files, **In the database** (its bookmarks)
and **History**. Each section's head has an arrow that collapses it to
the head; the open sections share the height, and each scrolls on its
own. Drag the line between two open sections to give one more room (or
focus it and use the arrow keys), and drag a section's head onto another
to change their order. Right-clicking a head offers **Move up**, **Move
down** and **Reset the layout**. Studio remembers the order, the sizes
and what is collapsed.

**History** keeps the last 50 queries you ran, each with how its last
run went: how many items, how long it took and when. Click one to open
it in a new tab.

## Projects: your own files

A **project** keeps your own working files, apart from any database:
XQuery (`.xq`), XPath (`.xpath`), XML (`.xml`) and XSLT (`.xsl`) files,
in folders. Think of it as a drawer on your workbench. The database never
sees it; it only sees what you later choose to save into it.

- **The Projects page** (the box icon on the left rail) lists your
  projects. **New project** asks for a name, an icon and a colour, and,
  where the browser can open folders, whether to keep the files in this
  browser or in a folder on this computer (you pick an empty folder
  next). Right-click the open project to **Close** it. Each
  card shows the project's name, then what is in it and when it changed,
  then its buttons: **Edit** changes the name, icon and colour, **Export**
  downloads it as a zip, and **Delete** deletes the project with its files.
  Click a project's name to open it.
- **Query shows one project at a time.** Its files are in the first
  section of the panel on the left, under the project's name, and its
  icon and colour show in
  the title bar. Click the name to switch to another project, edit the
  open one (its name, icon and colour, also for a project in a folder on
  disk), close it, or go to all projects; right-click it, in the panel or
  in the title bar, for **Close project**. With no project open, the panel offers to make
  or open one.
- **Each project has its own tabs.** Switching projects puts away one
  project's tabs and brings back the other's, as you left them. Queries
  with no project open have tabs of their own too.
- **Files and folders.** **New file** and **New folder** in the panel
  head add to the folder you last clicked; right-click a folder or file
  for the same, and for **Rename** and **Delete**, and right-click the
  empty space below the files to add at the top. A new file's kind,
  picked under its name, gives it an extension if its name has none:
  **XQuery** (`.xq`), **XPath** (`.xpath`), **XML** (`.xml`), **XSLT**
  (`.xsl`) or **Schema**, which offers **RELAX NG** (`.rng`),
  **Schematron** (`.sch`) and **XML Schema** (`.xsd`). Each starts from a
  small skeleton of its kind. The same kinds are offered by **+** on the
  tab bar and by **New document** in Browse. The extension decides how
  its tab works: an XQuery or XPath file runs with **Run** (an XPath file
  as XPath), an XML file or schema is checked as you type and can be
  formatted, and an XSLT file runs as a stylesheet.
- **Keeping.** What you type is kept in the project a moment later;
  Ctrl+S (⌘S) keeps it at once. Renaming a file renames its tab, and
  deleting it closes the tab.
- **Save to project.** A query or stylesheet tab that is not a project
  file yet has **Save…** in its toolbar while a project is open, and
  **Save to project…** on its tab's right-click menu; Ctrl+S (⌘S) does the same.
  Give it a name (a query gets `.xq` and a stylesheet `.xsl` if the name
  has none) and, if the project has folders, a folder. The tab then edits
  that file. A project kept in a folder on your computer saves it there, as
  an ordinary file; one kept in the browser saves it in the browser's
  storage. A stored document's tab offers **Save a copy to project**,
  which opens the copy in a tab of its own and leaves the stored document
  as it is.
- **Renaming to another kind.** The extension always decides the kind, so
  renaming `order.xsd` to `order.xq` makes it an XQuery file: its tab
  turns into a query tab with **Run**, and its text stays as it was. The
  rename dialog says so before you confirm. While a file's text plainly
  does not fit its kind, such as a schema or other XML named `.xq`, a
  query named `.xml`, or a `.xsl` file that is not a stylesheet, a strip
  over the editor says what the text looks like and which extension fits
  it. Any extension other than those of XQuery, XPath and XSLT is XML, so
  a `.xsd` file is edited and checked as XML; a project in a folder on
  disk keeps only the extensions listed above and `.xml`, `.rng`, `.sch`
  and `.xsd`.
- **Databases in a project.** A project lists the databases, collections
  and documents you work with under **In the database** in the project
  panel. Add them in either place:
  - In Query, **Add databases** (the database icon at the head of the
    section, or the link while it is empty) lists the server's
    databases: tick the ones the project works with, untick the ones it
    no longer does.
  - In Browse, **Add to project…** in the ⋯ menu at the top of a
    database or collection adds it to a project you pick, the open one
    first. Right-click a
    database, collection or XML document for **Add to** the open project,
    or **Add to another project…**.

  A document's entry opens it, and a database's or collection's opens it
  in Browse.
  While you are logged in, the arrow in front of a database or collection
  bookmark shows what is in it right there: its collections, which open
  the same way, and its documents, which open in tabs with a click (a
  stored XQuery or XPath file opens in a query tab). The list is read from
  the server each time you open it. Right-click an entry and choose
  **Remove from project** to remove it. An entry only points at the
  database; nothing is copied.
- **Copy into the project.** Right-click an XML document, or a stored
  XQuery or XPath file, in Browse and choose **Copy into** the open
  project. The copy is a project file
  linked to the stored document.
- **Copy to database.** Any project file can be copied into a database
  you may write to: **Copy to database…** in its toolbar's **⋯** menu,
  its tab's right-click menu or its right-click menu in the project. XML and XSLT files are stored as XML documents;
  XQuery and XPath files are stored exactly as written, as binary
  resources, which queries do not see. The first save asks for the database and path,
  and does not replace a document already there without asking. After
  that the file is linked (a small database mark shows it), the item reads
  **Update the database copy**, and later saves go to the same place. If someone saved or deleted the stored
  document since you last read or saved it, Studio asks before replacing
  it. **Unlink from the database** forgets the link; the stored document
  stays.
- **Publish a folder.** A project folder, or the whole project, can be
  published to a collection with one click, such as a folder of library
  modules that queries import (see [Library modules](modules.md)).
  Right-click the folder (or the project's name, for the whole project)
  and choose **Publish to a collection…**: pick the database and the
  collection, and each file is stored at its path below the collection,
  with any missing collections created. XQuery and XPath files are
  stored as binary resources, XML, XSLT and schema files as XML
  documents; other files are left out. From then on the folder shows an
  upload mark, and its menu reads **Publish**, with the place beside it.
  Publishing first lists what changes: **New** files, **Changed** ones,
  and conflicts. A new file is stored only if nothing is at its path; a
  changed file only if the stored copy is still the one your last
  publish left. A document that someone else stored, changed or deleted
  is a conflict: it is listed with why, and left alone unless you tick
  **Replace** for it. If the database changes between the list and the
  publish, the dialog stays open and lists what was left alone.
  **Change where it is published…** picks another place, where every
  file counts as new again, and **Stop publishing** forgets the mapping.
  Nothing is ever deleted from the database: a file you delete from the
  project stays there. A publish sends the files as kept in the project,
  so keep your edits (Ctrl+S) first.
- **Zip files.** On the Projects page, the arrow on a project's card (or
  **Export as zip** on its right-click menu) downloads the project as a
  zip: its files in their folders, and `.urdr-studio.json` with its
  icon, colour, bookmarks, links to stored documents, the places its
  folders are published to, and its stylesheets' schemas and run
  settings. **Import…** makes
  a new project from such a zip, or from any zip of text files, such as a
  folder you zipped yourself: a single folder around everything is
  dropped, and files that are not text are left out and listed. A zip may
  hold up to 5000 entries and unpack to 64 MB. Zip files are how you keep
  a copy of a project or give it to someone else.
- **Folders on disk.** In Chrome and Edge, a project can live in a folder
  on your computer instead of in the browser, so other programs (an
  editor, git, a backup) see the same files:
  - **Open folder…** on the Projects page opens a folder as a project. A
    folder that holds `.urdr-studio.json` brings back its name, icon,
    colour, bookmarks, links, publish places and stylesheet settings (so
    does `.urdr-project.json`, the file's name before Studio 0.9, which
    Studio replaces at the next change); any other folder becomes
    a project named after it. A folder project keeps where it publishes,
    and what it last published, in that file, so a copy of the folder,
    such as a git clone, publishes to the same places.
  - **Keep in a folder on disk…** on a project's right-click menu moves a
    browser project into an empty folder you pick. Its files are then
    written there and no longer kept in the browser.
  - Studio shows only XQuery, XPath, XSLT and XML files (`.xq`, `.xqy`,
    `.xquery`, `.xql`, `.xqm`, `.xpath`, `.xp`, `.xsl`, `.xslt`, `.xml`)
    and schemas (`.rng`, `.sch`, `.xsd`, `.odd`), and skips `.git`, `.svn`, `.hg`, `node_modules` and `__MACOSX`.
    Other files stay as they are, and Studio refuses to delete or move a
    folder that holds any of them.
  - Files changed or added by other programs show when you come back to
    Studio. If a file you are editing changed on disk, Studio stops
    writing it and asks whether to **Use the file on disk** or **Keep
    mine**.
  - After a reload the browser asks again before Studio may open the
    folder: the project panel shows **Allow access to** the folder, and
    the project's tabs are read once you allow it.
  - Deleting such a project only makes Studio forget it; the folder and
    its files stay on disk.

Projects are kept in this browser, for the address Studio is opened
from, and belong to the browser profile, not to an Urdr user: anyone using
the same profile sees them, and logging in does not protect them. Studio
asks the browser not to clear them when space runs low, but clearing the
browser's site data deletes them, so export the ones you want to keep, or
keep them in a folder on disk. For a project in a folder, the browser
keeps only where the folder is; the files themselves stay on disk.

## The offline app

The offline app is a separate build of Studio that works without a
server. You install it from your browser (in Chrome and Edge, the install
button in the address bar) and it then opens in its own window. It keeps
a copy of itself, so it opens with no network at all.

- **The start screen shows your projects above the login.** Click a
  project, **New project**, **Open a folder**, **All projects**, or
  **Start without a server** to work without logging in. Query, Projects and
  Guides are there; Browse, Settings and Logs come with a login.
- **The login folds away while no saved server answers.** The app asks
  each saved server whether it answers. While none does and you have
  projects, the projects take the whole half and **Connect to a server**
  opens the login. Once a server answers, the login shows beside the
  projects. **Hide** folds the projects instead and lists your servers in
  detail: address, user, when you last used each and whether it answers.
  Click one to fill the form, or right-click it to forget it. The app
  remembers which you folded.
- **Without a login** you edit, format and check your project files,
  including against their schemas ([Project files and their
  schemas](#project-files-and-their-schemas)), with the suggestions that
  need no server, have queries and stylesheets checked as you type, and run a project's stylesheets ([Running stylesheets
  without a server](#running-stylesheets-without-a-server)). Running
  queries, **Explain**, transactions, database suggestions and **Copy to
  database** wait until
  you log in. **Log in** at the top right opens the login; once you are
  in, Studio stays on the page you were on, and anything that waited for
  the server works.
- **One app, many servers.** The app keeps one set of projects, whichever
  server you log in to, and remembers your servers as the login screen
  always does.
- **Each server must allow the app's address.** A server lets web pages
  from other addresses log in only when it lists them, so add the
  address the app was installed from with `--allow-origin`
  ([running Studio](https://github.com/urdr-db/studio/blob/main/docs/running.md), "Origins").
- **Updates** arrive the next time the app starts after a new version is
  published.

Studio served by a server is not the offline app: it always asks for a
login first.

### The desktop app

The desktop app is the offline app as a program you install, for macOS,
Windows and Linux. Its installers are attached to each
[Urðr Studio release](https://github.com/urdr-db/studio/releases) on
GitHub (no longer to the server's releases): `.dmg` for Macs with Apple
silicon (there is no build for Intel Macs), `.exe` and `.msi` for
Windows, `.AppImage`, `.deb` and `.rpm` for Linux, each with its line in
the release's `SHA256SUMS` so you can check the download. It works as
the offline app does, with three differences:

- **Any server, unchanged.** The app connects the way `urdr shell` does,
  not as a web page, so servers need no `--allow-origin` for it.
- **Self-signed certificates.** The first time a server's certificate is
  not one your system trusts, the app shows its fingerprint and asks
  whether to trust it. Compare it with the server's before you click
  **Trust**; the app then remembers it, and warns if it ever changes.
- **Folders on every system.** **Open folder…** on the Projects page works
  on macOS and Linux too, not only in Chrome and Edge.

How it is built, signed and released: [docs/desktop.md](https://github.com/urdr-db/studio/blob/main/docs/desktop.md) in urdr-db/studio.

### Project files and their schemas

Studio checks an XML file in a project against the schemas it names in
your browser, with the same validators the server uses, so a file passes
or fails the same way as it would stored in Urðr. This works with no
server and no network, logged in or not; documents stored in Urðr are
still checked by the server.

- **Where the schemas come from.** A hint such as
  `<?xml-model href="schema/letters.rng" ...?>` names a file of the same
  project, relative to the document: add your schemas (`.xsd`, `.rng`,
  `.rnc`, `.sch`, `.dtd`) to the project, and their includes too. A web
  address is downloaded by the browser over https and kept, so it works
  offline afterwards. An `http://` address, as TEI documents use, is
  downloaded over https, since browsers do not allow plain http here.
- **A TEI ODD as the schema.** A hint may name an ODD file of the
  project, such as `<?xml-model href="myproject.odd"
  schematypens="http://relaxng.org/ns/structure/1.0"?>`. Studio compiles
  it in the browser with the TEI Stylesheets (odd2odd, then odd2relax),
  which come with Studio, against TEI P5 4.12.0, and checks the document
  against the result, the ODD's Schematron rules included; suggestions
  and hover cards use it too. The first compile takes a few seconds for a
  small ODD and a few minutes for one as large as `tei_all`, with a note
  in the status line; the result is kept until the ODD changes, also
  after Studio is closed. **Save as RELAX NG…** in the ODD tab's menu
  saves the compiled schema in the project. Documents stored in Urðr cannot name an ODD
  yet: the server checks those.
- **When a download fails**, because the site has no https or does not
  allow browsers to download from it, the state above the editor says so;
  save a copy of the schema in the project and point the hint at it.
- **The first check** loads the validator, about 3.3 MB compressed, and
  a large schema such as `tei_all.rng` takes a moment to read the first
  time; after that checks are quick: checking a 5 MB TEI document
  against `tei_all.rng`, its Schematron rules included, takes about
  1.4 s in the browser (29 Nov 2026).
- **Suggestions, quick fixes and hover cards** come from the same schema,
  worked out in the browser: the elements, attributes and values it
  allows, the fixes Ctrl+. offers for a problem, and the schema's
  documentation. RELAX NG in compact syntax (`.rnc`) works too.

Queries and stylesheets in a project are checked in the browser as you
type too. Without a login, a query's syntax and static errors (such as
an undeclared variable or a function called with the wrong number of
arguments) are marked a moment after you stop typing, with the library
modules it imports read from the project; once you log in, the server
checks queries, since it knows its databases and its own functions. A
stylesheet's errors, in it or in the modules it includes and imports,
show under **Problems** as **XSLT** before you run it, logged in or not.

## Opening the guide's examples

The list of pages under **Guides** keeps its groups folded until you
open one, and remembers which you opened.

Under **Guides**, an example query has a small button at its top right,
a prompt with an arrow pointing out. It opens the example in a new query
tab, ready to run against your server. For an example from a shell
session, the tab also gets the context document the session set with
`\context`.

The examples use the made-up `library` database, so build it first by
following [Your first database](first-database.md), or change the names
to your own data.

## Browsing data

The **Browse** page shows your databases and their collections as a
tree, the documents of the collection you pick, and a preview of the
document you pick. Studio shows only the actions you may take; the
server checks each one again.

The collection and the preview each have a bar across the top, like a
query tab's toolbar. On the left is where you are: the path, whose
steps you can click to go up, with what the collection holds, or the
document's name. On the right are the frequent actions as buttons, with
the main one filled: **Query**, **New collection** and **Upload** for a
collection (New collection at the top of a database, which holds only
collections), and **Query** and **Edit** for a document (**Open** for a
stylesheet or a stored query, **Download** for a file Studio cannot
open). Everything else, such as New document, Upload folder, Back up,
Compact, Check indexes, Download, Delete and Drop, is in the **⋯** menu next to them,
which lists what the right-click menu does.

Right-click a database, a collection or a document for everything you can
do with it. For a document:

- **Query this document** opens a new tab with the document as the
  context;
- **Use as query context** makes it the context of the tab you have open;
- **Bind to `$doc` in a new query** opens a tab that starts with
  `let $doc := doc("library/books/catalog.xml")`;
- **Edit as XML** opens it in a document tab of the workbench (see
  below). A double-click does the same, for documents, schemas and
  stylesheets alike; a stylesheet's tab can also run it. A document
  over 16 MB stays in the preview; download it instead;
- **Copy path**, **Download** and **Delete**. Delete asks first, and
  cannot be undone.

**New document** in a collection makes a document there, of any kind
Studio edits, with the kinds of a project's New file: XML, an XSLT
stylesheet or a schema is stored as XML, and an XQuery or XPath file
exactly as written, as a binary resource. It opens in a tab right away.

**Upload** in a collection stores files from your computer: XML
documents, schemas (`.xsd`, `.rng`, `.sch`) and stylesheets (`.xsl`,
`.xslt`) as XML, and XQuery and XPath files (`.xq`, `.xqm`, `.xquery`,
`.xpath` and the like) exactly as written, as binary resources.

You can also drag files from your computer anywhere onto a collection's
table: they are stored as Upload stores them. A folder dragged there is
imported as Upload folder imports one; several folders dropped together
keep their names as sub-collections.

**Upload folder** in a collection imports a whole folder from your
computer into it, as `urdr import` does: the folder's files go straight
into the collection, and each sub-folder becomes a sub-collection of the
same name, created if it is missing. It stores the same kinds of files
as Upload and skips the rest. Documents that exist are replaced, so
uploading the folder again after editing the files brings the collection
up to date. While it runs, Studio counts the files stored; **Stop** ends
it after the file being sent, and the documents stored so far stay. At
the end it says how many documents it stored, how many collections it
created, what it skipped and which files failed, such as a document that
is not well-formed. A big folder (16 MB of XML or more) is imported in
bulk mode, as the shell does (decision `bulk-import`).

When it skipped other files, such as facsimile images or PDFs, the
message offers **Store the N skipped files too**: that stores just
those, exactly as they are, as binary resources, as `urdr import --all`
does (decision `import-all-files`). Hidden files (names starting with
`.`) are never stored, and the `__contents__.xml` files of an eXist-db
backup are always left out, so a backup folder uploads as it is.

A folder that `urdr export` or Studio's Export wrote comes back as it was
exported: the stored names, kinds and index declarations in its
`urdr-export.json` are used, and the message says how many full-text and
range indexes it declared.

### What's in a collection

**What's in this collection** (or **database**), in its menu, lists every
element its documents use, how often and in how many documents, with its
attributes. Every document is read for it, so it takes a while in a big
collection; **Stop** ends it.

Click an element for more: each of its attributes opens to its values,
the most used first, and **Text** to what the element says where it holds
no other element. A click on a value opens the query that finds it, and
**Find all** the query for every such element.

A rare name or value that differs from a common one by a letter, by case
or by punctuation is marked, such as `perName` with *Perhaps persName?*.
It is a hint, not an error: both spellings may be meant.

### Exporting a database or a collection

**Export to folder…** in the menu of a database or a collection writes
it out as plain files, exactly as `urdr export` does (decision
`studio-export`): every collection a folder, every XML document a file
with its bytes as stored, every binary resource a file, names a file
cannot hold written another way, and last `urdr-export.json`, which lists
every stored name and the collections' full-text and range indexes.
Everything is read at one moment, even while others write. Pick a new or
empty folder; Studio refuses one with anything in it, and never
overwrites a file. Chrome, Edge and the desktop app can write into a
folder.

Firefox and Safari cannot, so there the item is **Export as zip**: the
same files, in a zip file named after the database (and collection) that
the browser downloads. Unpacked, it is the export's folder. The zip is
built in the browser's memory and can hold up to 4 GB; for a larger
export use Chrome or Edge, or `urdr export`.

Either way, Upload folder, `urdr import FOLDER DATABASE /`, or the
TypeScript client's `importPath` brings it back. Only what you may read
is exported. Users, roles and grants are not part of an export.

### Stored XQuery and XPath files

A binary resource has no content type, so Studio goes by two things.
How it was stored decides whether it is XML: a schema or stylesheet
stored as XML always opens as XML, whatever its name. For a binary
resource, the name decides: one ending in an XQuery or XPath extension
is shown as **XQuery** or **XPath** in the listing, previewed, and
opened by **Open in editor** (in its right-click menu, as **Open**
above its preview, or with a double-click). It opens in a query tab
that runs it like any query and has a **Save** button (Ctrl+S or ⌘S)
that stores the text back as it is. As for documents, a copper dot
marks unsaved changes, Studio asks before replacing someone else's
newer version, and the tab is read only if you may only read it. A file
whose bytes are not UTF-8 text does not open; download it instead.

Renaming a file does not change how it was stored. A schema saved as
`letters.xq` from a project is an XQuery file, and is stored as a binary
resource; a schema uploaded as XML stays XML.

## Editing documents

**Edit as XML**, in a document's right-click menu or as **Edit** above
its preview, opens the document in a tab of the query workbench, next to
your query tabs. If it is open already, Studio switches to its tab.

- As you type, Studio checks that the text is well-formed XML: every tag
  closed and nested right, attributes quoted. The first mistake is
  underlined, and **Problems** below the editor says what and where;
  click the line to jump to it.
- Once the text is well-formed, the server checks it against the
  schemas it names, in XML Schema, RELAX NG (with the Schematron rules a
  grammar such as TEI's `tei_all.rng` carries), Schematron or a DTD: an
  `xml-model` processing instruction, an `xsi:schemaLocation` or
  `xsi:noNamespaceSchemaLocation` attribute, or a `<!DOCTYPE>`, pointing
  at a schema stored in Urðr or on a site the administrator lists, which
  the server downloads once ([Which schema is used](validation.md#which-schema-is-used)).
  A path such as `../schemas/letters.xsd` is relative to the document,
  and `/archive/schemas/letters.xsd` names a schema in any database.
  Schema errors are listed in **Problems** with the rule they break,
  Schematron advice as warnings, and the state above the editor reads
  **Valid** when there are no errors. If no
  schema was checked, it reads **Well-formed** and says why, for example
  that the document names no schema or that it is not stored.
- Studio also checks the document's ids and the references to them, with
  no schema needed. An `xml:id`, or an attribute the document's own DTD
  declares `ID`, must be a name (a letter or `_` first, no spaces or
  `:`) and must not be used twice. Each id in an attribute the DTD
  declares `IDREF` or `IDREFS` must belong to some element. In TEI, and
  in documents without a namespace, each `#name` in a pointer attribute
  such as `target`, `ref`, `corresp`, `who` or `ana` must be the
  `xml:id` of an element in the same document. Pointers into other
  documents (`persons.xml#p1`) and other forms are not checked. These
  show in **Problems** as **References**. A missing pointer target is a
  warning, since the document may still be valid against its schema;
  the other findings are errors. Studio does not read an external DTD,
  so if the document has one, a missing IDREF target is only a warning.
  When the server validates the document against its DTD, it checks the
  DTD's ids and IDREFs itself, and Studio leaves those to it so nothing
  is listed twice. RELAX NG checks only that ids look right, not that
  references reach them, so Studio still checks those.
  Stylesheet tabs are not checked this way.
- **Quick fixes.** Under a schema problem in **Problems**, and in the
  card that pointing at its mark shows, Studio offers the fixes the
  schema allows there: add the required attributes a start tag lacks;
  change an element its parent does not allow to one it does (those the
  message names first, then the closest names); change a value to one
  the attribute takes; remove or rename an attribute the element does
  not allow. Click one to apply it; Undo takes it back. They come from
  the schema's outline, so they need a schema Studio could read.
- As you type, Studio suggests element names after `<`, attributes in a
  tag and attribute values. When the document names its schema (as for
  the schema check above, in XML Schema or RELAX NG's XML syntax), the
  suggestions are what the schema allows: under an element, the children
  it may have, written with the prefixes the document declares; on it,
  its attributes, the required ones marked; and the values the schema
  lists. Studio reads the schema again when it changes. Without a
  schema, and for what a schema leaves open, the suggestions come from
  the names the document already uses: under an element, the children
  that other elements of that name have. Closing tags are offered after
  `</`. In an attribute that refers to ids, the suggestions are the ids
  the document has, as `#id` in a TEI pointer, each with the element
  that has it.
- **In a stylesheet**, the `xsl:` elements, attributes and values come
  from the XSLT 3.0 schema that ships with Studio. Inside templates come
  the elements the stylesheet writes, from a schema picked by the
  namespaces it writes in: TEI (`tei_all`) and HTML ship with Studio, and
  HTML in no namespace counts when the stylesheet has
  `<xsl:output method="html"/>` or uses HTML's names. Inside a `<p>` you
  get what the schema allows in a `<p>`, plus the instructions; the
  schema cannot know where a template's output ends up. In `select`,
  `test`, `match` and the other attributes that hold XPath, and in the
  `{…}` of attribute value templates, Studio suggests the functions
  (XPath's, XSLT's and the stylesheet's own), after `$` the variables
  and parameters in scope, and the elements and attributes of the
  documents it reads, first those that can stand in that place.
  `xsl:call-template name="…"` suggests the named templates, and
  `mode="…"` the modes. Names declared in included and imported
  stylesheets are suggested too. While you type a call, a box shows its
  arguments (Ctrl+Shift+Space opens it). All of this works without a
  server.
- **In a query**, the functions and variables of the modules it imports
  are suggested too.
- **Your own schemas for stylesheets.** If your edition has its own TEI
  customisation, choose **Schemas…** in the menu of a project's
  stylesheet tab and pick a schema file of the project (`.rng`, `.rnc`,
  `.xsd` or `.odd`) for the TEI namespace, or for any other the
  stylesheet uses. Suggestions, hover cards and the check of names then
  follow it instead of the TEI and HTML that come with Studio. The choice
  counts for every stylesheet of the project.
- **Format** (Shift+Alt+F, or Ctrl+Shift+P with Oxygen's keys) puts
  each element of element-only content on its own line, indented. Text,
  mixed content such as `<p>Dear <name>Ada</name>,</p>`, `xsl:text`,
  CDATA and elements with `xml:space="preserve"` keep every character,
  since a line break there would change the text. When the document
  names its schema, an element the schema lets hold text, such as a TEI
  `<p>`, is kept as written even while it holds only elements. Undo
  takes it back.
- **Save** (Ctrl+S) stores the text. Studio does not save a document that
  is not well-formed. If someone saved or deleted the document since you
  opened it, the server refuses the save, and Studio asks before it
  replaces their version. **Compare…** shows both side by side first (see
  [When someone else changed it](#when-someone-else-changed-it)).
- A copper dot on the tab marks unsaved changes. They stay in your
  browser between visits, for documents up to 1 MB, and closing the tab
  asks first.
- If you may only read the document, the tab is read only.

The server stores what the document means, not every keystroke: it
writes attributes with double quotes, drops spaces inside tags and after
the last element, and stores character references such as `&#x41;` in
text as the character itself. Entity references such as `&eacute;`,
comments, processing instructions, CDATA sections and whitespace in the
text stay as you wrote them.

### When someone else changed it

**Compare…** shows what is stored now at the left, and your version, which
will be saved, at the right. What only they changed is already in your
version. Where you both changed the same lines, yours stand, and Studio
names the lines. The arrow between the two takes theirs in one place, and
you can type in your version. **Save your version** stores what the right
side shows; if the document changed once more meanwhile, Studio asks
again.

**Compare with the stored document**, in the tab's **⋯** menu, shows your
unsaved changes the same way. A project's file saved over a document that
changed can be compared too; there Studio does not know what each of you
changed, so it shows the two as they are.

## Running XSLT stylesheets

A stylesheet is a recipe that turns one XML document into another, such
as a TEI letter into a web page. Studio runs stylesheets on the server,
next to the data, in stylesheet tabs of the query workbench.

- **+** above the editor offers the same kinds as a project's New file.
  **XQuery**, **XPath** and **XSLT stylesheet** open a new tab at once, as
  in VS Code, to be saved later. **XML document**, **RELAX NG schema**,
  **Schematron schema** and **XML Schema** need a place: with a project
  open they open its **New file** with that kind picked, and without one
  **New document**, which asks for the database and collection too (a
  collection that does not exist yet is made) and
  stores the document there. A tab's language is on the right of the
  status line: a tab opened as XQuery stays XQuery 3.1 until you paste or
  type a stylesheet, which makes it XSLT 3.0 by itself. Pick the language
  there (XQuery 3.1, XPath 3.1 or XSLT 3.0) to set it yourself; from then
  on the tab keeps it, whatever you type. While there are more tabs than
  fit, a small chevron at either end of the tab bar scrolls them; the
  wheel and a trackpad do too. An empty tab picked as XSLT 3.0 gets a stylesheet that copies its
  source unchanged, to start from, as does *New stylesheet* in the
  search. Studio keeps the tab in your browser like a query.
- **Open as stylesheet**, in the right-click menu of a stored `.xsl` or
  `.xslt` document, opens it in a tab that can also be saved. It runs as
  if stored where it is, so `xsl:import`, `xsl:include` and relative
  `doc()` paths find the documents next to it. **Edit as XML** on any
  stored stylesheet does the same.
- **Transform with XSLT**, in an XML document's right-click menu, opens a
  new stylesheet tab with that document as its source.
- Above the editor, **Source** picks the stored document to transform,
  or an open XML tab: then its text is sent as it is now, saved or not,
  read as if stored where its document is.
  **Parameters** sets the stylesheet's top-level `xsl:param` values, one
  `name = value` per line (each value is a string), an initial
  template for stylesheets that start from one instead of a source, or
  an initial mode to apply templates in instead of the default mode (one
  or the other, not both), and
  **Check xsl:assert**: assertions are skipped unless you tick it, as the
  XSLT specification asks; ticked, a false one stops the run with
  `XTMM9001`. **Timeout** limits the run and **Cores** says how many
  processor cores it may use, as for queries.
  For a stylesheet of a project, the source and the parameters are kept
  in the project's settings, and are there again when you open the
  stylesheet, also from a zip or on another computer. So don't put a
  password in a parameter of a project you share.
- **Run** (Ctrl+Enter) runs it. **Results** lists the principal result
  first, then each `xsl:result-document` by its `href`, with its output
  method and size. Copy or download each one; an HTML result has
  **Preview**, which shows the page as a browser would: its styles,
  images and fonts load, from the web too, and from the project or the
  database when the page names them by a relative address (read next to
  the source document). Its scripts do not run (decision `preview-page`)
  unless you click **Allow scripts in this preview**, which lasts until
  you close that preview. They can't reach Studio or your login, but
  they can send what the page shows to a website, so allow them only for
  stylesheets you trust. Scripts the page loads from the web stay off,
  and the desktop app does not offer this. While a result is previewed, the stylesheet
  runs again a moment after you edit it, its Source tab or a project
  file, and the page follows, keeping its scroll; a run that fails then
  leaves the page as it was and lists its error under **Messages**.
  **Show source** turns the preview and its refreshing off. Nothing is
  stored. Errors such as `XTSE0010` are listed under **Messages**, and
  Esc cancels a long run.
- **Preview with its stylesheet**, in the right-click menu of an XML
  tab whose document starts with an
  `<?xml-stylesheet type="text/xsl" href="…"?>` instruction, opens the
  stylesheet it names (a project file or a stored document, found
  relative to the document), with the XML tab as its Source, runs it and
  previews the page. Older servers do not let Studio show web styles in
  the preview; there the page is shown without them.
- What the stylesheet says with `xsl:message`, and the text of a failed
  `xsl:assert`, is listed under **Messages** too, in the order it said
  it, with a count on the tab. When a run stops, its messages are listed
  under the error, so a `terminate="yes"` message tells you why. Each run
  replaces the last run's messages. A warning a mode asks for with
  `warning-on-no-match` or `warning-on-multiple-match` is listed there
  too, labelled **mode warning**.
- A schema is not a stylesheet. When the tab holds an XML Schema
  (`xs:schema`), a RELAX NG grammar or a Schematron schema, **Run** does
  not send it and **Messages** says so: a schema checks documents rather
  than transforming them. Store it in the database and point documents to
  it, or use **Check against schema…**
  ([Checking documents against their schema](#checking-documents-against-their-schema)).

### Running stylesheets without a server

While you are not logged in, as in the offline app, **Run** in a
stylesheet tab runs it in your browser, with the same XSLT processor
the server uses, so the outputs, messages and error codes are the same.
The status line says *in this browser*.

- **Files come from the project.** `xsl:include`, `xsl:import` and
  `doc()` read the open project's files, relative to the stylesheet's
  place in the project; a web address is downloaded over https, as
  schemas are. A file that is not there is named under **Messages**, for
  example *names.xsl is not in the project*.
- **Source** is an open XML tab, read as it is now, saved or not. A
  document stored on a server needs a login; so does a stylesheet that
  reads `collection()` or uses an `xsl:use-package`, which find nothing
  offline.
- **Timeout** and **Cancel** (Esc) stop the run as on the server.
- Once you log in, **Run** asks the server again, which also reads
  stored documents.

## Checking documents against their schema

**Check against schema…**, in the right-click menu of a document,
collection or database in Browse, checks stored documents without
opening them. For a collection it checks every XML document in it, and
in its sub-collections unless you untick **Include sub-collections**.
Each document is checked against the schema it names, as in the editor,
or against the schema you type in **Schema**, such as
`/archive/schemas/letters.xsd`. The list shows each document as valid,
invalid with its issues and their lines, or not checked with the
reason; **Only show problems** hides the valid ones and **Open** takes a
document to the editor. Studio reads each document and sends it to the
server's checker a few at a time, so a collection of thousands takes a
while; **Cancel** stops it. Nothing is changed.

### Schema sites

A document can name its schema by a web address, such as TEI's
`https://tei-c.org/release/xml/tei/custom/schema/relaxng/tei_all.rng`.
The server downloads it once and keeps the copy, but only from sites on
its list ([Schemas on the web](validation.md#schemas-on-the-web)).
Administrators manage the list under **Settings › Schema sites**: **Add
site** takes a site such as `tei-c.org` or `*.example.org` (every
subdomain), and it applies at once, for every user and client. Sites
set in the server's configuration (`urdr.toml` or
`--allow-schema-host`) are listed as **Server configuration** and can
only be changed there. **Downloaded schemas** lists the copies the server
keeps; **Refresh** downloads one again, **Refresh all** every one, and
the bin removes a copy, so the next check downloads it again. A copy
downloaded over plain `http:` is marked **plain http**: it may have been
changed on the way. Even a listed site is never reached when its name
leads inside the server's own network.

When a document names its schema with a plain `http://` address, as
most TEI documents do, Studio asks before the server downloads it, and
explains why plain http is risky: **Allow for this project** or **Don't
allow**. It asks once per project and keeps the answer in the project,
which you can change in the project's **Edit** dialog; without a
project open, it asks once per visit ([Plain http](validation.md#schemas-on-the-web)).

### Folders and hosts

A query can read files and fetch from the web only where the server
allows it ([Sandbox](security.md#sandbox-what-queries-can-reach)).
Administrators see and change that under **Settings › Folders and
hosts**, on a server of protocol 1.15 or later:

- **Open folder** takes a folder on the server. It must exist and lie
  under a *folder root*, which only the server's configuration names
  (`--allow-folder-root`, or `folder_roots` under `[sandbox]` in
  `urdr.toml`); the dialog starts at the root and names it. Folders open
  read only; tick **Let queries write here too** to let queries create,
  change, move and delete files there. **Allow writing** and **Make read
  only** change it later, and **×** closes the folder again.
- **Open host** takes a host such as `api.example.org` or
  `*.example.org` (every subdomain), optionally with `:PORT`; **×**
  closes it.
- Folders and hosts set in the server's configuration are listed as
  **Server configuration** and can only be changed there. Without a
  folder root, **Open folder** is off and the page says how to add one.

Changes apply at once, for every user and client, and the server keeps
them. Users still need the `files` grant to use a folder and the
`network` grant to use a host (**Users**, server rights).

### Limits

A query or stylesheet runs a long loop on several cores of the server,
up to a number the server sets ([Changing the threads of a
query](security.md#changing-the-threads-of-a-query-while-the-server-runs)).
Administrators see and change that number under **Settings › Limits**,
on a server of protocol 1.17 or later:

- **Cores one query may use** offers **Default** (the machine's cores,
  up to 4) and 1, 2, 4, 8, 16, 32 and 64. The choice holds at once, for
  every user and client, and the server keeps it when it restarts.
  Queries already running keep the number they started with.
- A tab can still ask for fewer with its own **Cores** picker, never
  for more.
- A number set in the server's configuration (`query_cores` in
  `urdr.toml`, or `--max-query-cores`) holds over the one set here. The
  page then shows it without a picker, and says so; a number set here
  earlier is listed below it with **Forget it**.

It does not change how much memory all queries together may hold; that
follows from the cores they share, which only the server's
configuration sets.

## Indexes

**Settings › Indexes** lists each collection of a database with its value
index, full-text indexes and range indexes. Pick a collection to see
their definitions. With `manage` on the collection you can:

- **New full-text index** and **New range index**: declare one. A range
  index names its target nodes (`//entry`) and one or more keys, each an
  expression from the target node (`@date`), a type, and for text an
  optional collation. A full-text index can also file Czech and Latin
  words under their lemmas, so `ft:search` with the `lemma` option uses
  it (see [Full-text search](full-text.md)); this needs a server of 0.4.0
  or later. The server builds it for the stored documents at
  once; a definition it refuses shows its message in the dialog.
- The bin icon on an index drops it.
- **Turn off** and **Turn on** switch the collection's value index. Off
  takes effect at once. On is built at once if you also manage the
  database; otherwise the server builds it once the database has been
  idle for five minutes, and the list shows it as **Deferred** until then.

**Defer for an import** and **Build now** are for big imports. Whoever
may write a collection can also defer its value index from Browse:
right-click the collection and pick **Defer value index for an
import…**, which works in Edit too. See [Indexes](indexes.md) for what
each kind of index does.

## Settings

The cog in the rail opens **Settings**. Its sections come in two groups:
what is yours (**My account**, **Studio**) and the server's (**Users**,
**Roles**, **Backups**, **Schema sites**, **Folders and hosts**,
**Limits**, **Indexes**). You see only the
sections you may use, and the server's group only in Manage (see
[Edit and Manage](#edit-and-manage)).

- **My account** shows who you are and on which server, your roles, and
  what you may do: each database you can open with your level on it (Read,
  Write or Manage, where Manage includes Write and Write includes Read),
  collections where you may do more, and the server-wide rights such as
  creating databases. If you may manage users, each line also says where it
  comes from: a role, or a grant of your own. Here you change your password
  and log out. **Create token…** makes a login token for a script, as the
  shell's `\token` does: set it as `URDR_TOKEN` for `urdr shell`, give it
  as `token` to a client, or send it as `Authorization: Bearer …` to the
  HTTP API. It lasts an hour, until your password changes or the server
  restarts; Studio shows it once, and **Revoke** ends it at once. A user
  holds at most 20 tokens, so a new one ends the oldest, which may be the
  one that keeps another tab signed in. Administrators also see their latest sign-ins from the
  server's log; the server keeps it in memory, so it starts empty after
  every restart.
- **Studio** holds the choices kept in this browser only: the theme, the
  saved servers (give one another colour, or forget it) and the query
  history.
- **Users** (for those who may manage users) lists everyone with their
  roles; a user with no role and no grant is marked **no access**, and
  administrators also see when each one last signed in since the server
  started. Click a user to manage them: each role is a switch, and the
  **Databases** table has a row for every database and for each collection
  with a grant. In it you pick the user's own level (None, Read, Write or
  Manage). Steps their roles already give are shaded green, since an own
  grant can only add to them, and **Result** shows what they end up with.
  **Grant on a collection** adds a row for one collection. Below, the
  server-wide rights are switches. **New user** asks for a name and a
  password, which Studio can generate for you to pass on, and the roles to
  start with.
- **Roles** lists each role with its members and what it allows, the
  built-in **admin** role first (it allows everything and cannot be
  changed). A role's panel adds and removes members, sets its level per
  database and collection in the same table, and switches its server-wide
  rights. **Duplicate** makes a new role with the same grants and no
  members.
- **Backups** lists the backups of the databases you manage, with when
  each was taken and its size; **Back up a database** makes one now (see
  [Backups](backups.md)). Administrators also **Restore** one as a new
  database, delete one, and copy one off the server and back (decision
  `backup-transfer`). The download button beside a backup writes its files
  into a new or empty folder you pick, as `urdr backup` does, in Chrome,
  Edge and the desktop app; Firefox and Safari download a zip holding that
  folder instead, of up to 4 GB. **Upload a backup** takes such a folder
  (unpack a zip first) and asks which database it is a backup of, the name
  in the folder's name to start with; the server keeps it as a backup of
  that database, which need not exist, and **Restore** makes a database
  from it. Files your system leaves in folders, such as `.DS_Store`, are
  skipped; anything else that is not part of a backup makes the upload
  stop, and the server keeps nothing of it.

## Logs

**Logs** is in the rail in Manage; in Edit, **Search Studio** › **Go to
Logs** opens it. The page lists every request Studio sent to the server since
you opened the page, except the checks made while you type: when, what it asked for, how long it took, and how
it ended. A query shows how many items it returned; a failure shows its
error code and message. **Failed** shows only the failures, **Download**
saves the list as text, and **Clear** empties it. Right-click a logged
query, or double-click it, to open it again in a new tab.

The list lives only in the page: Studio keeps the last 500 requests and
forgets them when you reload.

If you are an administrator, **Server** at the top of the page
switches to the server's own log: the logins and requests of every user
and every program connected to the server, with who sent each one and
from which address. A request to the HTTP API shows as the request
that does the same, with its method, path and status, such as
`GET /v1/databases → 200`. New requests show up while the page is open. The
server keeps its last 10,000 requests until it restarts, and can also
write them to a file (see
[`docs/server.md`](../server.md#request-log)). Your browser keeps
nothing of it.

**Metrics**, also for administrators, shows what the server has counted
since it started: how long it has run, how many connections are open,
how many requests came in and how many failed, and how much disk each
database takes, each as a card: the headline figures large, with bars
for the requests of each kind and the size of each database. A table lists each kind of request with how many there
were, how many failed, and how long they took: on average, for half of
them (the median) and for 95 in 100 (the 95th percentile). The figures
refresh every few seconds while the page shows. The same figures can go
to a monitoring system such as Prometheus (see
[`docs/server.md`](../server.md#metrics)).

## Right-click and the browser's menu

Studio's right-click menus replace the browser's own, everywhere in
Studio. On a database, a document, a tab or a logged request the menu
lists what you can do with it; in a text field it has **Cut**,
**Copy**, **Paste** and **Select all**; on selected text, **Copy**;
elsewhere, **Search Studio** and **New query**.

In the editor the menu adds what the tab does (**Run**, **Explain**, or
**Save** and **Format** for a document), **Copy query**, **Open a copy
in a new tab**, **Comment line**, **Find and replace** and **Go to
line**. Right-click the path inside `collection("…")` or `doc("…")` to
show it in Browse, copy it, or make the document the query's context. A
result item's menu copies that item or all of them. In Browse and on
Home, a database, collection or document can also be copied as a ready
`collection("…")` or `doc("…")` call, and a collection as a query. To reach the
browser's menu, for example to inspect the page, hold Shift while you
right-click, or pick **Open browser menu**, the last item of every
Studio menu: the next right-click then opens the browser's menu.

## The tab's toolbar

Every tab's toolbar follows the same order. On the left: where the text
lives (`database / path` for a stored file, which shows it in Browse;
**Project** and the path for a project file; *Unsaved query* or
*Unsaved stylesheet* for a tab kept only in Studio), then its state (the
check result, Read only, a schema's language), then the settings for
running it (Context, Variables, Source, Parameters, Output, Timeout,
Cores). On
the right: the **⋯** menu, at most two other buttons (Explain, Format,
Save or Save…), and last the one filled button for what the tab is for:
**Run** on a query or stylesheet, **Save** on a document or schema. A
project file is kept as you type, so it has no filled button. Buttons
are words; **⋯** is the only icon. **Save** always writes the file back
where it lives; **Save…** asks where, for a tab that lives nowhere yet;
putting a copy somewhere else is in **⋯**. A button that does not apply
to the kind of file is not shown; one that applies but cannot act now
(nothing to save, read only, no login) is greyed out, and its tooltip
says why.

## The tab's More menu

Every tab, whatever it edits, has a **⋯** (More) button at the start of
the toolbar's buttons, for what the toolbar has no room for. Save,
Format and Run stay on the toolbar. The menu starts with what the tab's
kind is for:

- a query: **Begin transaction…**;
- a project file: **Copy to database…**, or **Update the database
  copy** once it is linked;
- a stored XML document: **Query this document** (a new query with the
  document as its context) and **Transform with a new stylesheet** (a new
  stylesheet tab with the document as its source), and **Revert to the
  stored document** and **Compare with the stored document** while it has
  unsaved changes;
- a schema (`.rng`, `.sch` or `.xsd`): **Copy link for documents**, the
  `<?xml-model href="…"?>` line that makes a document checked against
  it; a stored schema is named as `/database/path`, so any document on
  the server can use the line as it is.

Then come **Find and replace**, **Go to line** and **Comment line**; then
**Duplicate tab** for a query or stylesheet kept only in Studio, **Copy
query** (or **Copy document**, **Copy stylesheet**), **Download** (the
text as a file, named after it), and for a file that lives somewhere
**Copy path**, **Show in Browse** and **Save a copy to project…**. A
query with results ends with **Copy all results**, **Download results**
and **Save results as CSV**.

## Back and Forward

The browser's **Back** and **Forward** buttons (and their keys and mouse
buttons) move through Studio: between its pages, the databases and
collections you opened in Browse, and the guide pages you read.
Previewing documents in one collection counts as one step. Studio keeps
where you are in the address, so a reload or a bookmark opens the same
place again after you log in. Query tabs are not steps: switch them with
the tab strip.

## Panels

Drag the gap between two panels to resize them: the list on the left,
the editor above the results, the preview beside a listing. A
double-click on the gap puts the panel back to its first size. Studio
keeps the sizes between visits; each page keeps its own width for the
list on the left.

## Keyboard shortcuts

| Keys | Does |
|------|------|
| Ctrl+K | Search Studio |
| Ctrl+. or Ctrl+Space | Show suggestions for where the cursor is (⌘. on a Mac) |
| Tab or Enter | Take the highlighted suggestion |
| Ctrl+E | Expand an Emmet abbreviation, such as `div[type=letter]>p*2` |
| Ctrl+/ | Comment the line out, or back in |
| Alt+↑ / Alt+↓ | Move the line up or down |
| Shift+Alt+↑ / Shift+Alt+↓ | Copy the line up or down |
| Ctrl+Shift+K | Delete the line |
| Ctrl+L | Select the line |
| Ctrl+D | Select the next match too |
| Ctrl+Shift+L | Select every match |
| Alt+click, Ctrl+Alt+↑ / ↓ | Add a cursor |
| Shift+Alt+drag | Select a column |
| Ctrl+F, Ctrl+H | Find, and find and replace (⌥⌘F on a Mac) |
| Ctrl+Shift+F | Search in many files (⇧⌘F on a Mac) |
| Ctrl+G | Go to a line (Ctrl+G on a Mac too) |
| Ctrl+Enter | Run the query or stylesheet |
| Ctrl+S | Save the document |
| Shift+Alt+F | Format the document |
| Shift+Alt+N | Tag the name at the cursor from the register |
| Shift+Ctrl+Enter | Explain the query |
| Esc | Cancel a running query or stylesheet, or close a menu |
| Shift+right-click | Open the browser's own menu |

On a Mac, use ⌘ for Ctrl. The editor keys are the ones VS Code uses.
While the cursor is in the editor, the editor takes the keys the
browser also uses, such as Ctrl+D and Ctrl+F; elsewhere the browser
keeps them. Ctrl+W, Ctrl+T and Ctrl+Tab always stay the browser's.

### Keys like Oxygen or XMLSpy

If your fingers know another XML editor, pick its keys under
**Settings > Studio > Keys**, or type "Keys" in Ctrl+K. Studio keeps the
choice in this browser. The editor's right-click menu always shows the
key each action has now.

| Action | Studio | Oxygen | XMLSpy |
|--------|--------|--------|--------|
| Surround with tags… | menu | Ctrl+E | menu |
| Surround with the last tag | menu | Ctrl+/ | menu |
| Delete element tags | menu | Alt+Shift+X (⌘⌥X) | menu |
| Split element | menu | Alt+Shift+D (⌃⌥D) | menu |
| Join elements | menu | Alt+Shift+J (⌘⌥J) | menu |
| Rename element, rename name | F2 | F2 | F2 |
| Select element | menu | menu | menu |
| Go to matching tag | Ctrl+Shift+\ | Ctrl+Shift+\ | Ctrl+Shift+\ |
| Go to id, go to definition | F12 | F12 | F12 |
| Find pointers to id, find references | Shift+F12 | Shift+F12 | Shift+F12 |
| Comment the line | Ctrl+/ | Ctrl+Shift+, | Ctrl+/ |
| Format | Shift+Alt+F | Ctrl+Shift+P | Shift+Alt+F |
| Go to a line | Ctrl+G | Ctrl+L | Ctrl+G |
| Check the document now, show problems | | | F7, F8 |
| Run the query or stylesheet | Ctrl+Enter | Ctrl+Enter | F10 |
| Move the line up or down | Alt+↑ / ↓ | Ctrl+Alt+↑ / ↓ | Alt+↑ / ↓ |
| Copy the line up or down | Shift+Alt+↑ / ↓ | Ctrl+Shift+↑ / ↓ | Shift+Alt+↑ / ↓ |

On a Mac, ⌘ stands for Ctrl, except where the table says otherwise.
Keys a preset does not use keep Studio's meaning, so Ctrl+Enter runs
and Ctrl+S saves with every preset. With Oxygen's keys, Ctrl+E surrounds
with tags instead of expanding Emmet. The browser keeps a few keys for
itself whatever the preset (Ctrl+W, Ctrl+T, Ctrl+N and, in some browsers,
Ctrl+Shift+P); the actions stay in the right-click menu.

### Working with elements

In a document or stylesheet tab, the right-click menu has these
actions:

- **Surround with tags…** wraps the selection in an element. The list
  shows the elements the schema allows there: first those that may also
  hold what you selected (its elements and any text), then the others
  allowed there. Without a schema, it lists the names the document
  already uses. Type to narrow the list, or type a name that is not
  listed, with attributes if you like, such as `hi rend="italic"`. An
  element's required attributes are added with empty values, and the
  cursor goes into the first. The selected text is wrapped as it is.
- **Surround with the last tag** wraps with the element used last.
- **Tag from the register…** (Shift+Alt+N) tags a name and points it to
  the person or place it means (see
  [Names from a register](#names-from-a-register)).
- **Rename element** selects the start and end tag names, so what you
  type renames both.
- **Delete element tags** removes the tags around the cursor and keeps
  what was inside; an empty element goes entirely.
- **Split element** splits the element at the cursor in two. The second
  gets the first's attributes, except `xml:id` and `id`.
- **Join elements** joins the two elements on either side of the
  cursor, when they have the same name and attributes.
- **Select element** selects the element around the cursor, tags and
  all; again, the element around that.
- **Go to matching tag** (Ctrl+Shift+\) jumps from a start tag to its
  end tag and back; elsewhere, to the start tag of the element the
  cursor is in.
- **Copy XPath** copies the path of elements to the cursor, such as
  `/TEI/text/body/div[2]/p[3]`. The status line shows the same path
  while the cursor is in an element; click it to copy it too. A
  position is given where the parent has more than one child of that
  name.

### Names from a register

A register is a TEI file that lists people, places or organisations, each
with an `xml:id`:

```xml
<person xml:id="zofie">
  <persName><forename>Žofie</forename> <surname>Nováková</surname></persName>
  <birth when="1871"/>
</person>
```

To tag a name in a document, put the cursor in it, or select it when it is
several words, and press Shift+Alt+N. Studio looks up what the text says,
also in an inflected form (*Žofii*) and without its accents, and lists the
entries that fit, with their years or notes to tell namesakes apart. Enter
takes the highlighted one:

```xml
<persName ref="../registers/people.xml#zofie">Žofii</persName>
```

A person is tagged as `persName`, a place as `placeName` and an
organisation as `orgName`. On a name that is tagged already, only its
`ref` changes.

The first time, Studio asks where your registers are; **Registers…** at the
foot of the list changes it later. A register is a stored document, a whole
collection, or a file of the project, and there can be several. You also
choose what `ref` holds: the register's address and the id, as above, the
id alone (`#zofie`), or a prefix of your own and the id (`psn:zofie`). A
project keeps this with its settings, so it travels with the project's
folder or zip file; without a project, your browser keeps it for each
database.

### Ids, pointers and XPath

In a TEI document, `xml:id="p1"` names an element and `#p1` in an
attribute such as `ref`, `target` or `corresp` points to it (and in any
document, an IDREF its DTD declares). In the right-click menu:

- **Go to id** (F12), on a pointer, goes to the element with that id.
  A pointer into another document, such as `persons.xml#p1`, opens that
  document, found next to the one you are editing (in the same project
  folder, or in the same database collection), at the element with the
  id.
- **Find pointers to id** (Shift+F12), on an id or a pointer, lists
  every pointer to it under **Found**, beside **Problems** below the
  editor. Click one to go to it.
- **Rename element** (F2), on an id or a pointer, selects the id and
  every pointer to it, so what you type renames them all. On a name a
  stylesheet or query declares it renames that instead
  ([Definitions, references and the Outline](#definitions-references-and-the-outline)).
- **Evaluate XPath…** opens **Found** with a field for an XPath
  expression. Press Enter to evaluate it on the text as it is now, saved
  or not; it needs no server. Names without a prefix are in the
  document's own namespace, as in Oxygen, so `//persName` finds TEI
  names; the root element's prefixes, and `tei:` in a TEI document, can
  be used too. Each node found is listed by its path, such as
  `/TEI/text/body/p[2]/persName`, with the start of its text; click it
  to go there. A number or a string is listed as its value. The first
  500 are listed, with the count of all.

The ids Studio checks, and suggests after `#`, are described under
[Editing documents](#editing-documents); pointers into other
documents (`persons.xml#p1`) are not followed yet.

### Definitions, references and the Outline

In a stylesheet or XQuery tab, the names a module declares link to
where they are used, in it and in the modules a stylesheet includes or
imports, or a query imports with `import module … at`, and theirs in
turn. That covers named templates,
functions, global and local variables and parameters, modes, keys and
attribute sets in XSLT, and functions and variables in XQuery. In the
right-click menu:

- **Go to definition** (F12), on a function call, a `$variable`, a
  `call-template` name, a mode, a `key('…')` or an attribute set, goes
  to its declaration, opening the module it is in if it is another. A
  name declared more than once, such as a mode's templates, is listed
  under **Found** too.
- **Find references** (Shift+F12), on a name or its declaration, lists
  its declaration and every use under **Found**, with the module each
  is in when it is not this one. Click one to go to it.
- **Show outline** opens the **Outline** tab below the editor: the
  templates, functions, global variables and parameters, modes, keys
  and attribute sets of this module, in order. Click one to go to it.
- **Rename name…** (F2), on a variable, parameter or function, and in a
  stylesheet also a template, mode, key or attribute set, renames it
  everywhere: in this file, the modules it includes or imports, and the
  files of the same project or database that include or import it. A
  variable changes only where that variable is meant, not where another
  one has the same name. Each changed file opens in a tab, where you can
  look at the change and undo it; stored ones are not saved until you
  save them. A rename that would change what the stylesheet or query
  does is refused, with the reason.

Point at a function or variable in a query, or at a name or an `xsl:`
instruction in a stylesheet, to see what it is, its arguments and types,
and where it is declared. For a function of your own, the card also
shows the comment before it, in a query one written `(:~ … :)`:

```xquery
(:~ How often a word occurs.
 : @param $text where to look
 : @param $word the word to count :)
declare function local:often($text as xs:string, $word as xs:string) as xs:integer {
  count(tokenize($text)[. = $word])
};
```

While you type a function call, a box above the cursor shows its
arguments, with the one you are writing in bold. **Ctrl+Shift+Space**
opens it again, and **Esc** closes it.

Studio marks names in a stylesheet that are not declared, and element
and attribute names in XPath that the schema doesn't have, with the name
you likely meant. Nothing is said of a name that a stylesheet including
this one declares. A variable or parameter that nothing uses is faded.
**Ctrl+.** offers the fixes: change the name, declare it, or remove what
is unused.

Included and imported modules are read from the open tabs as they are
now, saved or not, else from the project (for a project file) or from
the database (for a stored stylesheet or query, which needs a login).
An `href` or `at` is resolved against the tab's own file or document; in
a tab that is neither, against the project's top folder. A query's
`at "/database/path"` is that stored module from any tab, as when the
query runs.

### XPath colours

In XSLT and Schematron, the XPath in attributes such as `select`,
`test`, `match` and `context` is coloured as XPath, and so is the
`{…}` of an attribute value template in a stylesheet, also in text where
`expand-text="yes"` is on.

In the editor, typing a quote or a bracket adds its closing partner,
and with text selected it wraps the selection instead; Backspace
between an empty pair removes both. Renaming an opening tag renames its
closing tag with it.
