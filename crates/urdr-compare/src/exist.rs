//! eXist-db through its REST API.
//!
//! Documents are stored one `PUT` per file, the usual way to load eXist-db
//! over the network, after a `collection.xconf` that declares the indexes:
//! a Lucene index on `lemma` and `example` with the analyzer that drops
//! accents, and a range index on `@search`. Queries are `POST`ed as
//! `<query>` documents and answered unwrapped.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use crate::workload::{Kind, Lookup, corpus_files};
use crate::{Answer, Database, Error, VALUE_FOLD, string_literal};

/// The Czech collation for ordering prefix results.
const CZECH: &str = "http://www.w3.org/2013/collation/UCA?lang=cs";

/// The index configuration of the comparison's collection.
pub const XCONF: &str = r#"<collection xmlns="http://exist-db.org/collection-config/1.0">
  <index xmlns:xs="http://www.w3.org/2001/XMLSchema">
    <lucene>
      <analyzer class="org.exist.indexing.lucene.analyzers.NoDiacriticsStandardAnalyzer">
        <param name="stopwords" type="org.apache.lucene.analysis.util.CharArraySet"/>
      </analyzer>
      <text qname="lemma"/>
      <text qname="example"/>
    </lucene>
    <range>
      <create qname="@search" type="xs:string"/>
    </range>
  </index>
</collection>
"#;

/// The words of a text, lower case, accents removed, separated by single
/// spaces: the form the lookups' values are in, and the way BaseX's
/// full-text index sees text.
const FOLD: &str = "declare function local:fold($s as xs:string?) as xs:string { \
normalize-space(replace(replace(normalize-unicode(lower-case($s), 'NFD'), '\\p{Mn}', ''), \
'[^\\p{L}\\p{N}]+', ' ')) };";

/// An eXist-db server.
#[derive(Debug)]
pub struct Exist {
    host: String,
    port: u16,
    auth: String,
    collection: String,
    timeout: Duration,
}

/// Percent-encodes one path segment.
fn encode_segment(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `s` escaped for XML text content.
fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

impl Exist {
    /// The server at `http://host:port`, as `user`, with the comparison's
    /// documents in `/db/<collection>`.
    ///
    /// # Errors
    /// If the URL is not a plain `http://host:port` URL.
    pub fn new(url: &str, user: &str, password: &str, collection: &str) -> Result<Self, Error> {
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| Error(format!("{url}: only http:// URLs are supported")))?;
        let hostport = rest.split('/').next().unwrap_or(rest);
        let (host, port) = match hostport.rsplit_once(':') {
            Some((h, p)) => (
                h.to_owned(),
                p.parse().map_err(|_| Error(format!("{url}: bad port")))?,
            ),
            None => (hostport.to_owned(), 80),
        };
        Ok(Self {
            host,
            port,
            auth: base64(format!("{user}:{password}").as_bytes()),
            collection: collection.to_owned(),
            timeout: Duration::from_secs(3600),
        })
    }

    /// How long to wait for an answer (an hour by default).
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sends one HTTP/1.0 request and returns the status and body.
    fn request(
        &self,
        method: &str,
        path: &str,
        content_type: &str,
        body: &[u8],
    ) -> Result<(u16, Vec<u8>), Error> {
        let err =
            |e: std::io::Error| Error(format!("eXist-db at {}:{}: {e}", self.host, self.port));
        let mut s = TcpStream::connect((self.host.as_str(), self.port)).map_err(err)?;
        s.set_nodelay(true).map_err(err)?;
        s.set_read_timeout(Some(self.timeout)).map_err(err)?;
        let head = format!(
            "{method} {path} HTTP/1.0\r\nHost: {}:{}\r\nAuthorization: Basic {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\r\n",
            self.host,
            self.port,
            self.auth,
            body.len()
        );
        let mut message = head.into_bytes();
        message.extend_from_slice(body);
        s.write_all(&message).map_err(err)?;
        let mut resp = Vec::new();
        s.read_to_end(&mut resp).map_err(err)?;
        let split = resp
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or_else(|| Error("HTTP response without headers".into()))?;
        let status = std::str::from_utf8(&resp[..split])
            .ok()
            .and_then(|h| h.split(' ').nth(1))
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| Error("HTTP response without a status".into()))?;
        Ok((status, resp[split + 4..].to_vec()))
    }

    fn put(&self, path: &str, data: &[u8]) -> Result<(), Error> {
        let (status, body) = self.request("PUT", path, "application/xml", data)?;
        if status == 200 || status == 201 {
            Ok(())
        } else {
            Err(Error(format!(
                "eXist-db refused {path} ({status}): {}",
                String::from_utf8_lossy(&body)
                    .chars()
                    .take(300)
                    .collect::<String>()
            )))
        }
    }

    fn base(&self) -> String {
        format!("/db/{}", self.collection)
    }
}

