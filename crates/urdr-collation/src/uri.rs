//! Parsing of UCA collation URIs (XPath and XQuery Functions and Operators
//! 3.1, section 5.3.3).

use icu_collator::options::{AlternateHandling, CaseLevel, MaxVariable, Strength};
use icu_collator::preferences::{CollationCaseFirst, CollationNumericOrdering};

use crate::CollationError;

/// Options of a UCA collation, as given by the parameters of a
/// `http://www.w3.org/2013/collation/UCA` URI. `None` means the default of
/// the language's tailoring.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UcaOptions {
    /// `lang`: a BCP 47 language tag, such as `cs`. `None` is the root
    /// collation.
    pub lang: Option<String>,
    /// `strength`.
    pub strength: Option<Strength>,
    /// `alternate`: whether spaces and punctuation are ignored (`shifted`).
    pub alternate: Option<AlternateHandling>,
    /// `maxVariable`: how much counts as "spaces and punctuation".
    pub max_variable: Option<MaxVariable>,
    /// `caseLevel`.
    pub case_level: Option<CaseLevel>,
    /// `caseFirst`.
    pub case_first: Option<CollationCaseFirst>,
    /// `numeric`: digits sort by numeric value, so `a2` comes before `a10`.
    pub numeric: Option<CollationNumericOrdering>,
    /// `alternate=blanked`: spaces and punctuation are ignored at every
    /// level. `alternate` is then `shifted`, and a quaternary strength,
    /// the level where `shifted` still sees them, is lowered to tertiary.
    pub blanked: bool,
    /// `backwards=yes`: accents compare from the end of the string, the
    /// French-Canadian order. Supported for the root collation, English
    /// and French, as CLDR's `fr-CA` tailoring, which is the root
    /// collation with exactly this change.
    pub backwards: bool,
}

/// Languages whose collation is the root collation, so that the root
/// collation compared backwards at the second level is CLDR's `fr-CA`.
const BACKWARDS_LANGS: [&str; 2] = ["en", "fr"];

/// Whether `backwards=yes` can be honoured with `lang`.
fn backwards_supported(lang: Option<&str>) -> bool {
    lang.is_none_or(|l| {
        let language = l.split(['-', '_']).next().unwrap_or(l);
        BACKWARDS_LANGS
            .iter()
            .any(|b| language.eq_ignore_ascii_case(b))
    })
}

/// Parses the query part of a UCA collation URI (the text after `?`, or
/// empty). `uri` is the whole URI, for error messages.
pub(crate) fn parse_uca_params(uri: &str, query: &str) -> Result<UcaOptions, CollationError> {
    let mut params: Vec<(&str, &str)> = Vec::new();
    for part in query.split(';').filter(|p| !p.is_empty()) {
        let Some((key, value)) = part.split_once('=') else {
            return Err(unsupported(uri, format!("parameter `{part}` has no value")));
        };
        if params.iter().any(|(k, _)| *k == key) {
            return Err(unsupported(
                uri,
                format!("parameter `{key}` is given twice"),
            ));
        }
        params.push((key, value));
    }

    let fallback = match params.iter().find(|(k, _)| *k == "fallback") {
        None => true,
        Some((_, "yes")) => true,
        Some((_, "no")) => false,
        Some((_, v)) => {
            return Err(unsupported(
                uri,
                format!("`fallback={v}` must be yes or no"),
            ));
        }
    };

    let mut options = UcaOptions::default();
    // `backwards` depends on `lang`, which may come after it.
    let mut backwards = None;
    for (key, value) in params {
        if key == "backwards" {
            backwards = Some(value);
            continue;
        }
        // With fallback=yes an unsupported parameter or value is ignored and
        // the default is used; with fallback=no it is an error.
        let supported = apply(&mut options, key, value);
        if !supported && !fallback {
            return Err(unsupported(
                uri,
                format!("`{key}={value}` is not supported"),
            ));
        }
    }
    if let Some(value) = backwards {
        let supported = match value {
            "no" => true,
            "yes" if backwards_supported(options.lang.as_deref()) => {
                options.backwards = true;
                true
            }
            _ => false,
        };
        if !supported && !fallback {
            return Err(unsupported(
                uri,
                format!("`backwards={value}` is not supported"),
            ));
        }
    }
    Ok(options)
}

