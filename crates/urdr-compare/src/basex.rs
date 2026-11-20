//! BaseX through its client protocol (`basexserver`, port 1984).
//!
//! The protocol: strings end with a zero byte, and a zero or `0xFF` byte
//! inside one is preceded by `0xFF`. To log in, the server sends
//! `BaseX:<nonce>`, the client the user name and an empty string, the
//! server `<algorithm>:<salt>`, and the client
//! `sha256(sha256(salt + password) + nonce)`; one zero byte means it was
//! accepted. A command is a string; the answer is the result, an info
//! string and a status byte (0 for success).
//!
//! The database is created from the corpus folder with `CREATE DB`, the
//! bulk-load path of BaseX, with the text, attribute and full-text indexes
//! on, and the full-text index ignoring accents and case.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::workload::{Kind, Lookup};
use crate::{Answer, Database, Error, VALUE_FOLD, string_literal};

/// The Czech collation for ordering prefix results.
const CZECH: &str = "http://www.w3.org/2013/collation/UCA?lang=cs";

/// Commands run before `CREATE DB`: the indexes the lookups need.
const OPTIONS: &[&str] = &[
    "SET TEXTINDEX true",
    "SET ATTRINDEX true",
    "SET FTINDEX true",
    "SET DIACRITICS false",
    "SET CASESENS false",
    "SET STEMMING false",
];

/// A logged-in BaseX session.
#[derive(Debug)]
pub struct BaseX {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    database: String,
}

fn hex_sha256(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The password digest sent at login.
#[must_use]
pub fn login_digest(password: &str, salt: &str, nonce: &str) -> String {
    hex_sha256(&(hex_sha256(&format!("{salt}{password}")) + nonce))
}

/// `s` with zero and `0xFF` bytes escaped, and the closing zero byte.
fn encode(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len() + 1);
    for &b in s.as_bytes() {
        if b == 0 || b == 0xFF {
            out.push(0xFF);
        }
        out.push(b);
    }
    out.push(0);
    out
}

/// Reads one string, undoing the escapes.
fn read_string(r: &mut impl BufRead) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    let mut escaped = false;
    loop {
        let buf = r.fill_buf()?;
        if buf.is_empty() {
            return Err(Error("BaseX closed the connection".into()));
        }
        let mut used = 0;
        let mut done = false;
        for &b in buf {
            used += 1;
            if escaped {
                out.push(b);
                escaped = false;
            } else if b == 0xFF {
                escaped = true;
            } else if b == 0 {
                done = true;
                break;
            } else {
                out.push(b);
            }
        }
        r.consume(used);
        if done {
            return Ok(out);
        }
    }
}

fn read_byte(r: &mut impl Read) -> Result<u8, Error> {
    let mut b = [0u8];
    r.read_exact(&mut b)?;
    Ok(b[0])
}

impl BaseX {
    /// Connects to `host:port` and logs in.
    ///
    /// # Errors
    /// If the server cannot be reached or refuses the login.
    pub fn connect(
        address: &str,
        user: &str,
        password: &str,
        database: &str,
    ) -> Result<Self, Error> {
        let stream = TcpStream::connect(address)
            .map_err(|e| Error(format!("cannot reach BaseX at {address}: {e}")))?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(Duration::from_secs(3600)))?;
        let mut writer = stream.try_clone()?;
        let mut reader = BufReader::new(stream);
        let hello = String::from_utf8_lossy(&read_string(&mut reader)?).into_owned();
        let nonce = hello
            .split_once(':')
            .map(|(_, n)| n.to_owned())
            .ok_or_else(|| Error(format!("unexpected BaseX greeting {hello:?}")))?;
        writer.write_all(&encode(user))?;
        writer.write_all(&encode(""))?;
        let algo = String::from_utf8_lossy(&read_string(&mut reader)?).into_owned();
        let salt = algo
            .split_once(':')
            .map(|(_, s)| s.to_owned())
            .ok_or_else(|| Error(format!("BaseX does not offer salted login: {algo:?}")))?;
        writer.write_all(&encode(&login_digest(password, &salt, &nonce)))?;
        if read_byte(&mut reader)? != 0 {
            return Err(Error("BaseX refused the login".into()));
        }
        Ok(Self {
            reader,
            writer,
            database: database.to_owned(),
        })
    }

    /// Runs one command and returns its result and info.
    ///
    /// # Errors
    /// If the command fails or the connection breaks.
    pub fn command(&mut self, command: &str) -> Result<(Vec<u8>, String), Error> {
        self.writer.write_all(&encode(command))?;
        let result = read_string(&mut self.reader)?;
        let info = String::from_utf8_lossy(&read_string(&mut self.reader)?).into_owned();
        if read_byte(&mut self.reader)? != 0 {
            return Err(Error(format!(
                "BaseX: {}",
                info.chars().take(400).collect::<String>()
            )));
        }
        Ok((result, info))
    }

    fn db(&self) -> String {
        format!("db:get({})", string_literal(&self.database))
    }
}