impl Exist {
    /// Runs `query` through the REST API and returns its result, not
    /// indented, or the error eXist-db reported.
    ///
    /// # Errors
    /// If the query fails or the server cannot be reached.
    pub fn xquery(&mut self, query: &str) -> Result<String, Error> {
        let body = format!(
            "<query xmlns=\"http://exist.sourceforge.net/NS/exist\" wrap=\"no\" start=\"1\" max=\"1000000\">\
             <text>{}</text><properties><property name=\"indent\" value=\"no\"/></properties></query>",
            xml_text(query)
        );
        let (status, result) =
            self.request("POST", "/exist/rest/db", "application/xml", body.as_bytes())?;
        let text = String::from_utf8_lossy(&result).into_owned();
        if status == 200 {
            Ok(text)
        } else {
            Err(Error(format!("eXist-db ({status}): {text}")))
        }
    }
}

impl Database for Exist {
    fn name(&self) -> &'static str {
        "eXist-db"
    }

    fn load(&mut self, corpus: &Path) -> Result<(), Error> {
        let base = self.base();
        // A missing collection answers 404, which is fine.
        self.request("DELETE", &format!("/exist/rest{base}"), "text/plain", b"")?;
        self.put(
            &format!("/exist/rest/db/system/config{base}/collection.xconf"),
            XCONF.as_bytes(),
        )?;
        for f in corpus_files(corpus)? {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let data = std::fs::read(&f)?;
            self.put(
                &format!("/exist/rest{base}/{}", encode_segment(name)),
                &data,
            )?;
        }
        Ok(())
    }

    fn query_text(&self, lookup: &Lookup, count: bool) -> Option<String> {
        let v = string_literal(&lookup.value);
        let coll = format!("collection({})", string_literal(&self.base()));
        let (prolog, body) = match lookup.kind {
            Kind::Exact => (
                VALUE_FOLD,
                format!("{coll}//lemma[ft:query(., {v})][local:fold-value(string(.)) = {v}]"),
            ),
            // `filter-rewrite` matches a prefix with a filter instead of
            // one clause per matching word, which Lucene caps at 1,024.
            Kind::Prefix => (
                VALUE_FOLD,
                format!(
                    "(for $l in {coll}//lemma[ft:query(., {}, map {{ 'filter-rewrite': 'yes' }})][starts-with(local:fold-value(string(.)), {v})] \
                     order by string($l) collation {} return $l)[position() le 50]",
                    string_literal(&format!("{}*", lookup.value)),
                    string_literal(CZECH)
                ),
            ),
            Kind::Path => ("", format!("{coll}//subEntry[@search = {v}]")),
            // Lucene indexes each element's whole text, nested elements
            // included; BaseX matches the element's own text nodes. The
            // second filter keeps eXist-db to the same matches.
            Kind::Phrase => (
                FOLD,
                format!(
                    "(for $x in {coll}//(lemma | example)[ft:query(., <query><phrase>{}</phrase></query>)]\
                     [some $t in text() satisfies contains(concat(' ', local:fold($t), ' '), concat(' ', local:fold({v}), ' '))] \
                     order by ft:score($x) descending return $x)[position() le 20] ! util:expand(.)",
                    xml_text(&lookup.value)
                ),
            ),
            Kind::Fetch => (
                "",
                format!(
                    "doc({})//entry[@search = {v}]",
                    string_literal(&format!("{}/{}", self.base(), lookup.document.as_deref()?))
                ),
            ),
        };
        Some(if count {
            format!("{prolog} count({body})")
        } else {
            format!("{prolog} {body}")
        })
    }

    fn run(&mut self, _lookup: &Lookup, query: &str) -> Result<(String, Answer), Error> {
        let body = format!(
            "<query xmlns=\"http://exist.sourceforge.net/NS/exist\" wrap=\"no\" start=\"1\" max=\"100000\"><text>{}</text></query>",
            xml_text(query)
        );
        let (status, result) =
            self.request("POST", "/exist/rest/db", "application/xml", body.as_bytes())?;
        let text = String::from_utf8_lossy(&result).into_owned();
        if status != 200 {
            return Err(Error(format!(
                "eXist-db ({status}): {}",
                text.chars().take(400).collect::<String>()
            )));
        }
        Ok((
            text,
            Answer {
                bytes: result.len(),
                server_time: None,
            },
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap.
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc_4648() {
        for (i, o) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v")] {
            assert_eq!(base64(i.as_bytes()), o);
        }
    }

    #[test]
    fn urls_and_queries() {
        let e = Exist::new("http://localhost:8080", "admin", "", "dict").unwrap();
        assert_eq!((e.host.as_str(), e.port), ("localhost", 8080));
        assert!(Exist::new("https://x", "a", "", "d").is_err());
        let fetch = Lookup {
            kind: Kind::Fetch,
            value: "abc".into(),
            document: Some("d 1.xml".into()),
        };
        assert_eq!(
            e.query_text(&fetch, true).unwrap(),
            " count(doc(\"/db/dict/d 1.xml\")//entry[@search = \"abc\"])"
        );
        assert_eq!(encode_segment("a b.xml"), "a%20b.xml");
    }
}
