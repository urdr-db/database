//! Full-text index definitions written as text, as clients send them
//! (protocol message `CreateFullTextIndex`, FT-03).

use urdr_fulltext::{FullTextDef, Language};
use urdr_index::{NameTest, NodeTest, Step, StepAxis};

use crate::error::{EngineError, ErrorCode};
use crate::keys;

/// A full-text index definition written as text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FullTextSpec {
    /// The unit paths, such as `//entry` or `//sense/example`: child and
    /// `//` element steps with name tests from the document node.
    pub units: Vec<String>,
    /// Element names whose text joins the words around it, added to the
    /// default TEI inline list, or replacing it when `replace_inline`.
    pub inline: Vec<String>,
    /// Whether `inline` replaces the default list instead of adding to it.
    pub replace_inline: bool,
    /// Element names whose text is left out.
    pub skip: Vec<String>,
    /// The language of text without `xml:lang`: `cs`, `la`, `en`, or empty
    /// for none.
    pub language: String,
    /// Whether to turn off the medieval Latin spelling rules.
    pub no_latin_rules: bool,
    /// Whether the index also files each word under its lemmas, for
    /// `ft:search` with `lemma: true()` (FT-07).
    pub lemmas: bool,
}

fn invalid(message: String) -> EngineError {
    EngineError::new(ErrorCode::INDX0001, message)
}

/// Reads an element name test: `local`, `Q{uri}local`, `*:local`,
/// `Q{uri}*` or `*`.
pub(crate) fn name_test(text: &str) -> Result<NameTest, String> {
    let text = text.trim();
    let bad = || format!("{text:?} is not an element name such as hi, Q{{uri}}hi, *:hi or *");
    let ncname = |s: &str| {
        let mut chars = s.chars();
        chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
            && chars.all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
    };
    let local = |s: &str| -> Result<Option<String>, String> {
        match s {
            "*" => Ok(None),
            s if ncname(s) => Ok(Some(s.to_owned())),
            _ => Err(bad()),
        }
    };
    if text == "*" {
        return Ok(NameTest {
            uri: None,
            local: None,
        });
    }
    if let Some(rest) = text.strip_prefix("*:") {
        return Ok(NameTest {
            uri: None,
            local: Some(local(rest)?.ok_or_else(bad)?),
        });
    }
    if let Some(rest) = text.strip_prefix("Q{") {
        let (uri, l) = rest.split_once('}').ok_or_else(bad)?;
        if uri.contains('{') {
            return Err(bad());
        }
        return Ok(NameTest {
            uri: Some(uri.to_owned()),
            local: local(l)?,
        });
    }
    Ok(NameTest {
        uri: Some(String::new()),
        local: Some(local(text)?.ok_or_else(bad)?),
    })
}

/// An element name test written as [`name_test`] reads it.
fn name_text(t: &NameTest) -> String {
    let local = t.local.as_deref().unwrap_or("*");
    match t.uri.as_deref() {
        Some("") => local.to_owned(),
        Some(uri) => format!("Q{{{uri}}}{local}"),
        None if t.local.is_none() => "*".to_owned(),
        None => format!("*:{local}"),
    }
}

/// A path such as `//sense/example`, as [`keys::target_steps`] reads it.
fn path_text(steps: &[Step]) -> String {
    let mut out = String::new();
    for s in steps {
        out.push_str(match s.axis {
            StepAxis::Child => "/",
            StepAxis::Descendant => "//",
        });
        if s.kind == NodeTest::Attribute {
            out.push('@');
        }
        out.push_str(&name_text(&s.name));
    }
    out
}

impl FullTextSpec {
    /// The spec that declares `def`, as `ListIndexes` reports it: `inline`
    /// holds what was added to the default list, or, if the default list
    /// was replaced, the whole list with `replace_inline`.
    pub fn from_def(def: &FullTextDef) -> Self {
        let defaults = FullTextDef::default_inline();
        let (inline, replace_inline) = if def.inline.starts_with(&defaults) {
            (&def.inline[defaults.len()..], false)
        } else {
            (&def.inline[..], true)
        };
        Self {
            units: def.units.iter().map(|u| path_text(u)).collect(),
            inline: inline.iter().map(name_text).collect(),
            replace_inline,
            skip: def.skip.iter().map(name_text).collect(),
            language: match def.language {
                Language::Czech => "cs",
                Language::Latin => "la",
                Language::English => "en",
                Language::Other => "",
            }
            .to_owned(),
            no_latin_rules: !def.latin_rules,
            lemmas: def.lemmas,
        }
    }

