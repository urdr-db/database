//! Queries read files from the folders the server opens (P1-21,
//! architecture invariant 15): `fn:doc`, `fn:doc-available`,
//! `fn:unparsed-text`, `fn:unparsed-text-lines`,
//! `fn:unparsed-text-available` and `fn:json-doc` on `file:` URIs, only
//! with the `files` grant and only inside an opened folder.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;

use urdr_engine::{
    AccessControl, CancelToken, Engine, EngineError, Grant, QueryLimits, QueryRequest, Sandbox,
    SandboxConfig, ScramCredential, ServerPrivilege, Session,
};

const PASSWORD: &str = "a long enough password";

struct Setup {
    dir: tempfile::TempDir,
    engine: Engine,
}

impl Setup {
    /// An engine whose sandbox opens the folder `open`, holding `a.xml`,
    /// `notes.txt` and `data.json`, next to the closed folder `closed`
    /// holding `secret.xml`. User `files` has the `files` grant, user
    /// `plain` has none.
    fn new(limits: QueryLimits) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let (data, open, closed) = (root.join("data"), root.join("open"), root.join("closed"));
        for d in [&data, &open, &closed] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(open.join("a.xml"), "<a><b>one</b><b>two</b></a>").unwrap();
        std::fs::write(open.join("notes.txt"), "first\nsecond\n").unwrap();
        std::fs::write(open.join("data.json"), r#"{"name": "Urðr"}"#).unwrap();
        std::fs::create_dir_all(open.join("sub dir")).unwrap();
        std::fs::write(open.join("sub dir/c.xml"), "<c/>").unwrap();
        std::fs::write(closed.join("secret.xml"), "<secret/>").unwrap();
        let sandbox = Sandbox::new(
            &SandboxConfig {
                folders: vec![open],
                ..SandboxConfig::default()
            },
            &[&data],
        )
        .unwrap();
        let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
        let engine = Engine::open(&data, Arc::new(AccessControl::in_memory(admin)))
            .unwrap()
            .with_limits(limits)
            .with_sandbox(sandbox);
        let a = engine.session("admin");
        for user in ["files", "plain"] {
            a.create_user(user, PASSWORD).unwrap();
        }
        a.grant_user(
            "files",
            Grant::Server {
                privilege: ServerPrivilege::Files,
            },
        )
        .unwrap();
        Setup { dir, engine }
    }

    fn session(&self, user: &str) -> Session {
        self.engine.session(user)
    }

    /// The `file:` URI of `rel` under the temporary folder.
    fn uri(&self, rel: &str) -> String {
        file_uri(&crate::real_path(self.dir.path()).join(rel))
    }
}

fn file_uri(path: &Path) -> String {
    let text = path
        .to_string_lossy()
        .replace('\\', "/")
        .replace(' ', "%20");
    format!("file:///{}", text.trim_start_matches('/'))
}

fn run(s: &Session, query: &str) -> Result<String, EngineError> {
    let request = QueryRequest {
        query: query.into(),
        ..QueryRequest::default()
    };
    let mut out = Vec::new();
    for item in s.execute(&request, &CancelToken::new())? {
        out.push(String::from_utf8(item?.data).unwrap());
    }
    Ok(out.join(" "))
}

fn code(r: Result<String, EngineError>) -> String {
    r.unwrap_err().code.to_string()
}

