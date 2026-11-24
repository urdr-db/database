# Urðr Studio design language

The reference for Studio's look (decision `studio-design`). The approved mockups are on the design canvas "Urdr Studio design"; this page holds the values code must use.

## Principles

- **Flat surfaces, rare glass.** No gradients, shadows or raised effects in the interface. Frosted glass (translucent fill, blur, a soft `float` shadow and, being rounded, no border) only for what floats over content: menus, drop-down lists, popovers, dialogs, result ribbons, toasts, the command palette. Whatever floats is drawn in a portal on the page's body, since a backdrop blur inside a parent that clips or blurs shows nothing behind it; and the stylesheet writes only `backdrop-filter`, leaving the `-webkit-` copy to the build (`npm run check-css` fails on both).
- **Illustration only where there is room.** The phthalo illustration appears only on the login screen's left half, the desktop app's splash screen and empty states. On the login and splash screens it is marbled ink (`Ink.tsx`), in the viridian of the design references: a near-black ground, dark ink, green bands with deep blue pools inside them, and fine combed hairs that follow the ink's flow; never mint or cyan. The ink drifts slowly to the right and changes shape slowly. A click gently turns the curves around it and a drag pulls them along its path, curling them on either side as in marbling; the ink eases into the change and drifts back over a few seconds. Moving the pointer without pressing does nothing. It is drawn on the GPU in two passes (the shapes at a quarter of the resolution, then the hairs), at most 30 frames a second while nothing is pulled; on a slow machine it draws fewer pixels and samples, and if even that is too slow it stops drifting and draws only while a press or drag settles. With reduced motion one still frame is drawn and presses do nothing; without WebGL2 a still glow of the same colours shows.
- **Colour marks, it does not fill.** Phthalo green marks what is selected or what runs. Copper marks, sparingly, what needs a glance: unsaved, counts, the current line, "last used". Selected rows and tree nodes get a phthalo `tint` that is clearly stronger than hover; the current page in the rail gets the neutral `hover` wash.
- **Inset panels.** Each area is a panel with a hairline border and 10 px corners on a slightly darker window, 6 px apart. Panels separate themselves; few lines inside them.
- **No coloured border on a rounded box.** A coloured line never sits on a rounded corner. A rounded item (a selected row, a plan step, a colour swatch, a project card, a list entry, a matched tag) is marked by its fill, never by a coloured border, a ring or an accent bar along one edge; a picked swatch shows its check. Controls keep their neutral hairline (`border`). Focus is the one exception, and it has no glow: a focused field (a text field, text area, drop-down, the search and filter boxes) shows it by its own hairline turning green (`focus-border`), and anything else focused (a button, a tab, a row, a check box) gets a 1 px ring in the same green (`focus-line`). Where an input sits inside a field box with an icon or shortcut (the title-bar search, the Guides filter), only the box's border turns green, never the input inside it. Otherwise only a box that is never rounded may carry a coloured line, such as the results tabs' underline. `npm run check-css` fails on a border, outline or box-shadow ring in any other colour; a line on a square box says so with a comment containing "square".
- **Readable code.** Code and documents sit on solid surfaces, never on glass, and are always highlighted.

## Colour tokens

| Token | Light | Dark | Use |
| --- | --- | --- | --- |
| `bg` | `#F1F3F1` | `#09100D` | window, tab strip |
| `surface` | `#FCFDFC` | `#101915` | panels, inputs |
| `border` | `#DEE4DF` | `#1B2823` | panel and control borders |
| `strong` | `#C9D3CC` | `#283832` | tab dividers |
| `hover` | `#E3E9E5` | `#16221D` | chips, hover |
| `line` | `#F1F4F2` | `#131E1A` | cards, plan steps |
| `text` | `#0E1915` | `#E4EDE8` | text |
| `muted` | `#52605A` | `#9AADA5` | secondary text |
| `faint` | `#67746E` | `#82958D` | line numbers, rail icons |
| `selected` | `rgba(14,25,21,.05)` | `rgba(255,255,255,.06)` | row hover |
| `tint` | `rgba(15,92,76,.13)` | `rgba(23,120,95,.30)` | selected rows and tree nodes |
| `text-selection` | `rgba(15,92,76,.30)` | `rgba(76,201,164,.36)` | selected text in the editor, drawn under the text |
| `active-line` | `rgba(14,25,21,.035)` | `rgba(255,255,255,.025)` | current editor line, see-through over the selection |
| `accent` (phthalo) | `#0F5C4C` | `#17785F` | primary button, selection icon, active underline |
| `focus-border` | `#0F5C4C` | `#2FA884` | a focused field's border, and the 1 px focus ring (`focus-line`) around anything else focused |
| `accent-2` (copper) | `#A4521F` | `#E08A4E` | small markers only |
| `danger` | `#B3261E` | `#F2857C` | destructive actions, errors |