    /// The definition this spec describes.
    ///
    /// # Errors
    /// `urdr:INDX0001` for no unit, a unit that is not such a path, a name
    /// that is not a name test, or an unknown language.
    pub fn to_def(&self) -> Result<FullTextDef, EngineError> {
        if self.units.is_empty() {
            return Err(invalid(
                "a full-text index needs at least one unit path".into(),
            ));
        }
        let units = self
            .units
            .iter()
            .map(|u| keys::target_steps(u))
            .collect::<Result<Vec<_>, _>>()
            .map_err(invalid)?;
        let names = |list: &[String]| -> Result<Vec<NameTest>, EngineError> {
            list.iter().map(|n| name_test(n).map_err(invalid)).collect()
        };
        let mut def = FullTextDef::new(units);
        let inline = names(&self.inline)?;
        if self.replace_inline {
            def.inline = inline;
        } else {
            def.inline.extend(inline);
        }
        def.skip = names(&self.skip)?;
        def.language = match self.language.trim() {
            "" => Language::Other,
            tag => match Language::from_tag(tag) {
                Language::Other => {
                    return Err(invalid(format!(
                        "unknown full-text language {tag:?}: use cs, la, en or none"
                    )));
                }
                l => l,
            },
        };
        def.latin_rules = !self.no_latin_rules;
        def.lemmas = self.lemmas;
        def.check()
            .map_err(|e| invalid(format!("invalid full-text index: {e}")))?;
        Ok(def)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn name_tests() {
        let t = |s: &str| name_test(s).map(|t| (t.uri, t.local));
        assert_eq!(
            t("note").unwrap(),
            (Some(String::new()), Some("note".into()))
        );
        assert_eq!(t("*:note").unwrap(), (None, Some("note".into())));
        assert_eq!(
            t("Q{http://www.tei-c.org/ns/1.0}hi").unwrap(),
            (
                Some("http://www.tei-c.org/ns/1.0".into()),
                Some("hi".into())
            )
        );
        assert_eq!(t("Q{u}*").unwrap(), (Some("u".into()), None));
        assert_eq!(t("*").unwrap(), (None, None));
        for bad in ["", "a b", "tei:hi", "Q{u", "*:*", "1a", "Q{a{b}c"] {
            assert!(name_test(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn definitions_become_specs_again() {
        for spec in [
            FullTextSpec {
                units: vec!["//lemma".into(), "/dict//sense/example".into()],
                inline: vec!["seg".into(), "*:w".into()],
                skip: vec!["Q{http://www.tei-c.org/ns/1.0}note".into(), "Q{u}*".into()],
                language: "la".into(),
                no_latin_rules: true,
                lemmas: true,
                ..FullTextSpec::default()
            },
            FullTextSpec {
                units: vec!["//entry".into()],
                inline: vec!["hi".into(), "*".into()],
                replace_inline: true,
                ..FullTextSpec::default()
            },
            FullTextSpec {
                units: vec!["//entry".into()],
                ..FullTextSpec::default()
            },
        ] {
            let def = spec.to_def().unwrap();
            assert_eq!(FullTextSpec::from_def(&def), spec);
            assert_eq!(FullTextSpec::from_def(&def).to_def().unwrap(), def);
        }
    }

    #[test]
    fn specs_become_definitions() {
        let spec = FullTextSpec {
            units: vec!["//lemma".into(), "//sense/example".into()],
            inline: vec!["seg".into()],
            skip: vec!["note".into()],
            language: "cs".into(),
            ..FullTextSpec::default()
        };
        let def = spec.to_def().unwrap();
        assert_eq!(def.units.len(), 2);
        assert_eq!(def.inline.len(), FullTextDef::default_inline().len() + 1);
        assert_eq!(def.skip.len(), 1);
        assert_eq!(def.language, Language::Czech);
        assert!(def.latin_rules);
        let replaced = FullTextSpec {
            replace_inline: true,
            no_latin_rules: true,
            ..spec.clone()
        }
        .to_def()
        .unwrap();
        assert_eq!(replaced.inline.len(), 1);
        assert!(!replaced.latin_rules);
        let code = |s: FullTextSpec| s.to_def().unwrap_err().code.to_string();
        assert_eq!(code(FullTextSpec::default()), "urdr:INDX0001");
        for bad in [
            FullTextSpec {
                units: vec!["//a[1]".into()],
                ..FullTextSpec::default()
            },
            FullTextSpec {
                units: vec!["//entry/@n".into()],
                ..FullTextSpec::default()
            },
            FullTextSpec {
                language: "klingon".into(),
                ..spec.clone()
            },
            FullTextSpec {
                skip: vec!["no such".into()],
                ..spec
            },
        ] {
            assert_eq!(code(bad), "urdr:INDX0001");
        }
    }
}