#[test]
fn reads_files_in_an_open_folder() {
    let t = Setup::new(QueryLimits::default());
    let s = t.session("files");
    let a = t.uri("open/a.xml");
    assert_eq!(
        run(&s, &format!("doc('{a}')//b/string()")).unwrap(),
        "one two"
    );
    assert_eq!(
        run(&s, &format!("doc('{a}') is doc('{a}')")).unwrap(),
        "true"
    );
    assert_eq!(
        run(&s, &format!("document-uri(doc('{a}')) = '{a}'")).unwrap(),
        "true"
    );
    assert_eq!(run(&s, &format!("doc-available('{a}')")).unwrap(), "true");
    // A URI the query computes works too.
    let parts = a.rsplit_once('/').unwrap().0;
    assert_eq!(
        run(
            &s,
            &format!("count(doc(concat('{parts}', '/', 'a.xml'))//b)")
        )
        .unwrap(),
        "2"
    );
    let c = t.uri("open/sub dir/c.xml");
    assert_eq!(run(&s, &format!("name(doc('{c}')/*)")).unwrap(), "c");
    let notes = t.uri("open/notes.txt");
    assert_eq!(
        run(&s, &format!("unparsed-text-lines('{notes}')")).unwrap(),
        "first second"
    );
    assert_eq!(
        run(&s, &format!("string-length(unparsed-text('{notes}'))")).unwrap(),
        "13"
    );
    assert_eq!(
        run(&s, &format!("unparsed-text-available('{notes}')")).unwrap(),
        "true"
    );
    // A file that starts with an XML declaration is read in the encoding
    // it declares, unless the call names one.
    std::fs::write(
        t.dir.path().join("open/latin.xml"),
        b"<?xml version='1.0' encoding='iso-8859-1'?><k>K\xFCche</k>",
    )
    .unwrap();
    let latin = t.uri("open/latin.xml");
    assert_eq!(
        run(
            &s,
            &format!("substring-before(substring-after(unparsed-text('{latin}'), '<k>'), '<')")
        )
        .unwrap(),
        "Küche"
    );
    assert_eq!(
        code(run(&s, &format!("unparsed-text('{latin}', 'utf-8')"))),
        "err:FOUT1190"
    );
    let json = t.uri("open/data.json");
    assert_eq!(
        run(&s, &format!("json-doc('{json}')?name")).unwrap(),
        "Urðr"
    );
}

#[test]
fn needs_the_files_grant() {
    let t = Setup::new(QueryLimits::default());
    let s = t.session("plain");
    let a = t.uri("open/a.xml");
    assert_eq!(code(run(&s, &format!("doc('{a}')"))), "err:FODC0002");
    assert_eq!(run(&s, &format!("doc-available('{a}')")).unwrap(), "false");
    let notes = t.uri("open/notes.txt");
    assert_eq!(
        code(run(&s, &format!("unparsed-text('{notes}')"))),
        "err:FOUT1170"
    );
    assert_eq!(
        run(&s, &format!("unparsed-text-available('{notes}')")).unwrap(),
        "false"
    );
    let json = t.uri("open/data.json");
    assert_eq!(
        code(run(&s, &format!("json-doc('{json}')"))),
        "err:FOUT1170"
    );
}

#[test]
fn reads_nothing_outside_the_open_folders() {
    let t = Setup::new(QueryLimits::default());
    let s = t.session("files");
    for rel in [
        "closed/secret.xml",
        "open/../closed/secret.xml",
        "missing.xml",
    ] {
        let uri = t.uri(rel);
        assert_eq!(
            code(run(&s, &format!("doc('{uri}')"))),
            "err:FODC0002",
            "{rel}"
        );
        assert_eq!(
            run(&s, &format!("unparsed-text-available('{uri}')")).unwrap(),
            "false",
            "{rel}"
        );
    }
    // The server's own files stay closed.
    let data = t.uri("data");
    assert_eq!(
        code(run(&s, &format!("unparsed-text('{data}/security.json')"))),
        "err:FOUT1170"
    );
    // A folder is not a file.
    let open = t.uri("open");
    assert_eq!(
        code(run(&s, &format!("unparsed-text('{open}')"))),
        "err:FOUT1170"
    );
    // Another host, a relative path and a fragment are not local files.
    for uri in ["file://server/share/a.xml", "file:a.xml"] {
        assert_eq!(
            code(run(&s, &format!("doc('{uri}')"))),
            "err:FODC0005",
            "{uri}"
        );
    }
}

