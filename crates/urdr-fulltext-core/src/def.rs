//! What a full-text index holds: its units and how their text is read
//! (FT-02).
//!
//! A *unit* is one node the index finds and ranks, such as a dictionary
//! `entry` or an edition's `p`. Its words are the text inside it, read in
//! document order. Words break at every element boundary, so
//! `<orth>a</orth><pos>n</pos>` is two words, unless the element is
//! *inline*: an inline element's text joins the text around it, so
//! `Ma<hi>r</hi>tin` is the one word "Martin" (decision
//! `fulltext-inline-elements`). Skipped elements are left out entirely.
//! Inside a *choice* element (TEI `choice`) the children are alternative
//! readings of the same text, and only one is read: the first child on
//! the `prefer` list, or the first child when none is (decision
//! `fulltext-choice-readings`).

use crate::error::{Result, TextError};
use crate::path::{NameTest, NodeTest, Step, StepAxis};

use crate::analysis::{AnalysisConfig, Language};

/// The TEI namespace.
pub const TEI_NS: &str = "http://www.tei-c.org/ns/1.0";

/// Elements that often sit inside a word in TEI documents: the default
/// inline list, matched in the TEI namespace and in no namespace (decision
/// `fulltext-default-inline`). Elements that usually wrap whole words,
/// such as `persName` or `term`, are left off: breaking at them does no
/// harm, and it keeps neighbours like `<orth>` and `<pos>` apart.
pub const DEFAULT_INLINE: &[&str] = &[
    "hi", "emph", "abbr", "expan", "ex", "am", "supplied", "unclear", "orig", "reg", "sic", "corr",
    "add", "del", "subst", "restore", "damage", "g", "c", "choice",
];

/// Most bytes a stored definition may take, so that it fits in one
/// catalog record next to a long index name. The defaults take about 300.
pub const MAX_DEF_BYTES: usize = 640;

/// The default choice elements: TEI `choice`.
pub const DEFAULT_CHOICE: &[&str] = &["choice"];

/// The readings kept inside a choice by default, most preferred first:
/// the editor's expansion, regularization and correction.
pub const DEFAULT_PREFER: &[&str] = &["expan", "reg", "corr"];

/// `local` in the TEI namespace and in no namespace.
fn tei(local: &str) -> [NameTest; 2] {
    [
        NameTest {
            uri: Some(TEI_NS.to_owned()),
            local: Some(local.to_owned()),
        },
        NameTest::local(local),
    ]
}

fn tei_list(names: &[&str]) -> Vec<NameTest> {
    names.iter().flat_map(|n| tei(n)).collect()
}

/// Whether name test `t` matches an element named `local` in namespace
/// `uri` (empty for none).
pub(crate) fn name_matches(t: &NameTest, uri: &str, local: &str) -> bool {
    t.uri.as_deref().is_none_or(|u| u == uri) && t.local.as_deref().is_none_or(|l| l == local)
}

/// What a full-text index holds and how it reads text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullTextDef {
    /// The units, as paths from the document node (`//entry`). A node
    /// matching any of them is one unit.
    pub units: Vec<Vec<Step>>,
    /// Elements whose text joins the surrounding word.
    pub inline: Vec<NameTest>,
    /// Elements whose text is not indexed (for example `note`).
    pub skip: Vec<NameTest>,
    /// Elements whose children are alternative readings.
    pub choice: Vec<NameTest>,
    /// The readings kept inside a choice element, most preferred first.
    pub prefer: Vec<NameTest>,
    /// The language of text without `xml:lang`.
    pub language: Language,
    /// Whether Latin text uses the medieval spelling rules (decision
    /// `medieval-latin-rules`).
    pub latin_rules: bool,
    /// Whether the index files each word under its lemmas too, so that
    /// lemma searches find it (FT-07, decision `lemma-lists`); off unless
    /// asked for.
    pub lemmas: bool,
}

impl FullTextDef {
    /// An index of the nodes matching `units`, with the default lists:
    /// the TEI inline elements, no skipped elements, TEI `choice` keeping
    /// `expan`, `reg` or `corr`, no default language and the medieval
    /// Latin rules on.
    pub fn new(units: Vec<Vec<Step>>) -> Self {
        Self {
            units,
            inline: tei_list(DEFAULT_INLINE),
            skip: Vec::new(),
            choice: tei_list(DEFAULT_CHOICE),
            prefer: tei_list(DEFAULT_PREFER),
            language: Language::Other,
            latin_rules: true,
            lemmas: false,
        }
    }