/// Applies one parameter. Returns false if the parameter or its value is not
/// supported.
fn apply(options: &mut UcaOptions, key: &str, value: &str) -> bool {
    match key {
        "fallback" => true,
        "lang" => {
            if icu_locale_core::Locale::try_from_str(value).is_err() {
                return false;
            }
            options.lang = Some(value.to_owned());
            true
        }
        "strength" => {
            options.strength = Some(match value {
                "primary" | "1" => Strength::Primary,
                "secondary" | "2" => Strength::Secondary,
                "tertiary" | "3" => Strength::Tertiary,
                "quaternary" | "4" => Strength::Quaternary,
                "identical" | "5" => Strength::Identical,
                _ => return false,
            });
            true
        }
        "alternate" => match value {
            "non-ignorable" => {
                options.alternate = Some(AlternateHandling::NonIgnorable);
                true
            }
            "shifted" => {
                options.alternate = Some(AlternateHandling::Shifted);
                true
            }
            // ICU has no "blanked": it is "shifted", which ignores spaces
            // and punctuation at the first three levels, without the
            // quaternary level (see `UcaOptions::blanked`).
            "blanked" => {
                options.alternate = Some(AlternateHandling::Shifted);
                options.blanked = true;
                true
            }
            _ => false,
        },
        "maxVariable" => {
            options.max_variable = Some(match value {
                "space" => MaxVariable::Space,
                "punct" => MaxVariable::Punctuation,
                "symbol" => MaxVariable::Symbol,
                "currency" => MaxVariable::Currency,
                _ => return false,
            });
            true
        }
        "caseLevel" => {
            options.case_level = Some(match value {
                "yes" => CaseLevel::On,
                "no" => CaseLevel::Off,
                _ => return false,
            });
            true
        }
        "caseFirst" => {
            options.case_first = Some(match value {
                "upper" => CollationCaseFirst::Upper,
                "lower" => CollationCaseFirst::Lower,
                _ => return false,
            });
            true
        }
        "numeric" => {
            options.numeric = Some(match value {
                "yes" => CollationNumericOrdering::True,
                "no" => CollationNumericOrdering::False,
                _ => return false,
            });
            true
        }
        // ICU4X always normalizes, which gives the same results as
        // normalization=no for normalized input and correct results otherwise.
        "normalization" => matches!(value, "yes" | "no"),
        // Script reordering and other UCA versions than the library's
        // own are not supported. `backwards` is applied by the caller.
        "reorder" | "version" => false,
        _ => false,
    }
}

fn unsupported(uri: &str, reason: String) -> CollationError {
    CollationError::Unsupported {
        uri: uri.to_owned(),
        reason,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use super::*;

    const URI: &str = "http://www.w3.org/2013/collation/UCA";

    #[test]
    fn parses_parameters() {
        let o = parse_uca_params(URI, "lang=cs;strength=primary;numeric=yes").unwrap();
        assert_eq!(o.lang.as_deref(), Some("cs"));
        assert_eq!(o.strength, Some(Strength::Primary));
        assert_eq!(o.numeric, Some(CollationNumericOrdering::True));
        let o = parse_uca_params(URI, "strength=2;alternate=shifted;maxVariable=space").unwrap();
        assert_eq!(o.strength, Some(Strength::Secondary));
        assert_eq!(o.alternate, Some(AlternateHandling::Shifted));
        assert_eq!(o.max_variable, Some(MaxVariable::Space));
    }

    #[test]
    fn fallback_decides_whether_unsupported_values_fail() {
        assert!(parse_uca_params(URI, "strength=bogus").is_ok());
        assert!(parse_uca_params(URI, "reorder=Grek").is_ok());
        assert!(parse_uca_params(URI, "fallback=no;strength=bogus").is_err());
        assert!(parse_uca_params(URI, "fallback=no;reorder=Grek").is_err());
        assert!(parse_uca_params(URI, "fallback=no;unknown=1").is_err());
        assert!(parse_uca_params(URI, "fallback=no;lang=cs;strength=primary").is_ok());
        assert!(parse_uca_params(URI, "fallback=maybe").is_err());
    }

    #[test]
    fn backwards_needs_a_language_with_the_root_order() {
        assert!(
            parse_uca_params(URI, "backwards=yes;lang=en")
                .unwrap()
                .backwards
        );
        assert!(
            parse_uca_params(URI, "lang=fr-FR;backwards=yes;fallback=no")
                .unwrap()
                .backwards
        );
        assert!(parse_uca_params(URI, "backwards=yes").unwrap().backwards);
        assert!(
            !parse_uca_params(URI, "backwards=yes;lang=de")
                .unwrap()
                .backwards
        );
        assert!(parse_uca_params(URI, "backwards=yes;lang=de;fallback=no").is_err());
        assert!(
            !parse_uca_params(URI, "backwards=no;fallback=no")
                .unwrap()
                .backwards
        );
    }

    #[test]
    fn rejects_malformed_parameters() {
        assert!(parse_uca_params(URI, "lang").is_err());
        assert!(parse_uca_params(URI, "lang=cs;lang=de").is_err());
    }

    #[test]
    fn blanked_is_shifted_without_the_quaternary_level() {
        let o = parse_uca_params(URI, "alternate=blanked;fallback=no").unwrap();
        assert_eq!(o.alternate, Some(AlternateHandling::Shifted));
        assert!(o.blanked);
    }
}