#[cfg(unix)]
#[test]
fn links_cannot_point_out_of_an_open_folder() {
    let t = Setup::new(QueryLimits::default());
    let root = t.dir.path();
    std::os::unix::fs::symlink(root.join("closed/secret.xml"), root.join("open/link.xml")).unwrap();
    std::os::unix::fs::symlink(root.join("closed"), root.join("open/door")).unwrap();
    let s = t.session("files");
    for rel in ["open/link.xml", "open/door/secret.xml"] {
        let uri = t.uri(rel);
        assert_eq!(
            code(run(&s, &format!("doc('{uri}')"))),
            "err:FODC0002",
            "{rel}"
        );
    }
}

#[test]
fn files_over_the_memory_limit_are_refused() {
    let t = Setup::new(QueryLimits {
        memory: Some(64 << 10),
        ..QueryLimits::default()
    });
    std::fs::write(t.dir.path().join("open/big.txt"), "x".repeat(100 << 10)).unwrap();
    let s = t.session("files");
    let big = t.uri("open/big.txt");
    assert_eq!(
        code(run(&s, &format!("unparsed-text('{big}')"))),
        "urdr:LIMT0001"
    );
    let notes = t.uri("open/notes.txt");
    assert_eq!(
        run(&s, &format!("string-length(unparsed-text('{notes}'))")).unwrap(),
        "13"
    );
}

/// Files that each fit in the memory limit but not together are refused:
/// the documents a query keeps count with everything else it holds. A
/// file read as XML counts while it is parsed at its size and about five
/// times that for its tree, and then at the size of the tree.
#[test]
fn files_count_against_the_query_memory_together() {
    let t = Setup::new(QueryLimits {
        memory: Some(512 << 10),
        ..QueryLimits::default()
    });
    let xml = format!("<a>{}</a>", "x".repeat(80 << 10));
    let names = ["one", "two", "three", "four", "five"];
    for name in names {
        std::fs::write(t.dir.path().join(format!("open/{name}.xml")), &xml).unwrap();
    }
    let s = t.session("files");
    let (one, two) = (t.uri("open/one.xml"), t.uri("open/two.xml"));
    assert_eq!(run(&s, &format!("count(doc('{one}')/a)")).unwrap(), "1");
    let all = names
        .iter()
        .map(|name| format!("count(doc('{}')/a)", t.uri(&format!("open/{name}.xml"))))
        .collect::<Vec<_>>()
        .join(" + ");
    assert_eq!(code(run(&s, &all)), "urdr:LIMT0001");
    // A file whose tree would not fit is not read at all, and the error
    // says why.
    let small = Setup::new(QueryLimits {
        memory: Some(256 << 10),
        ..QueryLimits::default()
    });
    std::fs::write(small.dir.path().join("open/one.xml"), &xml).unwrap();
    let err = run(
        &small.session("files"),
        &format!("count(doc('{}')/a)", small.uri("open/one.xml")),
    )
    .unwrap_err();
    assert_eq!(err.code.to_string(), "urdr:LIMT0001");
    assert!(err.message.contains("read as XML"), "{}", err.message);
    // Text that is read and let go is given back: reading the same file
    // twice in turn fits.
    assert_eq!(
        run(
            &s,
            &format!(
                "string-length(unparsed-text('{one}')) + string-length(unparsed-text('{two}'))"
            )
        )
        .unwrap(),
        (2 * xml.len()).to_string()
    );
}

#[test]
fn nothing_is_open_without_a_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.xml"), "<a/>").unwrap();
    let admin = ScramCredential::new(PASSWORD, 4096).unwrap();
    let engine = Engine::open(
        dir.path().join("data"),
        Arc::new(AccessControl::in_memory(admin)),
    )
    .unwrap();
    let uri = file_uri(&crate::real_path(dir.path()).join("a.xml"));
    let s = engine.session("admin");
    assert_eq!(code(run(&s, &format!("doc('{uri}')"))), "err:FODC0002");
}