impl Database for BaseX {
    fn name(&self) -> &'static str {
        "BaseX"
    }

    fn load(&mut self, corpus: &Path) -> Result<(), Error> {
        for o in OPTIONS {
            self.command(o)?;
        }
        let dir = std::fs::canonicalize(corpus)?;
        self.command(&format!("DROP DB {}", self.database))?;
        self.command(&format!("CREATE DB {} {}", self.database, dir.display()))?;
        self.command("CLOSE")?;
        Ok(())
    }

    fn query_text(&self, lookup: &Lookup, count: bool) -> Option<String> {
        let v = string_literal(&lookup.value);
        let db = self.db();
        let mut prolog = "";
        let body = match lookup.kind {
            // Candidates from the full-text index (any text below the
            // lemma), then the lemma's whole value compared folded.
            Kind::Exact => {
                prolog = VALUE_FOLD;
                format!(
                    "{db}//lemma[.//text() contains text {v}][local:fold-value(string(.)) = {v}]"
                )
            }
            Kind::Prefix => {
                prolog = VALUE_FOLD;
                format!(
                    "(for $l in {db}//lemma[.//text() contains text {} using wildcards]\
                     [starts-with(local:fold-value(string(.)), {v})] \
                     order by string($l) collation {} return $l)[position() le 50]",
                    string_literal(&format!("{}.*", lookup.value)),
                    string_literal(CZECH)
                )
            }
            Kind::Path => format!("{db}//subEntry[@search = {v}]"),
            Kind::Phrase => format!(
                "(for $x score $s in {db}//(lemma | example)[text() contains text {v}] \
                 order by $s descending return $x)[position() le 20] ! ft:mark(.[text() contains text {v}])"
            ),
            Kind::Fetch => format!(
                "db:get({}, {})//entry[@search = {v}]",
                string_literal(&self.database),
                string_literal(lookup.document.as_deref()?)
            ),
        };
        Some(if count {
            format!("{prolog} count({body})")
        } else {
            format!("{prolog} {body}")
        })
    }

    fn run(&mut self, _lookup: &Lookup, query: &str) -> Result<(String, Answer), Error> {
        let (result, _) = self.command(&format!("XQUERY {query}"))?;
        let text = String::from_utf8_lossy(&result).into_owned();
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
    fn strings_escape_zero_and_ff() {
        assert_eq!(encode("ab"), b"ab\0");
        let raw = "a\0b";
        assert_eq!(encode(raw), b"a\xFF\0b\0");
        let mut r = BufReader::new(&b"a\xFF\0b\0rest"[..]);
        assert_eq!(read_string(&mut r).unwrap(), b"a\0b");
        let mut rest = Vec::new();
        r.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, b"rest");
    }

    #[test]
    fn login_digest_matches_basex() {
        // sha256(sha256("salt" + "pw") + "nonce"), computed independently.
        assert_eq!(
            login_digest("pw", "salt", "nonce"),
            hex_sha256(&format!("{}nonce", hex_sha256("saltpw")))
        );
        assert_eq!(
            hex_sha256("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