    /// An index of every element named `local` in no namespace, anywhere
    /// (`//local`), with the default lists.
    pub fn elements(local: &str) -> Self {
        Self::new(vec![vec![Step {
            axis: StepAxis::Descendant,
            kind: NodeTest::Element,
            name: NameTest::local(local),
        }]])
    }

    /// The default inline list, for adding to: TEI elements that often
    /// sit inside a word.
    pub fn default_inline() -> Vec<NameTest> {
        tei_list(DEFAULT_INLINE)
    }

    /// The analyzers this definition reads text with.
    pub fn analysis(&self) -> AnalysisConfig {
        let mut config = AnalysisConfig::new(self.language);
        if !self.latin_rules {
            config = config.with_rules(Language::Latin, Vec::new());
        }
        if self.lemmas {
            config = config.with_lemmas();
        }
        config
    }

    /// Checks the definition: it needs at least one unit path, no empty
    /// one, only element steps (a unit is an element), and must fit in
    /// [`MAX_DEF_BYTES`] when stored.
    pub fn check(&self) -> Result<()> {
        if self.units.is_empty() || self.units.iter().any(Vec::is_empty) {
            return Err(TextError::Definition(
                "a full-text index needs a unit path".into(),
            ));
        }
        if self
            .units
            .iter()
            .flatten()
            .any(|s| s.kind != NodeTest::Element)
        {
            return Err(TextError::Definition(
                "a full-text unit is an element: its path has no attribute step".into(),
            ));
        }
        let len = self.encode().len();
        if len > MAX_DEF_BYTES {
            return Err(TextError::Definition(format!(
                "the full-text index definition takes {len} bytes, more than {MAX_DEF_BYTES}; \
                 list fewer elements"
            )));
        }
        Ok(())
    }

    /// The stored form of the definition. Names and namespace URIs are
    /// written once in a table and referred to by number, so the default
    /// lists (forty-eight names, half in the TEI namespace) take about
    /// 300 bytes.
    pub fn encode(&self) -> Vec<u8> {
        let mut table = Strings::default();
        let mut body = Vec::new();
        put_u16(&mut body, self.units.len());
        for path in &self.units {
            put_u16(&mut body, path.len());
            for s in path {
                body.push(match s.axis {
                    StepAxis::Child => 0,
                    StepAxis::Descendant => 1,
                });
                body.push(match s.kind {
                    NodeTest::Element => 0,
                    NodeTest::Attribute => 1,
                });
                table.put_name(&mut body, &s.name);
            }
        }
        for list in [&self.inline, &self.skip, &self.choice, &self.prefer] {
            put_u16(&mut body, list.len());
            for n in list {
                table.put_name(&mut body, n);
            }
        }
        table.put(&mut body, Some(self.language.code()));
        // Flags: the medieval rules, then lemmas. Definitions stored
        // before lemmas wrote only the first, as 0 or 1.
        body.push(u8::from(self.latin_rules) | (u8::from(self.lemmas) << 1));
        let mut out = vec![1u8]; // format version
        put_u16(&mut out, table.list.len());
        for s in &table.list {
            put_u16(&mut out, s.len());
            out.extend_from_slice(s.as_bytes());
        }
        out.extend_from_slice(&body);
        out
    }

    /// Reads a definition written by [`encode`](Self::encode).
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader {
            b: bytes,
            table: Vec::new(),
        };
        if r.u8()? != 1 {
            return Err(corrupt("unknown full-text index definition version"));
        }
        for _ in 0..r.u16()? {
            let n = usize::from(r.u16()?);
            let s = String::from_utf8(r.take(n)?.to_vec())
                .map_err(|_| corrupt("full-text index definition is not UTF-8"))?;
            r.table.push(s);
        }
        let mut units = Vec::new();
        for _ in 0..r.u16()? {
            let mut path = Vec::new();
            for _ in 0..r.u16()? {
                let axis = match r.u8()? {
                    0 => StepAxis::Child,
                    1 => StepAxis::Descendant,
                    _ => return Err(corrupt("bad axis in full-text index definition")),
                };
                let kind = match r.u8()? {
                    0 => NodeTest::Element,
                    1 => NodeTest::Attribute,
                    _ => return Err(corrupt("bad node test in full-text index definition")),
                };
                let name = r.name()?;
                path.push(Step { axis, kind, name });
            }
            units.push(path);
        }
        let mut lists: [Vec<NameTest>; 4] = Default::default();
        for list in &mut lists {
            for _ in 0..r.u16()? {
                list.push(r.name()?);
            }
        }
        let code = r.string()?.unwrap_or_default();
        let language = Language::ALL
            .into_iter()
            .find(|l| l.code() == code)
            .ok_or_else(|| corrupt(format!("unknown language `{code}`")))?;
        let flags = r.u8()?;
        let latin_rules = flags & 1 != 0;
        let lemmas = flags & 2 != 0;
        if !r.b.is_empty() {
            return Err(corrupt("trailing bytes in full-text index definition"));
        }
        let [inline, skip, choice, prefer] = lists;
        Ok(Self {
            units,
            inline,
            skip,
            choice,
            prefer,
            language,
            latin_rules,
            lemmas,
        })
    }
}

