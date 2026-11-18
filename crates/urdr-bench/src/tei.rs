//! A seeded generator for TEI editions shaped like the *Sermo de die
//! iudicii* fixture (`testdata/fixtures/Sermo_de_die_iudicii.xml`).
//!
//! Each generated file is one edition in the TEI namespace with the
//! fixture's two `xml-model` PIs, its `teiHeader` and a body of two
//! parallel `div`s: the Latin original (`xml:lang="lat"`, with `pb`
//! milestones and `quote`s inside paragraphs) and its Czech translation
//! (`xml:lang="cze"`). The markup comes from the fixture; the paragraphs
//! of each `div` are drawn from the fixture's paragraphs, and every word
//! is a made-up word in the language of its `xml:lang`. Editions vary in
//! length around the fixture's (34 Latin paragraphs), and `pb` milestones
//! are renumbered as folios (`12v`, `13r`, …).
//!
//! Output depends only on the seed. A smaller corpus is a prefix of a
//! larger one with the same seed.

use std::io;

use crate::fixtures::SERMO;
use crate::rng::{Bag, Rng};
use crate::template::{Piece, Seg, Vocab, attr, matching_end, set_attr, tokenize};
use crate::words::Lang;

/// Default seed, so that corpora are identical everywhere.
pub const DEFAULT_SEED: u64 = 0x0053_4552_4D4F; // "SERMO"

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TSeg {
    Plain(Seg),
    /// A `pb` milestone; gets a new folio number in `n`.
    Pb(&'static str),
}

#[derive(Debug, Default)]
struct Div {
    head: Vec<TSeg>,
    paragraphs: Vec<Vec<TSeg>>,
    tail: Vec<TSeg>,
}

#[derive(Debug)]
struct Model {
    prolog: Vec<TSeg>,
    divs: Vec<Div>,
    /// Markup between the `div`s and after the last one.
    gaps: Vec<Vec<TSeg>>,
}

fn segments(pieces: &[Piece<'static>], langs: &[Lang]) -> Vec<TSeg> {
    pieces
        .iter()
        .zip(langs)
        .map(|(&p, &lang)| match p {
            Piece::Empty { name: "pb", raw } => TSeg::Pb(raw),
            Piece::Text(t) if !t.trim().is_empty() => TSeg::Plain(Seg::Text(t, lang)),
            p => TSeg::Plain(Seg::Raw(p.raw())),
        })
        .collect()
}

impl Model {
    fn new() -> Self {
        let pieces = tokenize(SERMO);
        // The language in effect at each piece, from `xml:lang`.
        let mut stack = vec![Lang::Czech];
        let mut langs = Vec::with_capacity(pieces.len());
        for p in &pieces {
            let top = *stack.last().unwrap_or(&Lang::Czech);
            match *p {
                Piece::Start { raw, .. } => {
                    let l = attr(raw, "xml:lang").map_or(top, Lang::from_tag);
                    stack.push(l);
                    langs.push(l);
                }
                Piece::End { .. } => {
                    langs.push(top);
                    stack.pop();
                }
                _ => langs.push(top),
            }
        }
        let mut m = Model {
            prolog: Vec::new(),
            divs: Vec::new(),
            gaps: Vec::new(),
        };
        let mut from = 0;
        let mut i = 0;
        while i < pieces.len() {
            let p = pieces[i];
            let is_div =
                matches!(p, Piece::Start { name: "div", raw } if attr(raw, "xml:lang").is_some());
            if !is_div {
                i += 1;
                continue;
            }
            let gap = segments(&pieces[from..i], &langs[from..i]);
            if m.divs.is_empty() {
                m.prolog = gap;
            } else {
                m.gaps.push(gap);
            }
            let end = matching_end(&pieces, i);
            let mut div = Div::default();
            let mut j = i;
            let mut seg_start = i;
            while j <= end {
                if j > i && j < end && pieces[j].is_start("p") {
                    let pend = matching_end(&pieces, j);
                    // A paragraph starts after the previous one ends or
                    // after the head, and takes the whitespace before it.
                    let ws = if matches!(pieces[j - 1], Piece::Text(t) if t.trim().is_empty()) {
                        j - 1
                    } else {
                        j
                    };
                    if div.paragraphs.is_empty() {
                        div.head = segments(&pieces[seg_start..ws], &langs[seg_start..ws]);
                    }
                    div.paragraphs
                        .push(segments(&pieces[ws..=pend], &langs[ws..=pend]));
                    seg_start = pend + 1;
                    j = pend + 1;
                    continue;
                }
                j += 1;
            }
            div.tail = segments(&pieces[seg_start..=end], &langs[seg_start..=end]);
            m.divs.push(div);
            from = end + 1;
            i = end + 1;
        }
        m.gaps.push(segments(&pieces[from..], &langs[from..]));
        m
    }
}

/// What a run of the generator wrote.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    /// Files (editions) written.
    pub files: u64,
    /// Bytes written, over all files.
    pub bytes: u64,
}

struct Gen {
    vocab: Vocab,
    rng: Rng,
    folio: u64,
}

impl Gen {
    fn write(&mut self, segs: &[TSeg], out: &mut String) {
        for &s in segs {
            match s {
                TSeg::Plain(seg) => self.vocab.write(seg, &mut self.rng, out),
                TSeg::Pb(raw) => {
                    // Folios run 1r, 1v, 2r, …
                    let n = format!(
                        "{}{}",
                        self.folio / 2 + 1,
                        if self.folio % 2 == 0 { 'r' } else { 'v' }
                    );
                    self.folio += 1;
                    set_attr(raw, "n", &n, out);
                }
            }
        }
    }
}

/// Generates about `target_bytes` of TEI editions from `seed`, one edition
/// per file. Each file is passed to `sink` with its name
/// (`tei-000001.xml`, …). Generation stops at the first edition that
/// reaches the target.
///
/// # Errors
/// Errors from `sink`.
pub fn generate<F>(target_bytes: u64, seed: u64, mut sink: F) -> io::Result<Summary>
where
    F: FnMut(&str, &[u8]) -> io::Result<()>,
{
    let m = Model::new();
    let mut g = Gen {
        vocab: Vocab::new(),
        rng: Rng(seed),
        folio: 0,
    };
    let mut bags: Vec<Bag> = m
        .divs
        .iter()
        .map(|d| Bag::new(d.paragraphs.len()))
        .collect();
    // The first div sets the edition's length; the others keep its ratio.
    let base = m
        .divs
        .first()
        .map_or(1, |d| d.paragraphs.len() as u64)
        .max(1);
    let mut summary = Summary::default();
    while summary.bytes < target_bytes {
        let lo = base * 2 / 3;
        let k = g.rng.range(lo, 2 * base - lo);
        g.folio = g.rng.range(1, 300) * 2 + 1;
        let mut file = String::with_capacity(64 * 1024);
        g.write(&m.prolog, &mut file);
        for (d, (div, bag)) in m.divs.iter().zip(&mut bags).enumerate() {
            let n = (k * div.paragraphs.len() as u64 + base / 2) / base;
            g.write(&div.head, &mut file);
            for _ in 0..n {
                let p = bag.draw(&mut g.rng);
                g.write(&div.paragraphs[p], &mut file);
            }
            g.write(&div.tail, &mut file);
            g.write(&m.gaps[d], &mut file);
        }
        summary.files += 1;
        summary.bytes += file.len() as u64;
        sink(&format!("tei-{:06}.xml", summary.files), file.as_bytes())?;
    }
    Ok(summary)
}
