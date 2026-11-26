//! Parses a file and prints the number of events and the time taken:
//! `count FILE` reads the file as a stream, `count FILE --memory` reads it
//! into memory first and parses it there.
fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: count FILE [--memory]");
    let memory = args.next().is_some_and(|a| a == "--memory");
    let bytes = if memory {
        std::fs::read(&path).expect("read")
    } else {
        Vec::new()
    };
    let start = std::time::Instant::now();
    let mut parser = if memory {
        urdr_xml_parse::Parser::from_bytes(&bytes, Default::default())
    } else {
        urdr_xml_parse::Parser::new(
            std::fs::File::open(&path).expect("open"),
            Default::default(),
        )
    }
    .expect("start");
    let mut n = 0u64;
    while parser.next_event().expect("parse").is_some() {
        n += 1;
    }
    println!("{n} events in {:?}", start.elapsed());
}