pub(crate) fn corrupt(w: impl Into<String>) -> TextError {
    TextError::Corrupt(w.into())
}

/// A reference to no string.
const NONE: u16 = u16::MAX;

fn put_u16(out: &mut Vec<u8>, n: usize) {
    out.extend_from_slice(&(n.min(usize::from(u16::MAX)) as u16).to_le_bytes());
}

/// The string table of an encoded definition.
#[derive(Default)]
struct Strings {
    list: Vec<String>,
}

impl Strings {
    fn put(&mut self, out: &mut Vec<u8>, s: Option<&str>) {
        let i = match s {
            None => usize::from(NONE),
            Some(s) => match self.list.iter().position(|x| x == s) {
                Some(i) => i,
                None => {
                    self.list.push(s.to_owned());
                    self.list.len() - 1
                }
            },
        };
        put_u16(out, i);
    }

    fn put_name(&mut self, out: &mut Vec<u8>, n: &NameTest) {
        self.put(out, n.uri.as_deref());
        self.put(out, n.local.as_deref());
    }
}

struct Reader<'a> {
    b: &'a [u8],
    table: Vec<String>,
}

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        if self.b.len() < n {
            return Err(corrupt("short full-text index definition"));
        }
        let (a, rest) = self.b.split_at(n);
        self.b = rest;
        Ok(a)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16> {
        let mut b = [0; 2];
        b.copy_from_slice(self.take(2)?);
        Ok(u16::from_le_bytes(b))
    }
    fn string(&mut self) -> Result<Option<String>> {
        match self.u16()? {
            NONE => Ok(None),
            i => self
                .table
                .get(usize::from(i))
                .cloned()
                .map(Some)
                .ok_or_else(|| corrupt("bad string in full-text index definition")),
        }
    }
    fn name(&mut self) -> Result<NameTest> {
        Ok(NameTest {
            uri: self.string()?,
            local: self.string()?,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn definitions_round_trip() {
        let mut def = FullTextDef::elements("entry");
        def.skip.push(NameTest::local("note"));
        def.inline.push(NameTest {
            uri: None,
            local: Some("x".into()),
        });
        def.language = Language::Czech;
        def.latin_rules = false;
        let bytes = def.encode();
        assert_eq!(FullTextDef::decode(&bytes).unwrap(), def);
        assert!(FullTextDef::decode(&bytes[..bytes.len() - 1]).is_err());
        assert!(FullTextDef::decode(&[2]).is_err());
        // Lemmas, in the flags byte.
        def.lemmas = true;
        assert_eq!(FullTextDef::decode(&def.encode()).unwrap(), def);
        def.latin_rules = true;
        assert_eq!(FullTextDef::decode(&def.encode()).unwrap(), def);
        // A definition stored before lemmas reads as without them.
        let mut old = FullTextDef::elements("entry");
        let bytes = old.encode();
        assert_eq!(*bytes.last().unwrap(), 1);
        old.lemmas = false;
        assert_eq!(FullTextDef::decode(&bytes).unwrap(), old);
        // The default lists stay well inside one catalog record.
        assert!(FullTextDef::elements("entry").encode().len() < 400);
        let mut big = FullTextDef::elements("entry");
        for i in 0..100 {
            big.skip.push(NameTest::local(&format!("element{i}")));
        }
        assert!(matches!(big.check(), Err(TextError::Definition(_))));
    }

    #[test]
    fn default_lists_match_tei_and_no_namespace_only() {
        let def = FullTextDef::elements("entry");
        let inline =
            |uri: &str, local: &str| def.inline.iter().any(|t| name_matches(t, uri, local));
        assert!(inline(TEI_NS, "hi"));
        assert!(inline("", "expan"));
        assert!(!inline("http://docbook.org/ns/docbook", "hi"));
        assert!(!inline(TEI_NS, "persName"));
        assert!(FullTextDef::new(Vec::new()).check().is_err());
        assert!(def.check().is_ok());
        let mut attribute = def.clone();
        attribute.units[0].push(Step {
            axis: StepAxis::Child,
            kind: NodeTest::Attribute,
            name: NameTest {
                uri: Some(String::new()),
                local: Some("n".into()),
            },
        });
        assert!(attribute.check().is_err());
    }
}
