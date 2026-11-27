//! Fuzzes the XML parser: whatever the bytes, it must return events or an
//! error without panicking, a document it accepts must be accepted again
//! with namespace processing off, and reading the bytes from memory
//! (`Parser::from_bytes`) must give the events and the error that reading
//! them as a stream gives, to a handler (`Parser::read`) too.
#![no_main]

use libfuzzer_sys::fuzz_target;
use urdr_xml_parse::{
    Event, Handler, Limits, NameRef, ParseOptions, Parser, StartTag, XmlError,
};

/// Keeps what a handler is given as events, the pieces of a text joined.
struct Recorder(Vec<Event>);

impl Handler for Recorder {
    fn start_element(&mut self, start: &StartTag<'_>) -> Result<(), XmlError> {
        self.0.push(Event::StartElement(start.to_start_element()));
        Ok(())
    }

    fn end_element(&mut self, name: &NameRef<'_>) -> Result<(), XmlError> {
        self.0.push(Event::EndElement(name.to_qname()));
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), XmlError> {
        match self.0.last_mut() {
            Some(Event::Text(before)) => before.push_str(text),
            _ => self.0.push(Event::Text(text.to_owned())),
        }
        Ok(())
    }

    fn event(&mut self, event: Event, _location: Option<&str>) -> Result<(), XmlError> {
        self.0.push(event);
        Ok(())
    }
}

fn handled(parser: Result<Parser<'_>, XmlError>) -> (Vec<Event>, Option<XmlError>) {
    let mut recorder = Recorder(Vec::new());
    let mut parser = match parser {
        Ok(p) => p,
        Err(e) => return (recorder.0, Some(e)),
    };
    loop {
        match parser.read(&mut recorder) {
            Ok(true) => {}
            Ok(false) => return (recorder.0, None),
            Err(e) => return (recorder.0, Some(e)),
        }
    }
}

fn drain(parser: Result<Parser<'_>, XmlError>) -> (Vec<Event>, Option<XmlError>) {
    let mut events = Vec::new();
    let mut parser = match parser {
        Ok(p) => p,
        Err(e) => return (events, Some(e)),
    };
    loop {
        match parser.next_event() {
            Ok(Some(e)) => events.push(e),
            Ok(None) => return (events, None),
            Err(e) => return (events, Some(e)),
        }
    }
}

fn run(data: &[u8], namespaces: bool) -> bool {
    let options = ParseOptions {
        namespaces,
        // Small limits keep each run fast.
        limits: Limits {
            max_depth: 256,
            max_entity_expansions: 1_000,
            max_expanded_bytes: 1 << 20,
            ..Limits::default()
        },
        ..ParseOptions::default()
    };
    let stream = drain(Parser::new(data, options));
    let memory = drain(Parser::from_bytes(data, options));
    assert!(stream == memory, "a stream and memory are read differently");
    // A handler is given the same; before an error it may hold one text
    // more, which the events would have joined with what follows.
    let (mut given, error) = handled(Parser::from_bytes(data, options));
    assert!(error == memory.1, "a handler gets another error");
    if error.is_some() && given.len() == memory.0.len() + 1 {
        assert!(matches!(given.pop(), Some(Event::Text(_))));
    }
    assert!(given == memory.0, "a handler is given other events");
    stream.1.is_none()
}

fuzz_target!(|data: &[u8]| {
    if run(data, true) {
        assert!(run(data, false), "accepted with namespaces but not without");
    }
});
