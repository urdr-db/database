//! Reading one document on several threads.
//!
//! A large document is cut into parts of about the same length, each
//! part is read by a thread of its own into a table of nodes, and the
//! tables are joined into the tree a single reader builds. Reading is
//! most of what a transformation of a large document with a small
//! stylesheet costs, and the parts do not depend on each other once
//! each knows which elements are open where it begins.
//!
//! In three steps:
//!
//! 1. **Finding the parts.** A part begins at a start or end tag near
//!    its even share of the text. A quick search of each part for its
//!    tags says which start tags the part leaves open and how many
//!    elements it closes that it did not open. From that, in the order
//!    of the document, come the start tags of the elements open where
//!    each part begins. The search is a guess: it does not read a tag.
//! 2. **Reading the parts.** The parser of a part is first given those
//!    start tags again, which puts it, its handler and the builder where
//!    a reader of the whole document is at that place: the same open
//!    elements, namespaces in scope and `xml:space`. Then it reads its
//!    part, to the end of the part and not of the document.
//! 3. **Joining.** The nodes each part made for the start tags read
//!    again are left out, the others follow the nodes of the parts
//!    before, and what a part added to an element that was already open
//!    is tied to that element ([`TreeBuilder`]'s `join`).
//!
//! The reader as it was stays the measure of what is right. Whatever is
//! not a plain document read without trouble is left to it: a document
//! that is not UTF-8 or declares XML 1.1, one with a document type
//! declaration (entities and attribute defaults would have to be known
//! to every part), one in which the search went wrong (the place a part
//! was to begin at lies in a comment, say), and one in which any part
//! meets an error. [`read_tree`] then answers `None`, the
//! caller reads the document with one parser, and the error it reports
//! is the one it always reported. So a document chosen to defeat the
//! division costs one more reading of it, spread over the threads, and
//! an eighth of that for the start tags read again; no more.
//!
//! Nothing is taken from the search on trust. The parser of a part
//! knows which start tags it has read and not closed, by their places in
//! the document. A part was read rightly if the part before it was, if
//! that part's parser came to the place this part begins at without an
//! error (then the place lies between two pieces of the document, and
//! not in a comment or an attribute value), and if the start tags this
//! part was given are the very ones that parser left open. The first
//! part begins at the start of the document. A division that fails any
//! of this is given up.
//!
//! The threads are the standard library's scoped threads, started for
//! one document and ended with it. How many a caller may use is the
//! caller's to know: it passes the number.

use std::sync::Arc;

use memchr::{memchr, memchr2, memchr2_iter, memmem};

use crate::encoding::Detected;
use crate::tree::Tree;
use crate::{Handler, Limits, ParseOptions, Parser, TreeBuilder, XmlError};

/// The least text of a part: below it, starting a thread and joining its
/// nodes cost more than reading the part beside the others gains.
const PART: usize = 256 << 10;

/// A [`Handler`] that builds a tree, as each part of a document read on
/// several threads has one.
///
/// What such a handler keeps from one event to the next may depend only
/// on the elements that are open and on what it was made with: each part
/// has a handler of its own, which is given the start tags of the open
/// elements and nothing else of what came before.
pub trait PartHandler: Handler {
    /// The builder the handler gives its nodes to.
    fn builder(&mut self) -> &mut TreeBuilder;

    /// The builder after the last event of the handler's part: anything
    /// the handler still holds is given to it, as before a start or end
    /// tag, since one follows.
    ///
    /// # Errors
    /// Whatever stops the handler.
    fn into_builder(self) -> Result<TreeBuilder, XmlError>;
}

impl PartHandler for TreeBuilder {
    fn builder(&mut self) -> &mut TreeBuilder {
        self
    }

    fn into_builder(self) -> Result<TreeBuilder, XmlError> {
        Ok(self)
    }
}

/// The settings of [`ParseOptions`] that every thread may have: all but
/// the resolver of external entities, which no part needs, since a
/// document with a document type declaration is not divided.
#[derive(Clone, Copy)]
struct Settings<'r> {
    namespaces: bool,
    limits: Limits,
    base_uri: Option<&'r str>,
    xml11: bool,
    unnamed: bool,
}

impl<'r> Settings<'r> {
    fn options(self) -> ParseOptions<'r> {
        ParseOptions {
            namespaces: self.namespaces,
            limits: self.limits,
            resolver: None,
            base_uri: self.base_uri,
            xml11: self.xml11,
            unnamed: self.unnamed,
        }
    }
}

