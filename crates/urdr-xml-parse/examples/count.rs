//! Parses a file and prints the number of events and the time taken:
//! `count FILE` reads the file as a stream, `count FILE --memory` reads it
//! into memory first and parses it there, and `count FILE --read` does
//! that with a handler (`Parser::read`) instead of events.
use urdr_xml_parse::{Event, Handler, NameRef, Parser, StartTag, XmlError};

/// Counts what it is given.
struct Count(u64);

impl Handler for Count {
    fn start_element(&mut self, _start: &StartTag<'_>) -> Result<(), XmlError> {
        self.0 += 1;
        Ok(())
    }

    fn end_element(&mut self, _name: &NameRef<'_>) -> Result<(), XmlError> {
        self.0 += 1;
        Ok(())
    }

    fn text(&mut self, _text: &str) -> Result<(), XmlError> {
        self.0 += 1;
        Ok(())
    }

    fn event(&mut self, _event: Event, _location: Option<&str>) -> Result<(), XmlError> {
        self.0 += 1;
        Ok(())
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("usage: count FILE [--memory | --read]");
    let mode = args.next().unwrap_or_default();
    let memory = mode == "--memory" || mode == "--read";
    let bytes = if memory {
        std::fs::read(&path).expect("read")
    } else {
        Vec::new()
    };
    let start = std::time::Instant::now();
    let mut parser = if memory {
        Parser::from_bytes(&bytes, Default::default())
    } else {
        Parser::new(
            std::fs::File::open(&path).expect("open"),
            Default::default(),
        )
    }
    .expect("start");
    let mut n = 0u64;
    if mode == "--read" {
        let mut count = Count(0);
        while parser.read(&mut count).expect("parse") {}
        // Pieces of text, where the events count whole texts.
        n = count.0;
    } else {
        while parser.next_event().expect("parse").is_some() {
            n += 1;
        }
    }
    println!("{n} events in {:?}", start.elapsed());
}
