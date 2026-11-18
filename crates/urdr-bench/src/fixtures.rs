//! The real-data fixtures the dictionary and TEI generators copy their
//! shape from (see `testdata/fixtures/README.md`).
//!
//! Only the markup structure of these files is reused. Every word of text
//! in generated documents is made up (see [`crate::dict`] and
//! [`crate::tei`]).

/// Entries 1 to 17 of the Haller Czech thesaurus.
pub const HALLER: &str = include_str!("../../../testdata/fixtures/haller1_0001-0017.xml");

/// The TEI P5 edition of *Sermo de die iudicii*.
pub const SERMO: &str = include_str!("../../../testdata/fixtures/Sermo_de_die_iudicii.xml");