/// What cutting a part into tags and text found.
struct Cut {
    /// How many elements the part closes that it did not open.
    closes: usize,
    /// The start tags it leaves open, outermost first: where each begins
    /// and ends in the document's text.
    opens: Vec<(usize, usize)>,
}

/// One part to read.
struct Part<'t> {
    /// The start tags of the elements open where the part begins, one
    /// after the other; `None` for the first part.
    before: Option<&'t [u8]>,
    text: &'t [u8],
    /// Where the part begins in the document.
    at: usize,
    /// The length the part's builder takes its document to have when it
    /// makes room: the first part makes room for the nodes of all.
    length: u64,
}

/// The start tags of the open elements are read again for each part. A
/// part is not read on its own if they are longer than this and longer
/// than an eighth of the part: an element with a megabyte of attributes
/// around the whole document would otherwise be read once for each part.
const AGAIN: usize = 16 << 10;

/// How far ahead of a place a part might begin at the end of a comment,
/// a CDATA section or a processing instruction is looked for.
const AHEAD: usize = 16 << 10;

/// Where a part that should begin at `from` does: at the next start or
/// end tag. A comment, a CDATA section and a processing instruction
/// begin no part, so that a text they lie in stays in one piece.
///
/// What looks like a tag may lie inside one of the three, as markup that
/// is commented out does. So if one of them ends a little further on
/// and does not begin before that, the place is taken to be inside it,
/// and the part begins after its end. This is a guess as well.
fn boundary(text: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        at += memchr(b'<', text.get(at..)?)?;
        if matches!(text.get(at + 1)?, b'!' | b'?') {
            at += 1;
            continue;
        }
        let ahead = text.get(at..text.len().min(at + AHEAD))?;
        let inside = [
            (&b"<!--"[..], &b"-->"[..]),
            (b"<![CDATA[", b"]]>"),
            (b"<?", b"?>"),
        ]
        .into_iter()
        .find_map(|(start, end)| {
            let ends = memmem::find(ahead, end)?;
            let before = ahead.get(..ends)?;
            memmem::find(before, start)
                .is_none()
                .then_some(ends + end.len())
        });
        match inside {
            Some(end) => at += end,
            None => return Some(at),
        }
    }
}

/// Looks through the part of `text` from `from` to `to` for its tags:
/// which start tags it leaves open and how many elements it closes that
/// it did not open. `None` if it has a document type declaration or
/// ends inside a comment, a CDATA section or a processing instruction.
///
/// This is a guess and may be a wrong one, since it reads no tag: it
/// looks for `<` and `>`, and in a start tag for the quotes around its
/// attribute values, which may hold a `>`. What it says of a part is
/// held to what the part's parser found before anything is built on it
/// ([`read_tree`]).
fn cut(text: &[u8], from: usize, to: usize) -> Option<Cut> {
    let part = text.get(from..to)?;
    let mut found = Cut {
        closes: 0,
        opens: Vec::new(),
    };
    let mut at = 0;
    'search: loop {
        // The start tag whose end is looked for: where it starts, how
        // far its quotes are read, and the quote that is open there.
        let mut tag: Option<(usize, usize, Option<u8>)> = None;
        for i in memchr2_iter(b'<', b'>', part.get(at..)?) {
            let i = at + i;
            if part.get(i) == Some(&b'>') {
                let Some((start, mut read, mut quote)) = tag else {
                    continue;
                };
                // Each byte of a tag is looked at once for its quotes,
                // however many `>` its values hold.
                while let Some(rest) = part.get(read..i) {
                    let next = match quote {
                        Some(q) => memchr(q, rest),
                        None => memchr2(b'"', b'\'', rest),
                    };
                    let Some(next) = next else {
                        break;
                    };
                    quote = match quote {
                        Some(_) => None,
                        None => rest.get(next).copied(),
                    };
                    read += next + 1;
                }
                if quote.is_some() {
                    tag = Some((start, i, quote));
                    continue;
                }
                tag = None;
                if part.get(i.wrapping_sub(1)) != Some(&b'/') {
                    found.opens.push((from + start, from + i + 1));
                }
                continue;
            }
            let rest = part.get(i..)?;
            let skip = |start: &[u8], end: &[u8]| {
                let inside = rest.get(start.len()..)?;
                Some(start.len() + memmem::find(inside, end)? + end.len())
            };
            at = i + match rest.get(1)? {
                b'/' => {
                    tag = None;
                    if found.opens.pop().is_none() {
                        found.closes += 1;
                    }
                    continue;
                }
                b'!' if rest.starts_with(b"<!--") => skip(b"<!--", b"-->")?,
                b'!' if rest.starts_with(b"<![CDATA[") => skip(b"<![CDATA[", b"]]>")?,
                b'!' => return None,
                b'?' => skip(b"<?", b"?>")?,
                _ => {
                    tag = Some((i, i, None));
                    continue;
                }
            };
            continue 'search;
        }
        return Some(found);
    }
}

