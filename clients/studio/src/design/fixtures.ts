// Sample data for design mode (`npm run design`): what the stand-in server
// (`./client.ts`) holds when the page opens. Change it freely to see a
// screen with more, less or odder data; nothing here reaches a real server.
import type { BackupInfo, CollectionIndexes, Grant, OutlineElement, RoleInfo, SandboxState, SchemaOutline, SchemaState, ServerLogEntry, UserInfo } from "@urdr/client";

/** Stored documents, by database, then by path inside it. */
export const DOCUMENTS: Record<string, Record<string, string>> = {
  library: {
    "books/hobbit.xml": `<book id="b1" year="1937">
  <title>The Hobbit</title>
  <author ref="a1">J. R. R. Tolkien</author>
  <genre>fantasy</genre>
  <price currency="EUR">12.90</price>
</book>
`,
    "books/dune.xml": `<book id="b2" year="1965">
  <title>Dune</title>
  <author ref="a2">Frank Herbert</author>
  <genre>science fiction</genre>
  <price currency="EUR">14.50</price>
</book>
`,
    "books/emma.xml": `<book id="b3" year="1815">
  <title>Emma</title>
  <author ref="a3">Jane Austen</author>
  <genre>novel</genre>
  <price currency="EUR">8.00</price>
</book>
`,
    "authors/tolkien.xml": `<author id="a1"><name>J. R. R. Tolkien</name><born>1892-01-03</born></author>\n`,
    "authors/herbert.xml": `<author id="a2"><name>Frank Herbert</name><born>1920-10-08</born></author>\n`,
    "authors/austen.xml": `<author id="a3"><name>Jane Austen</name><born>1775-12-16</born></author>\n`,
    "queries/cheap-books.xq": `for $b in collection("library/books")//book\nwhere xs:decimal($b/price) lt 13\nreturn $b/title\n`,
  },
  letters: {
    "1750/haller-to-gessner.xml": `<?xml-model href="/schemas/letter.rng" type="application/xml" schematypens="http://relaxng.org/ns/structure/1.0"?>
<TEI xmlns="http://www.tei-c.org/ns/1.0">
  <teiHeader>
    <fileDesc>
      <titleStmt><title>Albrecht von Haller to Johannes Gessner, 12 March 1750</title></titleStmt>
      <sourceDesc><p>Burgerbibliothek Bern, N Haller 1.12</p></sourceDesc>
    </fileDesc>
  </teiHeader>
  <text xml:lang="la">
    <body>
      <opener><dateline>Gottingae, <date when="1750-03-12">d. 12 Martii 1750</date></dateline></opener>
      <p>Vir celeberrime, amice optime, literas tuas accepi summa cum voluptate.</p>
      <closer><salute>Vale.</salute></closer>
    </body>
  </text>
</TEI>
`,
    "1750/gessner-to-haller.xml": `<TEI xmlns="http://www.tei-c.org/ns/1.0">
  <teiHeader><fileDesc><titleStmt><title>Johannes Gessner to Albrecht von Haller, 2 April 1750</title></titleStmt></fileDesc></teiHeader>
  <text xml:lang="la"><body><p>Gratias ago pro plantis missis.</p></body></text>
</TEI>
`,
    "1751/haller-to-linnaeus.xml": `<TEI xmlns="http://www.tei-c.org/ns/1.0">
  <teiHeader><fileDesc><titleStmt><title>Albrecht von Haller to Carl Linnaeus, 5 May 1751</title></titleStmt></fileDesc></teiHeader>
  <text xml:lang="la"><body><p>De nominibus plantarum iterum scribo.</p></body></text>
</TEI>
`,
    "schemas/letter.rng": `<grammar xmlns="http://relaxng.org/ns/structure/1.0"><start><element name="TEI" ns="http://www.tei-c.org/ns/1.0"><text/></element></start></grammar>\n`,
  },
  scratch: {},
};