/// A loop whose turns each open a file of their own reads them at the
/// same time (decision `late-reads`, "Several at once") and gives the
/// same on every number of threads: each file once, and the documents
/// in the order of their URIs whatever order they were opened in. A
/// file outside the open folder is refused to the turn that asks, as on
/// one thread.
#[test]
fn a_loop_that_opens_a_file_each_turn_gives_the_same_on_every_number_of_threads() {
    let run = |cores: usize| {
        let s = Setup::new(QueryLimits {
            cores: std::num::NonZeroUsize::new(cores),
            ..QueryLimits::default()
        });
        for n in 1..=12 {
            let entries: String = (0..30 + n).map(|i| format!("<e>{i}</e>")).collect();
            std::fs::write(
                s.dir.path().join(format!("open/f{n}.xml")),
                format!("<d n='{n}'>{entries}</d>"),
            )
            .unwrap();
        }
        let query = format!(
            "declare variable $open := '{}'; \
             declare variable $closed := '{}'; \
             declare function local:each($s) {{ \
               for $x in $s \
               let $d := doc(concat(if ($x gt 100) then $closed else $open, 'f', $x mod 100, '.xml')) \
               return (sum(for $i in 1 to 300 return $i mod 7)[. lt 0], \
                       count($d//e) * 100 + xs:integer($d/d/@n)) }}; \
             let $order := (12, 3, 9, 1, 5, 8, 2, 11, 6, 4, 10, 7) \
             let $r := local:each(($order, $order, $order)) \
             let $docs := for $x in reverse(1 to 12) return doc(concat($open, 'f', $x, '.xml')) \
             return (sum($r), \
                     string-join($docs/d/@n, ','), \
                     every $i in 2 to 12 satisfies ($docs/d)[$i - 1] << ($docs/d)[$i], \
                     every $x in 1 to 12 satisfies \
                       $docs[13 - $x] is doc(concat($open, 'f', $x, '.xml')), \
                     try {{ sum(local:each(($order, 107, $order))) }} \
                     catch * {{ local-name-from-QName($err:code) }})",
            s.uri("open/"),
            s.uri("closed/"),
        );
        run(&s.session("files"), &query).unwrap()
    };
    let one = run(1);
    let sum: usize = (1..=12).map(|n| (30 + n) * 100 + n).sum();
    assert_eq!(
        one,
        format!("{} 1,10,11,12,2,3,4,5,6,7,8,9 true true FODC0002", 3 * sum)
    );
    assert_eq!(run(2), one);
    assert_eq!(run(4), one);
}

/// The names of the files `fn:uri-collection` gives for the collection
/// `uri`, after the temporary folder.
fn listed(t: &Setup, s: &Session, uri: &str) -> String {
    let root = t.uri("");
    run(
        s,
        &format!("uri-collection('{uri}') ! substring-after(., '{root}')"),
    )
    .unwrap()
}

#[test]
fn a_folder_is_a_collection_of_its_files() {
    // Decision `folder-collections`.
    let t = Setup::new(QueryLimits::default());
    let s = t.session("files");
    let open = t.uri("open");
    std::fs::write(t.dir.path().join("open/b.xml"), "<b>three</b>").unwrap();
    // Without `select`, the files named *.xml, in name order.
    assert_eq!(listed(&t, &s, &open), "open/a.xml open/b.xml");
    assert_eq!(listed(&t, &s, &format!("{open}/")), "open/a.xml open/b.xml");
    assert_eq!(
        run(&s, &format!("collection('{open}')/*/name()")).unwrap(),
        "a b"
    );
    assert_eq!(
        run(&s, &format!("count(collection('{open}'))")).unwrap(),
        "2"
    );
    // Each is the document fn:doc gives for its URI.
    let a = t.uri("open/a.xml");
    assert_eq!(
        run(&s, &format!("collection('{open}')[1] is doc('{a}')")).unwrap(),
        "true"
    );
    assert_eq!(
        run(
            &s,
            &format!(
                "for $u at $i in uri-collection('{open}') return doc($u) is collection('{open}')[$i]"
            )
        )
        .unwrap(),
        "true true"
    );
    // `select` is a pattern for the file name.
    assert_eq!(
        listed(&t, &s, &format!("{open}?select=*.txt")),
        "open/notes.txt"
    );
    assert_eq!(
        listed(&t, &s, &format!("{open}?select=*")),
        "open/a.xml open/b.xml open/data.json open/notes.txt"
    );
    assert_eq!(
        listed(&t, &s, &format!("{open}?select=?.xml&amp;recurse=no")),
        "open/a.xml open/b.xml"
    );
    assert_eq!(listed(&t, &s, &format!("{open}?select=b*")), "open/b.xml");
    assert_eq!(listed(&t, &s, &format!("{open}?select=none-*")), "");
    assert_eq!(
        run(&s, &format!("count(collection('{open}?select=none-*'))")).unwrap(),
        "0"
    );
    // `recurse=yes` goes into the folders in it, in path order.
    assert_eq!(
        listed(&t, &s, &format!("{open}?recurse=yes")),
        "open/a.xml open/b.xml open/sub%20dir/c.xml"
    );
    assert_eq!(
        run(
            &s,
            &format!("collection('{open}?select=c*;recurse=yes')/*/name()")
        )
        .unwrap(),
        "c"
    );
    // The files can be read as text as well.
    assert_eq!(
        run(
            &s,
            &format!("uri-collection('{open}?select=*.txt') ! unparsed-text-lines(.)[2]")
        )
        .unwrap(),
        "second"
    );
    // A file that is not XML fails the collection, and its count.
    for query in [
        format!("collection('{open}?select=*.txt')"),
        format!("count(collection('{open}?select=*'))"),
    ] {
        assert_eq!(code(run(&s, &query)), "err:FODC0002", "{query}");
    }
    // A URI the query computes works too.
    assert_eq!(
        run(
            &s,
            &format!("count(collection(concat('{open}', '?select=', 'a', '.xml')))")
        )
        .unwrap(),
        "1"
    );
}