/// Runs `run` for each of `jobs`, the first on this thread and each of
/// the others on a thread of its own, and gives the results in the order
/// of the jobs. A job whose thread cannot be started runs on this thread.
/// `None` if a thread panicked; every thread has ended by then.
fn each<T: Sync, R: Send>(jobs: &[T], run: impl Fn(&T) -> R + Sync) -> Option<Vec<R>> {
    let (first, others) = jobs.split_first()?;
    let run = &run;
    std::thread::scope(|scope| {
        let started: Vec<_> = others
            .iter()
            .map(|job| {
                std::thread::Builder::new()
                    .spawn_scoped(scope, move || run(job))
                    .map_err(|_| job)
            })
            .collect();
        let mut results = vec![Some(run(first))];
        for thread in started {
            results.push(match thread {
                Ok(thread) => thread.join().ok(),
                Err(job) => Some(run(job)),
            });
        }
        results.into_iter().collect()
    })
}

/// Runs `run` on each of `jobs`, the first on this thread and each of
/// the others on a thread of its own, as [`each`] does. `None` if a
/// thread panicked; every thread has ended by then.
pub(crate) fn each_of<T: Send>(jobs: &mut [T], run: impl Fn(&mut T) + Sync) -> Option<()> {
    let Some((first, others)) = jobs.split_first_mut() else {
        return Some(());
    };
    let run = &run;
    std::thread::scope(|scope| {
        let mut started = Vec::new();
        for job in others {
            // A job is taken by its thread, or, when the thread cannot
            // be started and its closure comes back unused, by this one.
            let work = std::sync::Arc::new(std::sync::Mutex::new(Some(job)));
            let theirs = std::sync::Arc::clone(&work);
            let thread = std::thread::Builder::new().spawn_scoped(scope, move || {
                let job = theirs.lock().ok().and_then(|mut job| job.take());
                if let Some(job) = job {
                    run(job);
                }
            });
            started.push((thread, work));
        }
        run(first);
        let mut done = true;
        for (thread, work) in started {
            match thread {
                Ok(thread) => done &= thread.join().is_ok(),
                Err(_) => match work.lock().ok().and_then(|mut job| job.take()) {
                    Some(job) => run(job),
                    None => done = false,
                },
            }
        }
        done.then_some(())
    })
}

/// A part that was read: the builder at its end, how many of the
/// elements open where it begins it leaves open, and the start tags of
/// its own that it leaves open, by their places in the document.
type Read = (TreeBuilder, usize, Vec<(usize, usize)>);

