//! A seeded generator for dictionary data shaped like the Haller Czech
//! thesaurus fixture (`testdata/fixtures/haller1_0001-0017.xml`).
//!
//! The generator uses the fixture as a template. Each generated sub-entry
//! copies the markup of one of the fixture's 55 sub-entries (`form`,
//! `lemma`, `usg`, `example`, `variant` and the rest, with their nesting
//! and indentation) and fills it with made-up Czech-like words of about
//! the same length. Sub-entries are drawn so that every round of 55 uses
//! each template once, so element and text ratios match the fixture even
//! in small outputs.
//!
//! Like the real data, the output is many files of 17 entries each, with
//! the fixture's prolog (`xml-stylesheet` PI, no-namespace `TEI` root,
//! `xsi:noNamespaceSchemaLocation`). Entries are numbered across the whole
//! corpus. The first lemma of every sub-entry is a unique headword, and
//! the `search` attributes hold its accent-free form, so an
//! accent-insensitive lookup finds exactly one sub-entry.
//!
//! Output depends only on the seed. A smaller corpus is a prefix of a
//! larger one with the same seed, except that its last file may be cut
//! short.

use std::io;

use crate::fixtures::HALLER;
use crate::rng::{Bag, Rng};
use crate::template::{Piece, Seg, Vocab, matching_end, set_attr, tokenize};
use crate::words::{Lang, fold, headword, push_cased};

/// Default seed, so that corpora are identical everywhere.
pub const DEFAULT_SEED: u64 = 0x4841_4C4C_4552; // "HALLER"

/// Entries per file, as in the fixture.
pub const ENTRIES_PER_FILE: u64 = 17;

/// Elements whose text is dictionary content and gets made-up words.
/// Text in `usg`, `gramGrp`, `pc`, `num`, `source` and `dictScrap` is a
/// small closed set of labels and punctuation and is copied unchanged.
const CONTENT: &[&str] = &["lemma", "example", "variant", "def", "xr", "section"];