/** Collections that exist but hold nothing yet. */
const TEI = "http://www.tei-c.org/ns/1.0";
const XML = "http://www.w3.org/XML/1998/namespace";
export const LANGS = ["ang", "cel", "cs", "cs-x-middle", "cs-x-old", "de", "el", "en", "enm", "fi", "fr", "frm", "fro", "ga", "gmh", "goh", "grc", "it", "la", "mga", "sga"];

/** One element of the sample letter schema's outline. */
function teiElement(local: string, children: string[], attributes: [string, string, string[], boolean?][] = [], top = false): OutlineElement {
  return {
    namespace: TEI,
    local,
    top,
    children: children.map((c): [string, string] => [TEI, c]),
    anyChildren: false,
    text: !children.length || ["p", "dateline", "salute", "title"].includes(local),
    textValues: [],
    attributes: attributes.map(([ns, name, values, required]) => ({ namespace: ns, local: name, values, required: !!required })),
    anyAttributes: false,
  };
}

/** What the server would outline for `/schemas/letter.rng`, so that the
 * editor's suggestions and attribute cards show in design mode. */
export const LETTER_OUTLINE: SchemaOutline = {
  found: true,
  schemas: ["/schemas/letter.rng"],
  note: "",
  httpSchemas: [],
  elements: [
    teiElement("TEI", ["teiHeader", "text"], [], true),
    teiElement("teiHeader", ["fileDesc"]),
    teiElement("fileDesc", ["titleStmt", "sourceDesc"]),
    teiElement("titleStmt", ["title"]),
    teiElement("title", [], [["", "type", ["main", "sub", "short"]]]),
    teiElement("sourceDesc", ["p"]),
    teiElement("text", ["body"], [[XML, "lang", LANGS], ["", "type", ["letter", "postcard", "note"]]]),
    teiElement("body", ["opener", "p", "closer"]),
    teiElement("opener", ["dateline", "salute"]),
    teiElement("dateline", ["date", "placeName"]),
    teiElement("placeName", [], [["", "ref", []]]),
    teiElement("date", [], [["", "when", [], true], ["", "cert", ["high", "medium", "low", "unknown"]]]),
    teiElement("p", [], [["", "rend", ["italic", "bold", "center", "indent"]], [XML, "lang", LANGS]]),
    teiElement("closer", ["salute", "signed"]),
    teiElement("salute", []),
    teiElement("signed", []),
  ],
};

export const EMPTY_COLLECTIONS: Record<string, string[]> = {
  library: ["drafts"],
  scratch: [],
};

export const USERS: UserInfo[] = [
  { name: "admin", roles: ["admin"], grants: [] },
  { name: "editor", roles: ["editors"], grants: [{ privilege: "create-database" }] },
  { name: "reader", roles: ["readers"], grants: [] },
  { name: "guest", roles: [], grants: [{ privilege: "read", database: "library", collection: "books" }] },
];

export const ROLES: RoleInfo[] = [
  { name: "admin", grants: [] },
  {
    name: "editors",
    grants: [
      { privilege: "write", database: "letters" },
      { privilege: "manage", database: "library" },
    ],
  },
  {
    name: "readers",
    grants: [
      { privilege: "read", database: "letters" },
      { privilege: "read", database: "library" },
    ],
  },
];

/** Every grant `user` holds, their roles' included. */
export function grantsOf(user: string): { roles: string[]; grants: Grant[] } {
  const u = USERS.find((x) => x.name === user) ?? { name: user, roles: ["readers"], grants: [] };
  const grants = [...u.grants];
  for (const r of u.roles) grants.push(...(ROLES.find((x) => x.name === r)?.grants ?? []));
  return { roles: [...u.roles], grants };
}

export const INDEXES: CollectionIndexes[] = [
  {
    collection: "letters/1750",
    valueIndex: true,
    valueIndexDeferred: false,
    fullText: [{ name: "letter-text", units: ["//p", "//salute"], language: "la", lemmas: true }],
    range: [{ name: "by-date", target: "//date", fields: [{ expr: "@when", type: "date" }] }],
  },
  { collection: "letters/1751", valueIndex: true, valueIndexDeferred: true, fullText: [], range: [] },
  { collection: "library/books", valueIndex: true, valueIndexDeferred: false, fullText: [], range: [{ name: "by-price", target: "//book", fields: [{ expr: "price", type: "decimal" }] }] },
  { collection: "library/authors", valueIndex: false, valueIndexDeferred: false, fullText: [], range: [] },
];