/// Reads one part with a handler of its own.
fn read_part<H: PartHandler>(
    part: &Part<'_>,
    detected: Detected,
    settings: Settings<'_>,
    make: &(dyn Fn(&ParseOptions<'_>) -> H + Sync),
) -> Option<Read> {
    let options = settings.options();
    let mut handler = make(&options);
    let mut parser = match part.before {
        None => Parser::part(part.text, true, detected, options),
        Some(before) => {
            let mut parser = Parser::part(before, false, detected, options);
            while parser.read(&mut handler).ok()? {}
            handler.builder().begin_part().ok()?;
            parser.continue_with(part.text, part.at);
            parser
        }
    };
    while parser.read(&mut handler).ok()? {
        handler.builder().progress(parser.position(), part.length);
    }
    if parser.document_type().is_some() {
        return None;
    }
    let (outer, opened) = parser.left_open()?;
    let opened = opened.to_vec();
    Some((handler.into_builder().ok()?, outer, opened))
}

/// Reads the document `input` on up to `threads` threads, this one among
/// them, each part with a handler `make` gives it (made on the thread
/// that reads the part, with the options to make its builder with:
/// [`TreeBuilder::located`]). The answer is the builder a single reader
/// has after the last event of the document, to be finished as that one
/// is.
///
/// `None` means that nothing was built and the caller reads the document
/// with one parser, which also reports its error if it has one: for a
/// document under half a megabyte, with `threads` below two, and for
/// every document the [module](self) leaves to the single reader.
#[must_use]
pub fn read_tree<H: PartHandler>(
    input: &[u8],
    options: ParseOptions<'_>,
    threads: usize,
    make: &(dyn Fn(&ParseOptions<'_>) -> H + Sync),
) -> Option<TreeBuilder> {
    divided(input, options, threads.min(threads_for(input.len())), make)
}

/// [`read_tree`] in `parts` parts or fewer, whatever the length of the
/// document.
pub(crate) fn divided<H: PartHandler>(
    input: &[u8],
    options: ParseOptions<'_>,
    parts: usize,
    make: &(dyn Fn(&ParseOptions<'_>) -> H + Sync),
) -> Option<TreeBuilder> {
    if parts < 2 {
        return None;
    }
    let (detected, text) = Parser::in_place(input, &options)?;
    let mut bounds = vec![0];
    for part in 1..parts {
        if let Some(at) = boundary(text, text.len() / parts * part)
            && bounds.last().is_some_and(|last| at > *last)
        {
            bounds.push(at);
        }
    }
    bounds.push(text.len());
    let ranges: Vec<(usize, usize)> = bounds.windows(2).map(|w| (w[0], w[1])).collect();
    if ranges.len() < 2 {
        return None;
    }
    let cuts = each(&ranges, |&(from, to)| cut(text, from, to))?;
    // The start tags open where each part begins, from what the parts
    // before it open and close.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut before: Vec<Vec<u8>> = Vec::new();
    let mut guessed = Vec::new();
    for (part, found) in cuts.into_iter().enumerate() {
        let found = found?;
        if part > 0 {
            // A part outside the root element is not worth a thread.
            if open.is_empty() {
                return None;
            }
            let mut tags = Vec::new();
            for &(from, to) in &open {
                tags.extend_from_slice(text.get(from..to)?);
            }
            // Each part reads these again, so they are to be little
            // beside the part.
            let (from, to) = *ranges.get(part)?;
            if tags.len() > AGAIN.max((to - from) / 8) {
                return None;
            }
            before.push(tags);
        }
        guessed.push(open.clone());
        open.truncate(open.len().checked_sub(found.closes)?);
        open.extend(found.opens);
    }
    if !open.is_empty() {
        return None;
    }
    let settings = Settings {
        namespaces: options.namespaces,
        limits: options.limits,
        base_uri: options.base_uri,
        xml11: options.xml11,
        unnamed: options.unnamed,
    };
    let mut jobs = Vec::new();
    for (part, &(from, to)) in ranges.iter().enumerate() {
        let own = text.get(from..to)?;
        jobs.push(match part.checked_sub(1) {
            None => Part {
                before: None,
                text: own,
                at: from,
                length: text.len() as u64,
            },
            Some(i) => Part {
                before: Some(before.get(i)?),
                text: own,
                at: from,
                length: own.len() as u64,
            },
        });
    }
    let read = each(&jobs, |part| read_part(part, detected, settings, make))?;
    // Each part was read from the start tags the search guessed to be
    // open where it begins. They are the open ones if they are the very
    // tags the part before left open, as its parser knows them; and that
    // parser read to the place the part begins at without an error, so
    // the place is between two pieces of the document.
    let mut built = Vec::new();
    let mut open: Vec<(usize, usize)> = Vec::new();
    for (part, read) in read.into_iter().enumerate() {
        let (builder, outer, opened) = read?;
        if guessed.get(part)? != &open {
            return None;
        }
        open.truncate(outer);
        open.extend(opened);
        built.push(builder);
    }
    if !open.is_empty() {
        return None;
    }
    TreeBuilder::join(built)
}

/// How many threads a document of `len` bytes can be read on: one for
/// each part of the least length. Below two it is read by the single
/// reader, whatever number [`read_tree`] is given, so a caller that has
/// to take its threads from somebody takes no more than this, less the
/// one it is on.
#[must_use]
pub fn threads_for(len: usize) -> usize {
    len / PART
}

/// [`parse_tree`](crate::parse_tree) on up to `threads` threads: the
/// same tree, and the same error for a document that has one.
///
/// # Errors
/// As [`parse_tree`](crate::parse_tree).
pub fn parse_tree_on(
    input: &[u8],
    options: ParseOptions<'_>,
    threads: usize,
) -> Result<Arc<Tree>, XmlError> {
    match read_tree(input, options, threads, &|options| {
        TreeBuilder::located(options)
    }) {
        Some(builder) => builder.finish(),
        None => crate::parse_tree(input, options),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::tree::differs;

    /// The tree of `xml` read in `parts` parts, if it can be divided.
    fn in_parts(xml: &[u8], options: ParseOptions<'_>, parts: usize) -> Option<Arc<Tree>> {
        divided(xml, options, parts, &|options| {
            TreeBuilder::located(options)
        })
        .map(|builder| builder.finish().unwrap())
    }

    /// Reads `xml` in two to nine parts and holds each tree to the tree
    /// of the single reader; how many of them were divided.
    fn same(xml: &[u8], options: ParseOptions<'_>) -> usize {
        let whole = crate::parse_tree(xml, options);
        let mut divided = 0;
        for parts in 2..10 {
            if let Some(tree) = in_parts(xml, options, parts) {
                let whole = whole
                    .as_ref()
                    .unwrap_or_else(|e| panic!("{parts} parts read what one reader refuses: {e}"));
                if let Some(difference) = differs(whole, &tree) {
                    panic!(
                        "{parts} parts: {difference}\n{}",
                        String::from_utf8_lossy(xml)
                    );
                }
                divided += 1;
            }
        }
        divided
    }

    #[test]
    fn parts_give_the_tree_of_one_reader() {
        let options = ParseOptions {
            base_uri: Some("file:///d/doc.xml"),
            ..ParseOptions::default()
        };
        let xml = "<?xml version='1.0'?><!-- before --><r xmlns='urn:d' xmlns:p='urn:p' xml:space='preserve' a='1'>\n \
            <p:a x='1' p:y='2'>text &amp; more<b/>tail<![CDATA[ <c> ]]>end</p:a>  <a xmlns='' xml:base='sub/'><b xml:id='i1'>one</b>\n<b>two</b></a>\
            <!-- <not a='tag'> --><?pi <neither> ?><c xmlns:q='urn:q'><q:d><e><f>deep</f> </e></q:d><q:d/></c>\n\
            <g>&#x41;&lt;&gt;</g><h a='&lt;b>' b=\"it's > that\"/><i><i><i><i/></i></i></i>last</r><!-- after --><?end?>\n";
        assert_eq!(same(xml.as_bytes(), options), 8);
        // Markup that is commented out begins no part, nor does what
        // looks like a tag in a CDATA section or a processing
        // instruction.
        let mut hidden = String::from("<r>");
        for i in 0..40 {
            hidden.push_str(&format!(
                "<!-- <a n='{i}'><b>{i}</b></a> --><a/><![CDATA[<a><b>]]><?pi <a n='{i}'> ?>"
            ));
        }
        hidden.push_str("</r>");
        assert_eq!(same(hidden.as_bytes(), options), 8);
        // A part begins at every tag of the document in turn.
        let mut longer = String::from("<r>");
        for i in 0..40 {
            longer.push_str(&format!("<a n='{i}'><b>{i}</b> <c/>t{i}</a>\n"));
        }
        longer.push_str("</r>");
        assert_eq!(same(longer.as_bytes(), options), 8);
        assert_eq!(same(longer.as_bytes(), ParseOptions::default()), 8);
        let unnamed = ParseOptions {
            unnamed: true,
            ..options
        };
        assert_eq!(same(longer.as_bytes(), unnamed), 8);
        let plain = ParseOptions {
            namespaces: false,
            ..options
        };
        assert_eq!(same(xml.as_bytes(), plain), 8);
    }

    #[test]
    fn what_is_not_plain_is_left_to_one_reader() {
        let options = ParseOptions::default();
        let body = "<a>1</a><a>2</a><a>3</a><a>4</a><a>5</a><a>6</a>";
        for xml in [
            // A document type declaration.
            format!("<!DOCTYPE r [<!ENTITY e 'x'>]><r>{body}</r>"),
            format!("<!DOCTYPE r><r>{body}</r>"),
            // Errors, wherever they lie.
            format!("<r>{body}<a></r>"),
            format!("<r><a></b>{body}</r>"),
            format!("<r>{body}</r><r/>"),
            format!("<r>{body}"),
            body.to_owned(),
            format!("<r>{body}&none;{body}</r>"),
            format!("<r>{body}<a x='1' x='2'/>{body}</r>"),
            format!("<r>{body}<p:a/>{body}</r>"),
            format!("<r>{body}</r>text"),
            format!("<r>{body}<!-- -- -->{body}</r>"),
            format!("<r>{body}\u{1}{body}</r>"),
            // Start tags too long to read again for every part.
            format!("<r x='{}'>{body}</r>", "x".repeat(AGAIN + 1)),
            // Nothing to divide.
            "<r/>".to_owned(),
            String::new(),
        ] {
            assert_eq!(same(xml.as_bytes(), options), 0, "{xml}");
            assert_eq!(
                parse_tree_on(xml.as_bytes(), options, 4).map(|_| ()),
                crate::parse_tree(xml.as_bytes(), options).map(|_| ()),
                "{xml}"
            );
        }
        // Not UTF-8, and not valid UTF-8.
        let utf16: Vec<u8> = "\u{feff}<r><a>1</a><a>2</a><a>3</a></r>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(same(&utf16, options), 0);
        assert_eq!(same(b"<r><a>1</a><a>\xff</a><a>3</a></r>", options), 0);
        // XML 1.1, when it is read as such.
        let xml11 = format!("<?xml version='1.1'?><r>{body}</r>");
        let as11 = ParseOptions {
            xml11: true,
            ..options
        };
        assert_eq!(same(xml11.as_bytes(), as11), 0);
        // A place to begin at that lies in a comment or a CDATA section
        // begins no part there.
        let hidden = format!("<r><!--{body}{body}--><![CDATA[{body}{body}]]></r>");
        same(hidden.as_bytes(), options);
        // A byte order mark is no hindrance.
        let marked = format!("\u{feff}<r>{body}</r>");
        assert!(same(marked.as_bytes(), options) > 0);
    }

    /// Every file below `dir` that is there, read in parts and in one
    /// piece, with and without namespaces; how many files, and how many
    /// divisions held.
    fn files_below(dir: std::path::PathBuf) -> (usize, usize) {
        let mut stack = vec![dir];
        let (mut files, mut divided) = (0, 0);
        while let Some(d) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&d) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if let Ok(bytes) = std::fs::read(&path) {
                    let base = format!("file://{}", path.display());
                    let options = ParseOptions {
                        base_uri: Some(&base),
                        ..ParseOptions::default()
                    };
                    divided += same(&bytes, options);
                    let plain = ParseOptions {
                        namespaces: false,
                        xml11: true,
                        ..options
                    };
                    divided += same(&bytes, plain);
                    files += 1;
                }
            }
        }
        (files, divided)
    }

    /// The documents of the repository, and every file of the XML
    /// conformance suite when it is there: well-formed or not, each is
    /// read in parts as it is read in one piece, or not in parts at all.
    #[test]
    fn documents_at_hand() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata");
        let (files, divided) = files_below(root.join("fixtures"));
        println!("{files} fixtures, {divided} divisions");
        assert!(files > 0 && divided > 0);
        let suite = std::env::var_os("URDR_XMLCONF_DIR")
            .map_or_else(|| root.join("xmlconf"), std::path::PathBuf::from);
        let (files, divided) = files_below(suite);
        println!("{files} files of the conformance suite, {divided} divisions");
    }

    /// Pieces that documents are made of, so that random documents are
    /// mostly markup, often right and often almost right.
    const PIECES: &[&str] = &[
        "<a>",
        "</a>",
        "<b x='1'>",
        "</b>",
        "<c/>",
        "<p:d xmlns:p='urn:p'>",
        "</p:d>",
        "<p:e/>",
        "<e xmlns='urn:e' y=\"a>b\">",
        "</e>",
        "<f xml:space='preserve'>",
        "</f>",
        "<g xml:base='g/' xml:id='i'>",
        "</g>",
        "<h a='<'>",
        "text",
        " ",
        "\n",
        "&amp;",
        "&#65;",
        "&none;",
        "<!-- c -->",
        "<!-- <a> -->",
        "<!--",
        "-->",
        "<![CDATA[ <b> ]]>",
        "<![CDATA[",
        "]]>",
        "<?pi <c> ?>",
        "<?",
        "?>",
        "<",
        ">",
        "/>",
        "</",
        "'",
        "\"",
        "<!DOCTYPE a>",
    ];

    /// A well-formed element with what the pieces above have, nested as
    /// `shape` says: each number picks what comes next.
    fn element(shape: &mut std::slice::Iter<'_, u8>, depth: usize, out: &mut String) {
        const NAMES: &[&str] = &["a", "b", "p:c", "d", "q:e"];
        const ATTRIBUTES: &[&str] = &[
            "",
            " x='1'",
            " y=\"a>b\" z='&lt;c>'",
            " xmlns:p='urn:p2'",
            " xmlns='urn:d'",
            " xmlns=''",
            " xml:space='preserve'",
            " xml:space='default' p:w='&#65;'",
        ];
        let pick = |shape: &mut std::slice::Iter<'_, u8>| usize::from(*shape.next().unwrap_or(&0));
        let name = NAMES[pick(shape) % NAMES.len()];
        let attributes = ATTRIBUTES[pick(shape) % ATTRIBUTES.len()];
        out.push_str(&format!("<{name}{attributes}"));
        let children = pick(shape) % 5;
        if children == 0 || depth > 6 {
            out.push_str("/>");
            return;
        }
        out.push('>');
        for _ in 0..children {
            match pick(shape) % 9 {
                0 => out.push_str("text"),
                1 => out.push_str(" \n "),
                2 => out.push_str("a &amp; b &#x3c;"),
                3 => out.push_str("<!-- <a> c -->"),
                4 => out.push_str("<![CDATA[<b>]]>"),
                5 => out.push_str("<?pi <c> ?>"),
                _ => element(shape, depth + 1, out),
            }
        }
        out.push_str(&format!("</{name}>"));
    }

    proptest::proptest! {
        #[test]
        fn random_pieces(picks in proptest::collection::vec(0..PIECES.len(), 0..60)) {
            let body: String = picks.iter().map(|i| PIECES[*i]).collect();
            for xml in [format!("<r>{body}</r>"), body] {
                same(xml.as_bytes(), ParseOptions::default());
                same(
                    xml.as_bytes(),
                    ParseOptions {
                        namespaces: false,
                        ..ParseOptions::default()
                    },
                );
            }
        }

        #[test]
        fn random_documents(shape in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..400)) {
            let mut xml = String::from("<?xml version='1.0'?>\n<r xmlns:p='urn:p' xmlns:q='urn:q'>");
            let mut shape = shape.iter();
            while shape.len() > 0 {
                element(&mut shape, 0, &mut xml);
            }
            xml.push_str("</r>\n<!-- end -->");
            let options = ParseOptions::default();
            proptest::prop_assert!(crate::parse_tree(xml.as_bytes(), options).is_ok(), "{}", xml);
            same(xml.as_bytes(), options);
        }
    }

    #[test]
    fn a_large_document_is_read_on_several_threads() {
        let mut xml = String::from("<dictionary xmlns:x='urn:x'>\n");
        let mut i = 0;
        while xml.len() < 3 * PART {
            xml.push_str(&format!(
                "  <entry n='{i}'><form><x:lemma>w{i}</x:lemma><pc>,</pc></form>\n    <sense>s &amp; {i}</sense></entry>\n"
            ));
            i += 1;
        }
        xml.push_str("</dictionary>\n");
        let options = ParseOptions::default();
        let whole = crate::parse_tree(xml.as_bytes(), options).unwrap();
        for threads in [2, 3, 4, 8] {
            let builder = read_tree(xml.as_bytes(), options, threads, &|options| {
                TreeBuilder::located(options)
            });
            let tree = builder.unwrap().finish().unwrap();
            assert_eq!(differs(&whole, &tree), None, "{threads} threads");
            let tree = parse_tree_on(xml.as_bytes(), options, threads).unwrap();
            assert_eq!(differs(&whole, &tree), None, "{threads} threads");
        }
        // One thread, and a small document, are the single reader's.
        assert!(read_tree(xml.as_bytes(), options, 1, &|o| TreeBuilder::located(o)).is_none());
        assert!(read_tree(b"<r><a/><a/></r>", options, 4, &|o| TreeBuilder::located(o)).is_none());
    }
}