Text keeps a contrast of at least 4.5:1 on its background in both themes.

**Server colours.** Every saved server has one of six colours, picked on the login screen: Pine `#0F6B55`, Lake `#0E6684`, Iris `#4B57B8`, Plum `#8A3FA0`, Rust `#A4521F`, Ochre `#8F6F1F`. It marks the server's badge in the saved list, the dot before the address in the title bar and the status line's dot, so it is always clear which server a query runs on.

## Syntax colours

| Token | Light | Dark | XQuery | XML |
| --- | --- | --- | --- | --- |
| `kw` | `#7A3E9D` | `#CFA6EE` | keywords | processing-instruction names |
| `fn` | `#1F5FAD` | `#86B7F2` | function names | — |
| `tag` | `#1F5FAD` | `#86B7F2` | direct element constructors | element names |
| `attr` | `#8F5100` | `#EDBB72` | attribute steps (`@n`) | attribute names |
| `ns` | `#0E6684` | `#73C7E3` | — | `xmlns`, prefixes |
| `var` | `#0E6684` | `#73C7E3` | variables | — |
| `str` | `#9A4A1F` | `#E9AA7C` | strings | attribute values |
| `num` | `#8F5100` | `#EDBB72` | numbers | entity references |
| `com` | `#626F69` italic | `#8A9C95` italic | comments | comments |
| `punct` | `#76817C` | `#7E908A` | `{ } ( ) [ ] / := ,` | `< > /> = <?` |

**Matches take the token's own colour.** With the cursor on a tag, its partner (the opening or closing tag) gets a fill in the tag's own colour, and so does the bracket matching a bracket. The other places of a selected word get a lighter fill, again in each place's own colour, so a selected element name lights up blue wherever it is an element name. No outline: a coloured line never sits on a rounded corner. The match is 26 % of the colour in light and 38 % in dark (`--match-strong`), the other places 14 % and 22 % (`--match-tint`), so the text keeps its contrast; plain text that matches is tinted in the text colour.

## Type

Inter for the interface and JetBrains Mono for code. Both are under the SIL Open Font License and are bundled, not loaded from a CDN. In the title bar the name "Urðr" is set in Inter semibold, phthalo; on the login illustration it is set in Instrument Serif.

| Size | px | Use |
| --- | --- | --- |
| `xs` | 11 | section labels (uppercase, 600, +0.04em) |
| `sm` | 12 | metadata, hints, status line |
| `md` | 13 | body text and code |
| `lg` | 15 | panel titles |
| `xl` | 18 | page headings |
| `2xl` | 24 | large headings, login tagline |
| `3xl` | 32 | largest headings |

Only headings use `xl` and above. The login name is part of the illustration, not the scale.

## Logo

The mark is the World tree: Algiz above, its mirror below as roots, and a copper diamond between them. The files and their rules are in the project's logo set; Studio uses:

- the favicon (`favicon.svg`, which follows the browser's dark mode, with `favicon-32.png` and `apple-touch-icon.png` as fallbacks);
- the mark drawn flat in the interface, phthalo strokes and a copper diamond, in its heavier small variant at 32 px and below (`Mark` in `clients/studio/src/components/Mark.tsx`). The logo's green gradient appears only on the illustration, never in the interface.

## Controls and spacing

- Two control heights: **30 px** in toolbars and panels (buttons, icon buttons as 30×30 squares, segmented switches, pickers), **36 px** in forms. Controls on one line share one height. Chips and inline tags are 22 px. Every control counts its border inside its height.
- Radii: 6 px chips, 7 px toolbar controls, 8 px form controls and tabs, 10 px panels.
- Spacing on a 4 px grid; panels 6 px apart; rows 28–32 px.
- Buttons are flat: primary is solid phthalo with white text; secondary has a hairline border; ghost is text only; danger is red text with a hairline border.
- **Studio's own controls, not the browser's.** No control is left in the browser's look: drop-downs (`Select`), fields that suggest values (`Combobox`, never a `<datalist>`), switches, segmented choices and check boxes are all drawn by Studio. A check box is a 16 px square with 4 px corners on `surface` with a `strong` hairline; checked, it is solid `accent` with a white tick and no border; focused, it gets the `focus-line` ring. It stays a real checkbox underneath, so keys, forms and screen readers behave as usual. Drop-downs open a glass list of options (the picked one has a check; the active one is solid phthalo with white text) and work by keyboard as a select does. Menus look the same, 30 px items with a hint on the right in faint type, groups divided by hairlines. The highlight is the pointer's, as in a desktop menu: opened by the pointer, a menu or list highlights nothing, and the item under the pointer is highlighted as it moves, and nothing once it leaves; opened by a key, the current option is highlighted, and the arrow keys move from there. The current item (the open project, the picked option) is marked by its check alone, never by the highlight.
- **Desktop, not web.** Studio behaves as a desktop app, not a web page. Buttons, tabs, rows, tree items and menus keep the arrow pointer; only a link that opens a page (in the guides, or the server's certificate) shows the hand. Nothing in the interface is underlined on hover: a hovered control takes the `hover` fill, and a control held down takes the darker `pressed` fill (primary buttons darken instead). The interface's own words (labels, buttons, headings, the tree) cannot be selected, so a drag or a double-click never paints them blue; what the user works with can be: fields, the editors, results, the plan, messages, table cells, notices and the guides.
- **Right-click** opens Studio's menu everywhere: the menu of what is under the pointer, listing only the actions the user may take on it, or where nothing there has one, Cut, Copy, Paste and Select all in a field or the editor (Copy on selected text) and the page's own actions (Search Studio, New query); Delete is an ordinary item that opens Studio's confirmation dialog. The last item, "Open browser menu", lets the next right-click through to the browser's own menu, as Shift+right-click always does.
- **Panels resize** by dragging the gap between them: the explorer's width (each page keeps its own, so a wide guide list does not widen the history), the editor's height above the results, the preview's width. A double-click puts a panel back; the sizes are kept in the browser. The rail does not resize.
- **Dialogs** all have the same parts, from `Dialog`, `FormDialog`, `NameDialog` and `ConfirmDialog` in `clients/studio/src/components/Dialog.tsx`: on glass, 440 px wide (720 px with `wide`, for a list of results), 20 px inside and 12 px corners, over a light scrim. The head holds the title in `lg` semibold, an optional lead line under it in `muted` saying what the dialog does, and a ghost × in its corner (Escape and a click outside also close it). Then the body: fields, or a confirmation's text in `muted` with what it names (in bold or mono) in the text colour. Then the buttons on the right, 36 px high as in any form: Cancel, then the action, primary or, for what cannot be undone, danger. A field's hint sits under it in `faint`; a problem with a field takes the hint's place, in `danger` (`FieldError`); a problem with the whole action is a notice above the buttons. Notes about the fields, such as the name a file will be saved as, are `sm` `muted` lines under them. Picking one of a few (a project's icon or colour) is a grid of 36 px tiles; picking several (a new user's roles) is a two-column list of 36 px checks on `line` fills.
- **Text areas** are fields like any other (`.input`): the same hairline, 8 px corners, surface fill and green border on focus; 6 px by 10 px inside with 20 px lines, resizable only in height, in mono when they hold code or values.
- **Forms in dialogs.** A field's input, drop-down or text area always takes the full width of the dialog or popover it sits in; no dialog sets a width for its inputs. Short related fields share a row in two equal columns (a password and the password again, a privilege and its database, a file's name and its kind), which stack when the form is too narrow for two. A field expected to hold a long value (a path, a URL, a list of element names, a description, a query) always takes a row of its own, as does a field whose label is too long for half the width. In code, `.field` stretches its control and `FieldRow` (`clients/studio/src/components/Form.tsx`) puts fields side by side, so a new dialog follows the rule without CSS of its own.
- **Find and replace** (Ctrl F, ⌘F on a Mac) is a toolbar across the top of the editor, drawn with Studio's controls, not CodeMirror's: a 30 px Find field and, under it, a Replace field (240 px, `.input.small`), each followed by its buttons (Previous, Next, Select all; Replace, Replace all), then the Match case, Regular expression and Whole word checks, with a ghost × on the right. Enter finds the next match and Shift Enter the previous one. Matches are filled in `accent-2`, the current one more strongly, with no outline.
- **Scrollbars** are thin, in the `strong` colour on a clear track.
- **The plan** is a tree of steps on rounded `line` fills with no border, joined by hairline guides, each step folding what is under it. A dot and the operator's name take the colour of what the step does: reads documents (`ok`), uses an index (`fn`), filters (copper), builds the result (`kw`); literals and variables stay muted. The legend is pinned under the plan, and "Show as text" shows the server's own text.

## Icons

Stroke icons on a 20 px grid, 1.5 px lines (`clients/studio/src/components/Icon.tsx`). One icon means one thing everywhere:

| Thing | Icon |
| --- | --- |
| Database; Browse in the rail | `db` (a cylinder) |
| Settings in the rail: your account, Studio and the server | `settings` (a cog with six square teeth) |
| Collection, project folder | `folder` |
| Stored document, XML file | `xml` (a page with angle brackets) |
| Project; Projects in the rail | `project` (a case) |
| Query, query tab; Query in the rail | `query` (a prompt) |
| XSLT stylesheet | `transform` |
| User, role, permission (grant) | `user`, `shield`, `key` |
| Schema site | `globe` |
| Index | `index` |

**Combined icons.** An action shows the thing it acts on with a badge in its bottom-right corner for what happens to it: `plus` makes one (New database is `db` + `plus`, New folder `folder` + `plus`, Add grant `key` + `plus`), `down` saves into it (Save to database), `link` ties to it (a project file linked to a stored document), `out` opens it elsewhere (Open in a new query), `check` says it passed (a document valid against its schema). The `settings` cog has solid, square teeth and no spokes, so it never reads as `sun`, the theme icon. The badge sits in a cut-out of the icon, so it reads at 14 px and needs no outline. A bare `plus` is used only for the tab bar's **+**, which opens a new tab whose language the status line shows and picks (as in VS Code); anywhere else an action names what it makes.

**Lint dots.** A line with a problem gets a plain 7 px dot in the gutter, centred and never cut: `--danger` for an error, `--accent-2` for a warning, `--muted` for a note. It is a filled dot, with no coloured ring.

**Removing.** `trash` means data is destroyed (drop a database, delete a document, a backup, a downloaded schema); `x` removes something from a list or closes it (close a tab, forget a server, remove a role or a schema site, revoke a grant).

## Layout

- **Window:** a title bar with "Urðr", the server's colour dot and its address on the left, the search in the middle and the user on the far right, with Disconnect; the icon rail (Query, Projects, Browse, Settings, Logs, Guides; Browse, Settings and Logs only with a login; the theme at the bottom; the mark goes home, it never disconnects); when a project is open, its icon in its colour and its name follow the address in the title bar; the status line, whose dot sits under the rail and whose text starts where the explorer's text starts.
- **Workbench:** explorer panel (the history: each query's first line in mono, and under it in faint type how its last run went, "8 items · 42 ms · 16:02"); editor panel with the tab strip on the window colour (the open tab takes the panel colour with rounded top corners and outward-curving bottom corners; the first tab sits flush left; inactive tabs are divided by 14 px hairlines; tabs that do not fit scroll sideways, by the wheel or a trackpad, with no scrollbar, and the open tab is always scrolled into view; one ghost **+** after the last tab, outside the scrolling, opens a new tab, its language shown on the right of the status line as a quiet picker, XQuery 3.1 or XSLT 3.0, that follows the text until the user picks), quiet pickers for context, output and timeout, then the code; results panel with Results, Plan and Messages above a hairline.
- **Editor:** the editors behave as VS Code does: its keys (Ctrl+D, Ctrl+Shift+L, Alt+↑/↓, Ctrl+/, multiple cursors, column selection), brackets and quotes closed as they are typed, a renamed opening tag renaming its closing tag, and Emmet abbreviations in XML (Ctrl+E). Suggestions open in a glass list under the cursor, in mono, the typed letters in bold and the active entry on a copper-tinted fill; each entry shows in faint type what it is (a function's number of arguments, an element's or value's source), a side card explains the active one, and the active entry shows greyed after the cursor until taken. Ctrl/⌘. (as VS Code's quick fix) or Ctrl+Space opens the list anywhere. Pointing at an attribute in a document tab shows a glass card: the attribute in mono with its element, a copper-tinted "required" pill when the schema requires it, a small uppercase label saying where the values come from (the schema, the document's ids, or the document itself), and the values as mono chips on the `hover` fill, the current one on the copper tint; clicking a chip sets the value. A problem's tooltip shows the kind of problem (well-formedness, references, schema, or a query's error code) under the message in `--xs` muted type. A query tab is checked as the user pauses (decision `live-query-check`): an error gets a red wavy underline and a red lint dot, a hint a yellow one, and pointing at the line shows the message on glass. A document tab lists its problems (well-formedness, then the schema's, Schematron advice as warnings) in a Problems strip under the editor, each line a jump to its place.
- **Projects** (decision `studio-projects`): a page in the same centred column as Home, the heading and its buttons, then a list of project rows, 6 px apart, each a rounded `line` fill with no border, on one line: the project's icon on a soft fill of its colour on the left, the name in semibold, and after it what is in it and when it changed in muted type; on the right, after a hairline that keeps them apart from the row, ghost Edit, Export and Delete. The open project's row is tinted in its own colour, never marked by a bar along its edge. A project has one of a small set of icons and colours, picked when it is made. In Query, the open project's files are the first section of the explorer, under its name, which switches projects.
- **Browse:** the tree of databases and collections, the documents of the picked collection, and a preview of the picked document, each its own panel; a document's actions are in its right-click menu and as icon buttons above the preview (the pencil edits as XML).
- **Settings** (decision `studio-settings`): a list of sections on the left in two groups under small uppercase labels, **You** (My account, Studio) and **Server** (Users, Roles, Backups, Schema sites, Indexes), showing only those the user may use. Users and Roles are a list with a filter, a count and a primary New button, and a wide, resizable panel for the one picked: an avatar of initials on the user's colour with the name and a line of roles and last sign-in, then the roles as rows with switches, the **Databases** access table and the server-wide rights as switches. The access table has a row per database (and per collection with a grant, indented, in mono): the name with "via *role*" under it, a segmented None, Read, Write, Manage switch for the own grant, with the steps a role already gives shaded in `tint`, and a Result of three small bars filled up to the level, with its name. Tags in the list are 22 px chips: roles on `hover`, "+N own" outlined, "built-in" in phthalo and "no access" in copper. Recent sign-ins appear only for administrators.
- **Indexes:** under Settings, a table of the picked database's collections (a database picker and Refresh in its head) with each one's value index state, full-text and range indexes; the picked collection's panel on the right has small uppercase sections (Value index, Full-text indexes, Range indexes), each index a card with its name in mono semibold, its definition as label and value rows (paths and keys in mono) and `trash` to drop it, then New full-text index or New range index as secondary buttons; the value index has Turn off or Turn on, Defer for an import and Build now.
- **Offline app:** the same window without a server: the start screen shows the login and the projects side by side, the rail has only Query, Projects and Guides (the mark still leads to Home), and **Log in** sits where the user would be.
- **Home** (decision `studio-home`): where Studio opens, after login and in the offline app, and where the logo leads; one page that grows with the server. A greeting (with the server's version, address and the roles signed in with) and New query beside Browse data, or Log in without a server. Then two cards side by side (1.6 : 1, one above the other on a narrow window): "Continue where you left off", the last query on the phthalo `tint` with how it ran and Open again, and the open project with its mark. Logged in, a **Server** band: figures side by side divided by hairlines, a small uppercase label, the value in `xl` semibold and a faint note; for an administrator the server's uptime, connections, requests, failures (copper when any) and disk, read on open and with Refresh, never polled; for others the version, the databases they can read and write, their roles and this session's requests. Then the databases as tiles (a `db` icon on a `tint` square, the name in semibold, the collections and, for an administrator, the size in faint type, when it was last backed up, copper when never, or for others "read only" or "read and write", then Browse and Query) with a dashed neutral New database tile; without a server the projects take their place with a New project tile. Below, two columns: recent queries, each with how its last run went and how long ago, and on the right Activity (the server's log for an administrator, each row with its user) or, without a server, "Your servers" with Log in, then Learn (a query to try and pages of the guide). Its boxes are rounded cards with no border.
- **Logs:** after Settings in the rail. Studio's own request log: every request it sent since the page opened, with the time, what it asked for, its subject, how long it took and how it ended (a green check with the item count, or the error code in red with the message). All or Failed, Download and Clear; a logged query opens again from its right-click menu or a double-click. Home's Activity card shows the latest few, with "Open logs". For an administrator, Studio and Server at the top switch to the server's own log (decision `server-log`): the same table with a User column, every session's logins and requests, polled every few seconds while it shows. A third choice, Metrics, shows the server's counters (decision `server-metrics`): a summary of uptime, connections, requests, failures and disk, then a table of each kind of request with its count, failures, average, median and 95th percentile, and each database's size; polled the same way, with the log's own controls hidden.
- **Guides:** the last item of the rail. The user guide (`docs/guide`), built into Studio: the list on the left in the order and groups of the guide's README, with a search box (a group stays folded until the user opens it, and stays as they left it); the page in the middle; "On this page" on the right, marking the section being read. A code block with a query has an icon-only "Open in a new query" button at its top right, explained on the "Using Studio" page. Every code block is highlighted in the syntax colours by its language: XQuery and XPath, XML, XSLT and HTML, shell, TOML, JSON, TypeScript and JavaScript, Rust. A block with no language (or `text`) whose lines start with a `$` or `urdr>` prompt reads as a terminal session: the prompts in `punct`, a `$` command as shell, a `\command` as a keyword, a query as XQuery, and the output muted, or highlighted when it is XML or JSON.
- **Search:** the command palette is the search field in the title bar, "Search databases, documents and commands" with its shortcut (Ctrl K, ⌘K on a Mac) on the right. Focused, it opens a glass list under itself, grouped as Commands, Databases, Collections, Documents and Guides; a typed path such as `dict/haller/` lists that collection. Picking a database, collection or document shows it in Browse.
- **Explorer heads:** every page's explorer starts with the same head: the section label, then its actions on the right as 22 px ghost buttons, text (Clear) or icon (Refresh, New).
- **Editor toolbar:** under the tabs, one 44 px row: the pickers as 30 px bordered buttons, then Explain and Run on the right.
- **Login:** split; the illustration on the left with the name "Urðr" (no logo), the tagline and the languages, the form on the right in the current theme: address, user, server label (an optional name for the saved list), password, colour (six 36 px tiles sharing the form's full width, the picked one with its check); then "Your servers", the three most recent with "Show N more" below. No password is ever saved by Studio; the browser's password manager can remember it.