/// Sub-entries per fixture page, for the `page` attribute (55 on 10).
const SUBENTRIES_PER_PAGE: (u64, u64) = (11, 2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DSeg {
    Plain(Seg),
    /// The `subEntry` start tag; gets new `num`, `search` and `page`.
    SubStart(&'static str),
    /// The text of the sub-entry's own `num` child.
    SubNum,
    /// The first text of the first `lemma`; its first word becomes the
    /// headword.
    Headword(&'static str),
}

#[derive(Debug)]
struct Model {
    prolog: &'static str,
    epilog: &'static str,
    sections: Vec<Vec<DSeg>>,
    sub_entries: Vec<Vec<DSeg>>,
    entry_xrefs: Vec<Vec<DSeg>>,
    subs_per_entry: Vec<usize>,
    entries: u64,
}

fn segments(pieces: &[Piece<'static>]) -> Vec<DSeg> {
    let mut out = Vec::new();
    let mut stack: Vec<&str> = Vec::new();
    let mut headword_done = false;
    for (i, &p) in pieces.iter().enumerate() {
        match p {
            Piece::Start { name, raw } => {
                stack.push(name);
                out.push(if i == 0 && name == "subEntry" {
                    DSeg::SubStart(raw)
                } else {
                    DSeg::Plain(Seg::Raw(raw))
                });
            }
            Piece::End { raw, .. } => {
                stack.pop();
                out.push(DSeg::Plain(Seg::Raw(raw)));
            }
            Piece::Text(t) if !t.trim().is_empty() => {
                let inner = stack.last().copied().unwrap_or("");
                out.push(
                    if inner == "num" && stack.len() == 2 && stack.first() == Some(&"subEntry") {
                        DSeg::SubNum
                    } else if inner == "lemma"
                        && !headword_done
                        && stack.first() == Some(&"subEntry")
                    {
                        headword_done = true;
                        DSeg::Headword(t)
                    } else if CONTENT.contains(&inner) {
                        DSeg::Plain(Seg::Text(t, Lang::Czech))
                    } else {
                        DSeg::Plain(Seg::Raw(t))
                    },
                );
            }
            p => out.push(DSeg::Plain(Seg::Raw(p.raw()))),
        }
    }
    out
}

impl Model {
    fn new() -> Self {
        let pieces = tokenize(HALLER);
        let body = HALLER.find("<body>").map_or(0, |i| i + "<body>".len());
        let end_body = HALLER.rfind("</body>").unwrap_or(HALLER.len());
        let mut m = Model {
            prolog: &HALLER[..body],
            // Keep the indentation before `</body>`.
            epilog: &HALLER[HALLER[..end_body].rfind('\n').unwrap_or(end_body)..],
            sections: Vec::new(),
            sub_entries: Vec::new(),
            entry_xrefs: Vec::new(),
            subs_per_entry: Vec::new(),
            entries: 0,
        };
        let mut i = 0;
        let mut in_entry = false;
        let mut subs = 0;
        while i < pieces.len() {
            let p = pieces[i];
            if p.is_start("entry") {
                in_entry = true;
                subs = 0;
                m.entries += 1;
            } else if p.is_end("entry") {
                in_entry = false;
                m.subs_per_entry.push(subs);
            } else if p.is_start("section")
                || p.is_start("subEntry")
                || (in_entry && p.is_start("xr"))
            {
                let end = matching_end(&pieces, i);
                let segs = segments(&pieces[i..=end]);
                if p.is_start("section") {
                    m.sections.push(segs);
                } else if p.is_start("subEntry") {
                    subs += 1;
                    m.sub_entries.push(segs);
                } else {
                    m.entry_xrefs.push(segs);
                }
                i = end;
            }
            i += 1;
        }
        m
    }
}

/// Indentation of entry children and of body children in the fixture.
const IN_BODY: &str = "\n\t\t\t";
const IN_ENTRY: &str = "\n\t\t\t\t";

/// What a run of the generator wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    /// Files written.
    pub files: u64,
    /// Bytes written, over all files.
    pub bytes: u64,
    /// Entries written.
    pub entries: u64,
}

struct Gen {
    m: Model,
    vocab: Vocab,
    rng: Rng,
    sub_bag: Bag,
    count_bag: Bag,
    xref_bag: Bag,
    section_bag: Bag,
    section_due: u64,
    xref_due: u64,
    entries: u64,
    sub_entries: u64,
}

impl Gen {
    fn write(&mut self, segs: &[DSeg], sub: Option<(u64, &str)>, out: &mut String) {
        for &s in segs {
            match (s, sub) {
                (DSeg::Plain(seg), _) => self.vocab.write(seg, &mut self.rng, out),
                (DSeg::SubStart(raw), Some((num, head))) => {
                    let page = 1 + self.sub_entries * SUBENTRIES_PER_PAGE.1 / SUBENTRIES_PER_PAGE.0;
                    let (mut a, mut b) = (String::new(), String::new());
                    set_attr(raw, "num", &num.to_string(), &mut a);
                    set_attr(&a, "search", &fold(head), &mut b);
                    set_attr(&b, "page", &page.to_string(), out);
                }
                (DSeg::SubNum, Some((num, _))) => out.push_str(&format!("{num}.")),
                (DSeg::Headword(t), Some((_, head))) => {
                    // Replace the first word with the headword and keep the rest.
                    let start = t.find(char::is_alphabetic).unwrap_or(t.len());
                    let end = t[start..]
                        .find(|c: char| !c.is_alphabetic())
                        .map_or(t.len(), |e| start + e);
                    out.push_str(&t[..start]);
                    push_cased(&t[start..end], head, out);
                    let words = self.vocab.words(Lang::Czech);
                    crate::words::reword(&t[end..], words, &mut self.rng, out);
                }
                (DSeg::SubStart(raw), None) => out.push_str(raw),
                (DSeg::SubNum | DSeg::Headword(_), None) => {}
            }
        }
    }

    fn entry(&mut self, out: &mut String) {
        // Sections and entry-level cross-references at the fixture's rate.
        self.section_due += self.m.sections.len() as u64;
        while self.section_due >= self.m.entries {
            self.section_due -= self.m.entries;
            let i = self.section_bag.draw(&mut self.rng);
            out.push_str(IN_BODY);
            let segs = std::mem::take(&mut self.m.sections[i]);
            self.write(&segs, None, out);
            self.m.sections[i] = segs;
        }
        self.entries += 1;
        let n = self.entries;
        let subs = self.m.subs_per_entry[self.count_bag.draw(&mut self.rng)];
        let mut body = String::new();
        let mut search = String::new();
        for k in 1..=subs as u64 {
            let head = headword(self.sub_entries, &mut self.rng);
            if k == 1 {
                search = fold(&head);
            }
            let i = self.sub_bag.draw(&mut self.rng);
            body.push_str(IN_ENTRY);
            let segs = std::mem::take(&mut self.m.sub_entries[i]);
            self.write(&segs, Some((k, &head)), &mut body);
            self.m.sub_entries[i] = segs;
            self.sub_entries += 1;
        }
        self.xref_due += self.m.entry_xrefs.len() as u64;
        while self.xref_due >= self.m.entries {
            self.xref_due -= self.m.entries;
            let i = self.xref_bag.draw(&mut self.rng);
            body.push_str(IN_ENTRY);
            let segs = std::mem::take(&mut self.m.entry_xrefs[i]);
            self.write(&segs, None, &mut body);
            self.m.entry_xrefs[i] = segs;
        }
        out.push_str(&format!(
            "{IN_BODY}<entry num=\"{n}\" search=\"{search}\">{IN_ENTRY}<num>{n}.</num>{body}{IN_BODY}</entry>"
        ));
    }
}

/// Generates about `target_bytes` of dictionary data from `seed`, as files
/// of [`ENTRIES_PER_FILE`] entries. Each file is passed to `sink` with its
/// name (`dict-000001.xml`, …). Generation stops at the first entry that
/// reaches the target, so the output is at most one entry larger.
///
/// # Errors
/// Errors from `sink`.
pub fn generate<F>(target_bytes: u64, seed: u64, mut sink: F) -> io::Result<Summary>
where
    F: FnMut(&str, &[u8]) -> io::Result<()>,
{
    let m = Model::new();
    let mut g = Gen {
        sub_bag: Bag::new(m.sub_entries.len()),
        count_bag: Bag::new(m.subs_per_entry.len()),
        xref_bag: Bag::new(m.entry_xrefs.len()),
        section_bag: Bag::new(m.sections.len()),
        m,
        vocab: Vocab::new(),
        rng: Rng(seed),
        section_due: 0,
        xref_due: 0,
        entries: 0,
        sub_entries: 0,
    };
    let mut summary = Summary::default();
    let mut done = false;
    while !done {
        let mut file = String::with_capacity(256 * 1024);
        file.push_str(g.m.prolog);
        for _ in 0..ENTRIES_PER_FILE {
            g.entry(&mut file);
            summary.entries += 1;
            if summary.bytes + (file.len() + g.m.epilog.len()) as u64 >= target_bytes {
                done = true;
                break;
            }
        }
        file.push_str(g.m.epilog);
        summary.files += 1;
        summary.bytes += file.len() as u64;
        sink(&format!("dict-{:06}.xml", summary.files), file.as_bytes())?;
    }
    Ok(summary)
}