#[test]
fn a_folder_collection_goes_through_the_sandbox() {
    let t = Setup::new(QueryLimits::default());
    let open = t.uri("open");
    // Without the files grant nothing is listed or read.
    let plain = t.session("plain");
    for f in ["collection", "uri-collection"] {
        assert_eq!(
            code(run(&plain, &format!("{f}('{open}')"))),
            "err:FODC0002",
            "{f}"
        );
    }
    let s = t.session("files");
    // A folder the server does not open, one that does not exist, and a
    // file are no collections.
    for rel in ["closed", "open/nowhere", "open/a.xml", "", "data"] {
        for f in ["collection", "uri-collection"] {
            let uri = t.uri(rel);
            assert_eq!(
                code(run(&s, &format!("{f}('{uri}')"))),
                "err:FODC0002",
                "{f} of {rel}"
            );
            assert_eq!(
                code(run(&s, &format!("{f}('{uri}?select=*&amp;recurse=yes')"))),
                "err:FODC0002",
                "{f} of {rel}, everything"
            );
        }
    }
    // The message is the same for a closed folder that exists and one
    // that does not, so it tells nothing about what lies outside.
    let said = |rel: &str| {
        let uri = t.uri(rel);
        let e = run(&s, &format!("uri-collection('{uri}')")).unwrap_err();
        let path = crate::real_path(t.dir.path()).join(rel);
        // On Windows the message writes the path with `/`, as in its URI.
        let path = path.display().to_string();
        e.message
            .replace(&uri, "U")
            .replace(&path, "P")
            .replace(&path.replace('\\', "/"), "P")
    };
    assert_eq!(said("closed"), said("absent"));
    assert!(said("absent").contains("not open to queries"));
    // `..` does not lead out.
    let up = format!("{open}/../closed");
    assert_eq!(
        code(run(&s, &format!("uri-collection('{up}')"))),
        "err:FODC0002"
    );
    // What is not a folder collection is refused as such.
    for bad in [
        format!("{open}?on-error=ignore"),
        format!("{open}?select=../closed/*.xml"),
        format!("{open}?recurse=maybe"),
        format!("{open}#part"),
        "file:open".to_owned(),
    ] {
        for f in ["collection", "uri-collection", "count(collection"] {
            let close = if f.starts_with("count") { "))" } else { ")" };
            assert_eq!(
                code(run(&s, &format!("{f}('{bad}'{close}"))),
                "err:FODC0004",
                "{f} of {bad}"
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn a_folder_collection_leaves_links_out() {
    let t = Setup::new(QueryLimits::default());
    let root = t.dir.path();
    std::os::unix::fs::symlink(root.join("closed/secret.xml"), root.join("open/link.xml")).unwrap();
    std::os::unix::fs::symlink(root.join("closed"), root.join("open/door")).unwrap();
    // Links that stay inside the open folder are left out as well, so a
    // collection is the folder's own files and a loop of links cannot
    // make it endless.
    std::os::unix::fs::symlink(root.join("open/a.xml"), root.join("open/again.xml")).unwrap();
    std::os::unix::fs::symlink(root.join("open"), root.join("open/sub dir/back")).unwrap();
    let s = t.session("files");
    let open = t.uri("open");
    assert_eq!(
        listed(&t, &s, &format!("{open}?recurse=yes")),
        "open/a.xml open/sub%20dir/c.xml"
    );
    assert_eq!(
        run(&s, &format!("collection('{open}?recurse=yes')/*/name()")).unwrap(),
        "a c"
    );
}

#[test]
fn a_folder_collection_counts_against_the_query_memory() {
    let t = Setup::new(QueryLimits {
        memory: Some(512 << 10),
        ..QueryLimits::default()
    });
    let big = format!("<big>{}</big>", "x".repeat(80 * 1024));
    let names = ["big1.xml", "big2.xml", "big3.xml", "big4.xml", "big5.xml"];
    for name in names {
        std::fs::write(t.dir.path().join("open").join(name), &big).unwrap();
    }
    let s = t.session("files");
    let open = t.uri("open");
    // Listing reads nothing; each file fits, the five together do not.
    assert_eq!(
        run(&s, &format!("count(uri-collection('{open}?select=big*'))")).unwrap(),
        "5"
    );
    assert_eq!(
        run(&s, &format!("count(collection('{open}?select=big1.xml'))")).unwrap(),
        "1"
    );
    assert_eq!(
        code(run(&s, &format!("count(collection('{open}?select=big*'))"))),
        "urdr:LIMT0001"
    );
}

#[test]
fn a_stylesheet_reads_a_folder_collection() {
    let t = Setup::new(QueryLimits::default());
    std::fs::write(t.dir.path().join("open/b.xml"), "<a>\n  <b>three</b>\n</a>").unwrap();
    let open = t.uri("open");
    // With and without `xsl:strip-space`, which reads each document of
    // the collection a second time (decision `strip-space-read-documents`).
    for (strip, texts) in [("", "0 2"), (r#"<xsl:strip-space elements="*"/>"#, "0 0")] {
        let stylesheet = format!(
            r#"<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:output method="text"/>{strip}
  <xsl:template name="xsl:initial-template">
    <xsl:value-of select="collection('{open}?select=?.xml')//b"/>
    <xsl:text>|</xsl:text>
    <xsl:value-of select="collection('{open}')/a/count(text())"/>
    <xsl:text>|</xsl:text>
    <xsl:merge>
      <xsl:merge-source for-each-source="uri-collection('{open}?select=*.xml;recurse=yes')" select="/*">
        <xsl:merge-key select="name()"/>
      </xsl:merge-source>
      <xsl:merge-action><xsl:value-of select="name(), count(current-merge-group())"/>;</xsl:merge-action>
    </xsl:merge>
  </xsl:template>
</xsl:stylesheet>"#
        );
        let request = urdr_engine::TransformRequest {
            stylesheet_text: Some(stylesheet.into_bytes()),
            ..urdr_engine::TransformRequest::default()
        };
        let out = t
            .session("files")
            .transform(&request, &CancelToken::new())
            .unwrap();
        assert_eq!(
            String::from_utf8(out.principal.data).unwrap(),
            format!("one two three|{texts}|a 2;c 1;"),
            "{strip}"
        );
        // Without the files grant the stylesheet reads no folder.
        let refused = t
            .session("plain")
            .transform(&request, &CancelToken::new())
            .unwrap_err();
        assert_eq!(refused.code.to_string(), "err:FODC0002", "{strip}");
    }
}
