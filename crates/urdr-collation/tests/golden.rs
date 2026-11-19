//! Pinned outputs. Indexes store sort keys and folded keys on disk, so a
//! dependency upgrade that changes them must also bump `SORT_KEY_VERSION` or
//! `FOLD_VERSION` (and then these expectations), so that indexes rebuild.
//! If this test fails after an upgrade, do exactly that: do not just update
//! the expected values.

#![allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).

use urdr_collation::{Collation, FOLD_VERSION, SORT_KEY_VERSION, fold};

const UCA: &str = "http://www.w3.org/2013/collation/UCA";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn sort_keys_are_pinned_for_this_version() {
    assert_eq!(SORT_KEY_VERSION, 1);
    for (uri, word, key) in [
        (UCA, "chvíle", "2f39553b413301428806010b"),
        (UCA, "Všemír", "554f33433b4d01449043880501dc0b"),
        (UCA, "a10", "2b141201070107"),
        ("?lang=cs", "chvíle", "3a02553b413301438806010a"),
        ("?lang=cs", "Všemír", "55500233433b4d0141880501dc0a"),
        ("?lang=cs;strength=primary", "chvíle", "3a02553b4133"),
        ("?lang=cs;strength=primary", "Všemír", "55500233433b4d"),
    ] {
        let uri = if uri.starts_with('?') {
            format!("{UCA}{uri}")
        } else {
            uri.to_owned()
        };
        let c = Collation::from_uri(&uri).unwrap();
        assert_eq!(hex(&c.sort_key(word)), key, "{uri} {word}");
    }
}

#[test]
fn folded_keys_are_pinned_for_this_version() {
    assert_eq!(FOLD_VERSION, 1);
    for (input, folded) in [
        ("VESMÍR", "vesmir"),
        ("Všemír", "vsemir"),
        ("Říše hvězd", "rise hvezd"),
        ("Łódź", "lodz"),
        ("Straße", "strasse"),
        ("İstanbul", "istanbul"),
        ("𝕊ﬁ", "sfi"),
        ("ΆΣΤΡΟ", "αστρο"),
        ("Ёлка", "елка"),
    ] {
        assert_eq!(fold(input), folded, "{input}");
    }
}
