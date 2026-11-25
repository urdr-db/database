//! Parse-only throughput over XMark documents.
//!
//! `quick-xml` is the raw event stream `urdr-xml-parse` is built on,
//! decoding every name, attribute and text node; `urdr-xml-parse` is the
//! parser the database stores documents with (namespaces on, as
//! `NodeStore::store_xml` parses). The gap between the two is the cost of
//! our layer: well-formedness and namespace checks, and the owned names,
//! attributes and text of each event.

use std::path::Path;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use quick_xml::Reader;
use quick_xml::events::Event;
use urdr_xml_parse::{Event as UrdrEvent, ParseOptions, Parser};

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
    }
    group.finish();
}

criterion_group!(benches, parse);
criterion_main!(benches);
