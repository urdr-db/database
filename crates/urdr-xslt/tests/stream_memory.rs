//! The streaming executor (work package X-05) transforms a document much
//! larger than the memory it uses. Linux only: the peak is read from
//! `/proc/self/status`. The test is alone in its binary, so no other
//! test adds to the peak.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)] // Tests may unwrap.

use std::io::{Read, Write};

use urdr_xml_parse::ParseOptions;
use urdr_xslt::stream::Streamer;
use urdr_xslt::{CompileOptions, TransformOptions, read_stylesheet};

/// The process's peak resident memory, in bytes.
fn peak() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM:")).unwrap();
    let kb: u64 = line
        .trim_start_matches("VmHWM:")
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse()
        .unwrap();
    kb * 1024
}

/// About `n` × 200 bytes of orders, made as they are read, with a
/// `<special>` element after every thousandth.
struct Orders {
    n: u64,
    i: u64,
    buf: Vec<u8>,
    pos: usize,
    done: bool,
    read: u64,
}

impl Read for Orders {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.pos == self.buf.len() {
            if self.done {
                return Ok(0);
            }
            self.buf.clear();
            self.pos = 0;
            if self.i == self.n {
                self.buf.extend_from_slice(b"</orders>\n");
                self.done = true;
                continue;
            }
            let i = self.i;
            self.i += 1;
            write!(
                self.buf,
                r#"  <order id="{i}" region="r{}"><customer>Customer number {i}</customer><item sku="s{}"><qty>2</qty><price>{i}.50</price></item><note>Some note text for order {i}.</note></order>"#,
                i % 7,
                i % 1000
            )?;
            if i % 1000 == 999 {
                write!(self.buf, r#"<special n="{i}"><v>{i}</v></special>"#)?;
            }
            self.buf.push(b'\n');
        }
        let k = out.len().min(self.buf.len() - self.pos);
        out[..k].copy_from_slice(&self.buf[self.pos..self.pos + k]);
        self.pos += k;
        self.read += k as u64;
        Ok(k)
    }
}

#[test]
fn streams_in_bounded_memory() {
    let text = r#"<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" version="3.0">
      <xsl:mode streamable="yes" on-no-match="shallow-skip"/>
      <xsl:template match="/orders"><out><xsl:apply-templates/></out></xsl:template>
      <xsl:template match="special"><s n="{@n}"><xsl:value-of select="v"/></s></xsl:template>
    </xsl:stylesheet>"#;
    let s = read_stylesheet(
        text.as_bytes(),
        "file:///s/main.xsl",
        &CompileOptions::default(),
    )
    .unwrap();
    let streamer = Streamer::new(&s, None).unwrap().unwrap();
    let mut input = Orders {
        n: 250_000,
        i: 0,
        buf: b"<orders>\n".to_vec(),
        pos: 0,
        done: false,
        read: 0,
    };
    let mut out = Vec::new();
    let before = peak();
    let stats = streamer
        .run(
            &s,
            &mut input,
            ParseOptions::default(),
            &mut out,
            &TransformOptions::default(),
        )
        .unwrap();
    let grown = peak().saturating_sub(before);
    assert!(input.read > 45_000_000, "read {} bytes", input.read);
    assert_eq!(stats.bursts, 250);
    assert!(out.ends_with(br#"<s n="249999">249999</s></out>"#));
    // A tree of the document would take several times its size; the
    // streamed run holds one order at a time.
    assert!(
        grown < input.read / 4,
        "the peak grew by {grown} bytes for {} bytes of input",
        input.read
    );
}
