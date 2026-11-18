//! Acceptance tests for work package P1-30: generated dictionary and TEI
//! data parses at every tested scale, and its element and text ratios stay
//! within 5% of the fixtures'.

#![allow(clippy::unwrap_used)] // Tests may unwrap.

use std::collections::HashSet;

use urdr_bench::stats::Stats;
use urdr_bench::{Corpus, dict, tei};

const MB: u64 = 1_000_000;

fn corpus(c: Corpus, bytes: u64, seed: u64) -> Vec<(String, Vec<u8>)> {
    let mut files = Vec::new();
    c.generate(bytes, seed, |name, data| {
        files.push((name.to_owned(), data.to_vec()));
        Ok(())
    })
    .unwrap();
    files
}

fn check_shape(c: Corpus, bytes: u64) {
    let files = corpus(c, bytes, c.default_seed());
    let mut s = Stats::default();
    for (name, data) in &files {
        s.add(data).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    assert!(
        s.bytes >= bytes && s.bytes < bytes + bytes / 10,
        "{} bytes",
        s.bytes
    );
    let reference = Stats::of(c.fixture().as_bytes()).unwrap();
    let off = s.deviations(&reference, 0.05, 0.01);
    assert!(
        off.is_empty(),
        "{} at {bytes} bytes:\n{}",
        c.name(),
        off.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    );
}

#[test]
fn dictionary_shape_at_1_mb() {
    check_shape(Corpus::Dictionary, MB);
}

#[test]
fn dictionary_shape_at_10_mb() {
    check_shape(Corpus::Dictionary, 10 * MB);
}

#[test]
fn tei_shape_at_1_mb() {
    check_shape(Corpus::Tei, MB);
}

#[test]
fn tei_shape_at_10_mb() {
    check_shape(Corpus::Tei, 10 * MB);
}

#[test]
fn deterministic_and_prefix_stable() {
    for c in [Corpus::Dictionary, Corpus::Tei] {
        let a = corpus(c, MB, 7);
        assert_eq!(a, corpus(c, MB, 7));
        assert_ne!(a, corpus(c, MB, 8));
        // A smaller corpus is the start of a larger one; only its last file
        // may be cut short.
        let small = corpus(c, MB / 2, 7);
        let n = small.len() - 1;
        assert_eq!(small[..n], a[..n]);
    }
}

#[test]
fn dictionary_files_hold_17_numbered_entries_with_unique_headwords() {
    let files = corpus(Corpus::Dictionary, 2 * MB, dict::DEFAULT_SEED);
    let mut keys = HashSet::new();
    let mut next_entry = 1u64;
    for (i, (name, data)) in files.iter().enumerate() {
        assert_eq!(name, &format!("dict-{:06}.xml", i + 1));
        let text = std::str::from_utf8(data).unwrap();
        assert!(text.starts_with(&dict_prolog()));
        let entries = text.matches("<entry ").count() as u64;
        if i + 1 < files.len() {
            assert_eq!(entries, dict::ENTRIES_PER_FILE);
        }
        for tag in text.split("<entry num=\"").skip(1) {
            assert!(tag.starts_with(&format!("{next_entry}\"")));
            next_entry += 1;
        }
        for tag in text.split("<subEntry ").skip(1) {
            let key = tag
                .split("search=\"")
                .nth(1)
                .unwrap()
                .split('"')
                .next()
                .unwrap();
            assert!(!key.is_empty() && key.is_ascii(), "{key}");
            assert!(keys.insert(key.to_owned()), "duplicate search key {key}");
        }
    }
}

fn dict_prolog() -> String {
    let f = urdr_bench::fixtures::HALLER;
    f[..f.find("<body>").unwrap()].to_owned()
}

#[test]
fn tei_editions_have_parallel_divs_and_folios() {
    let files = corpus(Corpus::Tei, MB, tei::DEFAULT_SEED);
    for (name, data) in &files {
        let text = std::str::from_utf8(data).unwrap();
        assert!(text.starts_with("<?xml-model"), "{name}");
        assert!(text.contains("<TEI xmlns=\"http://www.tei-c.org/ns/1.0\">"));
        let lat = text.find("<div xml:lang=\"lat\"").unwrap();
        let cze = text.find("<div xml:lang=\"cze\"").unwrap();
        assert!(lat < cze);
        let lat_p = text[lat..cze].matches("<p>").count();
        let cze_p = text[cze..].matches("<p>").count();
        assert!(
            lat_p >= 20 && cze_p >= lat_p,
            "{name}: {lat_p} and {cze_p} paragraphs"
        );
        // Folios count up: 12r, 12v, 13r, …
        let folios: Vec<&str> = text
            .split("<pb")
            .skip(1)
            .filter(|t| t.starts_with(char::is_whitespace))
            .map(|t| t.split("n=\"").nth(1).unwrap().split('"').next().unwrap())
            .collect();
        assert!(!folios.is_empty(), "{name}");
        for w in folios.windows(2) {
            let num = |f: &str| {
                f[..f.len() - 1].parse::<u64>().unwrap() * 2 + u64::from(f.ends_with('v'))
            };
            assert_eq!(num(w[1]), num(w[0]) + 1, "{name}: {w:?}");
        }
    }
}

#[test]
fn no_fixture_words_in_generated_text() {
    // Option chosen by the maintainer: all words are made up. Check a few
    // distinctive fixture words never appear.
    let dict = corpus(Corpus::Dictionary, MB, dict::DEFAULT_SEED);
    let tei = corpus(Corpus::Tei, MB, tei::DEFAULT_SEED);
    for (_, data) in dict.iter().chain(&tei) {
        let text = std::str::from_utf8(data).unwrap();
        for w in ["VESMÍR", "všehomír", "maledicti", "Ite ", "hříšníky"] {
            assert!(!text.contains(w), "{w}");
        }
    }
}
