//! Parses a file and prints the number of events and the time taken.
fn main() {
    let path = std::env::args().nth(1).expect("usage: count FILE");
    let file = std::fs::File::open(&path).expect("open");
    let start = std::time::Instant::now();
    let mut parser = urdr_xml_parse::Parser::new(file, Default::default()).expect("start");
    let mut n = 0u64;
    while parser.next_event().expect("parse").is_some() {
        n += 1;
    }
    println!("{n} events in {:?}", start.elapsed());
}
