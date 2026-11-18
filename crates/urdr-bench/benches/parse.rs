//! Parse-only baseline over XMark documents.
//!
//! Until `urdr-xml-parse` (P0-12) exists this measures the raw `quick-xml`
//! event stream it will be built on, decoding every name, attribute and
//! text node. When P0-12 lands, a `urdr-xml-parse` group is added next to
//! it, so the overhead of our layer is visible.

use std::path::Path;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use quick_xml::Reader;
use quick_xml::events::Event;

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
            Ok(Event::Text(t)) => work += t.xml10_content().map_or(0, |s| s.len()),
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => panic!("XMark document is not well-formed: {e}"),
        }
        buf.clear();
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
    }
    group.finish();
}

criterion_group!(benches, parse);
criterion_main!(benches);