const DAY = 24 * 60 * 60 * 1000;

export const BACKUPS: BackupInfo[] = [
  { database: "letters", id: "20261120T091500Z", created: new Date(Date.now() - 4 * DAY), records: 18_204, bytes: 6_512_311 },
  { database: "letters", id: "20261123T091500Z", created: new Date(Date.now() - 1 * DAY), records: 18_377, bytes: 6_590_104 },
  { database: "library", id: "20261122T180000Z", created: new Date(Date.now() - 2 * DAY), records: 412, bytes: 98_304 },
];

export const SCHEMAS: SchemaState = {
  fixedSites: ["https://www.tei-c.org/"],
  addedSites: ["https://schemas.example.org/"],
  copies: [
    { url: "https://www.tei-c.org/release/xml/tei/custom/schema/relaxng/tei_all.rng", source: "https://www.tei-c.org/release/xml/tei/custom/schema/relaxng/tei_all.rng", bytes: 2_734_112, fetched: new Date(Date.now() - 9 * DAY), plainHttp: false },
    { url: "http://schemas.example.org/old.xsd", source: "http://schemas.example.org/old.xsd", bytes: 14_220, fetched: new Date(Date.now() - 30 * DAY), plainHttp: true },
  ],
};

export const SANDBOX: SandboxState = {
  folderRoots: ["/srv/editions"],
  fixedFolders: [{ path: "/srv/urdr/import", writable: false }],
  addedFolders: [
    { path: "/srv/editions/haller/facsimiles", writable: false },
    { path: "/srv/editions/export", writable: true },
  ],
  fixedHosts: ["www.tei-c.org"],
  addedHosts: ["*.geonames.org"],
};

/** The server log as the page opens; the stand-in adds to it as Studio asks. */
export function serverLog(): ServerLogEntry[] {
  const base = { session: "s-1f3a", address: "127.0.0.1", database: "", path: "", detail: "", query: "", explain: false, items: 0, transport: "ratatoskr" as const };
  const at = (minutesAgo: number) => new Date(Date.now() - minutesAgo * 60_000);
  return [
    { ...base, id: 1, started: at(42), user: "admin", request: "Login", outcome: "ok", ms: 38.2 },
    { ...base, id: 2, started: at(41), user: "editor", request: "Login", session: "", outcome: "error", ms: 12.0, code: "urdr:AUTH0001", error: "wrong user name or password" },
    { ...base, id: 3, started: at(40), user: "editor", request: "Login", session: "s-77b0", outcome: "ok", ms: 35.9 },
    { ...base, id: 4, started: at(39), user: "editor", session: "s-77b0", request: "Execute", database: "letters", query: 'collection("letters/1750")//p[ft:contains(., "plantis")]', outcome: "ok", ms: 14.6, items: 3 },
    { ...base, id: 5, started: at(30), user: "reader", session: "s-90c2", request: "StoreDocument", database: "library", path: "books/new.xml", outcome: "error", ms: 1.1, code: "urdr:PERM0001", error: "reader may not write to library/books" },
    { ...base, id: 6, started: at(12), user: "guest", session: "", request: "Execute", transport: "http", http: { method: "POST", path: "/v1/query", status: 200 }, query: "count(collection('library/books')//book)", outcome: "ok", ms: 4.2, items: 1 },
  ];
}

/** A plan in the server's EXPLAIN text (docs/query/evaluation.md). */
export const PLAN = `Return
  For $b
    Path
      Call fn:collection#1 "library/books"
      AxisStep descendant::book
  Where
    GeneralComparison lt
      Cast xs:decimal
        AxisStep child::price
      Literal 13
  ElementConstructor title
    AxisStep child::title
`;
