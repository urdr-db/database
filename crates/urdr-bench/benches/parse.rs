//! Parse-only throughput over XMark documents.
//!
//! `quick-xml` is the raw event stream `urdr-xml-parse` is built on,
//! decoding every name, attribute and text node; `urdr-xml-parse` is the
//! parser the database stores documents with (namespaces on, as
//! `NodeStore::store_xml` parses). The gap between the two is the cost of
//! our layer: well-formedness and namespace checks, and the owned names,
//! attributes and text of each event. `urdr-xml-parse-read` reads the
//! same document from memory with a `Handler` (`Parser::read`), the road
//! that borrows tags and text instead of making owned events, as
//! `parse_tree` reads.

use std::path::Path;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use quick_xml::Reader;
use quick_xml::events::Event;
use urdr_xml_parse::{
    Event as UrdrEvent, Handler, NameRef, ParseOptions, Parser, StartTag, XmlError,
};

fn scan(data: &[u8]) -> usize {
    let mut reader = Reader::from_reader(data);
    let mut buf = Vec::new();
    let mut work = 0usize;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e) | Event::Empty(e)) => {
                work += e.name().as_ref().len();
                for a in e.attributes().flatten() {
                    work += a.value.len();
                }
            }
            Ok(Event::Text(t)) => work += t.xml10_content().len(),
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => panic!("XMark document is not well-formed: {e}"),
        }
        buf.clear();
    }
    work
}

fn urdr(data: &[u8]) -> usize {
    let mut parser = Parser::new(data, ParseOptions::default()).expect("open XMark document");
    let mut work = 0usize;
    while let Some(event) = parser
        .next_event()
        .unwrap_or_else(|e| panic!("XMark document is not well-formed: {e}"))
    {
        match event {
            UrdrEvent::StartElement(e) => {
                work += e.name.local.len();
                for a in &e.attributes {
                    work += a.value.len();
                }
            }
            UrdrEvent::Text(t) => work += t.len(),
            _ => {}
        }
    }
    work
}

/// Does the work [`urdr`] does with each event, given borrowed tags.
struct Work(usize);

impl Handler for Work {
    fn start_element(&mut self, start: &StartTag<'_>) -> Result<(), XmlError> {
        self.0 += start.name.local.len();
        for a in start.attributes {
            self.0 += a.value.len();
        }
        Ok(())
    }

    fn end_element(&mut self, _name: &NameRef<'_>) -> Result<(), XmlError> {
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), XmlError> {
        self.0 += text.len();
        Ok(())
    }

    fn event(&mut self, _event: UrdrEvent, _location: Option<&str>) -> Result<(), XmlError> {
        Ok(())
    }
}

fn urdr_read(data: &[u8]) -> usize {
    let mut parser =
        Parser::from_bytes(data, ParseOptions::default()).expect("open XMark document");
    let mut work = Work(0);
    while parser
        .read(&mut work)
        .unwrap_or_else(|e| panic!("XMark document is not well-formed: {e}"))
    {}
    work.0
}

fn parse(c: &mut Criterion) {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("xmark");
    let mut group = c.benchmark_group("parse");
    group.sample_size(10);
    for scale in urdr_bench::scales() {
        let path = urdr_bench::xmark_file(&dir, scale).expect("generate XMark document");
        let data = std::fs::read(&path).expect("read XMark document");
        group.throughput(Throughput::Bytes(data.len() as u64));
        group.bench_with_input(BenchmarkId::new("quick-xml", scale), &data, |b, d| {
            b.iter(|| scan(std::hint::black_box(d)));
        });
        group.bench_with_input(BenchmarkId::new("urdr-xml-parse", scale), &data, |b, d| {
            b.iter(|| urdr(std::hint::black_box(d)));
        });
        group.bench_with_input(
            BenchmarkId::new("urdr-xml-parse-read", scale),
            &data,
            |b, d| {
                b.iter(|| urdr_read(std::hint::black_box(d)));
            },
        );
    }
    group.finish();
}

criterion_group!(benches, parse);
criterion_main!(benches);
