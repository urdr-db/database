//! Collation URIs, Unicode Collation Algorithm, number and date formatting helpers.
//!
//! Layer: 1. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! A *collation* decides how strings compare: whether `é` equals `e`, whether
//! `Z` sorts before `a`, and where `ch` goes in Czech (after `h`). This crate
//! provides the three collations XPath and XQuery name:
//!
//! - the Unicode code point collation ([`CODEPOINT_URI`]), which compares
//!   characters by their numbers;
//! - the HTML ASCII case-insensitive collation
//!   ([`HTML_ASCII_CASE_INSENSITIVE_URI`]), which also treats `A`-`Z` as
//!   `a`-`z`;
//! - the Unicode Collation Algorithm ([`UCA_URI`]) with the parameters of
//!   XPath and XQuery Functions and Operators 3.1, section 5.3.3
//!   (`lang`, `strength`, `alternate`, `maxVariable`, `caseLevel`,
//!   `caseFirst`, `numeric`, `fallback`, and `backwards` for the root
//!   order, English and French), on ICU4X. `lang=cs` gives the Czech
//!   tailoring;
//! - Urdr's fold collation ([`FOLD_URI`], decision `fold-collation`), where
//!   strings are equal when their [`fold`]ed forms are: accents and case
//!   are ignored, exactly as the value index's folded keys ignore them.
//!
//! Each collation can make *sort keys* ([`Collation::sort_key`]): byte
//! strings that compare, byte by byte, the way the collation compares the
//! original strings. Indexes store them so that ordered lookups need no
//! collation at search time.
//!
//! Separately, [`fold`] makes *folded keys* for search: `VESMÍR`, `vesmír`
//! and `vesmir` all fold to `vesmir`. See the [`fold`](mod@fold) module.
//!
//! Stored keys depend on library data. Indexes record [`SORT_KEY_VERSION`] and
//! [`FOLD_VERSION`] next to the keys they store and rebuild them when either
//! changes.
#![forbid(unsafe_code)]

mod bound;
pub mod fold;
mod normalize;
mod search;
mod uri;

use std::cmp::Ordering;
use std::fmt;
use std::sync::Arc;

use icu_collator::options::CollatorOptions;
use icu_collator::{CollatorBorrowed, CollatorPreferences};

pub use bound::FoldedBound;
pub use fold::{FOLD_VERSION, fold, fold_into, fold_prefix};
pub use normalize::{NormalizationForm, normalize};
pub use uri::UcaOptions;

/// Option types used in [`UcaOptions`], re-exported so callers need no direct
/// ICU4X dependency.
pub use icu_collator::options::{AlternateHandling, CaseLevel, MaxVariable, Strength};
pub use icu_collator::preferences::{CollationCaseFirst, CollationNumericOrdering};

/// The Unicode version of the character data that collation and
/// normalization use: the version the ICU4X data crates were generated
/// from. Update it when the ICU4X dependency is upgraded.
pub const UNICODE_VERSION: &str = "18.0";

/// The Unicode code point collation.
pub const CODEPOINT_URI: &str = "http://www.w3.org/2005/xpath-functions/collation/codepoint";

/// The HTML ASCII case-insensitive collation.
pub const HTML_ASCII_CASE_INSENSITIVE_URI: &str =
    "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive";

/// The Unicode Collation Algorithm. Parameters follow `?`, separated by `;`,
/// for example `http://www.w3.org/2013/collation/UCA?lang=cs;strength=primary`.
pub const UCA_URI: &str = "http://www.w3.org/2013/collation/UCA";

/// Urdr's fold collation (decision `fold-collation`): two strings are equal
/// when their [`fold`]ed forms are, so `VŠEMÍR`, `všemír` and `vsemir` are
/// one value. Strings order by their folded forms in code point order.
pub const FOLD_URI: &str = "urn:urdr:collation:fold";

/// Version of the sort keys [`Collation::sort_key`] makes. Sort keys from the
/// UCA collation come from ICU4X data, which can change when the dependency is
/// upgraded. Bump this number whenever that happens (the golden test in this
/// crate fails when the keys change), so indexes know to rebuild.
pub const SORT_KEY_VERSION: u32 = 1;

/// An error in choosing a collation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollationError {
    /// The collation URI is not supported (`err:FOCH0002`).
    Unsupported {
        /// The URI as given.
        uri: String,
        /// Why it is not supported.
        reason: String,
    },
}

impl CollationError {
    /// The W3C error code, without the `err:` prefix.
    pub fn code(&self) -> &'static str {
        match self {
            CollationError::Unsupported { .. } => "FOCH0002",
        }
    }
}

impl fmt::Display for CollationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CollationError::Unsupported { uri, reason } => {
                write!(f, "unsupported collation {uri}: {reason}")
            }
        }
    }
}

impl std::error::Error for CollationError {}

/// A collation: how strings compare, and how to make sort keys that compare
/// the same way. Cheap to clone and safe to share between threads.
#[derive(Debug, Clone)]
pub struct Collation {
    uri: Arc<str>,
    kind: Kind,
}

#[derive(Debug, Clone)]
enum Kind {
    Codepoint,
    HtmlAsciiCaseInsensitive,
    /// The collator, whether it is numeric (`numeric=yes`), and its
    /// options when they keep a [`FoldedBound`].
    Uca(
        Arc<CollatorBorrowed<'static>>,
        bool,
        Option<Arc<UcaOptions>>,
    ),
    Fold,
}

impl Collation {
    /// The Unicode code point collation.
    pub fn codepoint() -> Self {
        Collation {
            uri: Arc::from(CODEPOINT_URI),
            kind: Kind::Codepoint,
        }
    }

    /// The HTML ASCII case-insensitive collation.
    pub fn html_ascii_case_insensitive() -> Self {
        Collation {
            uri: Arc::from(HTML_ASCII_CASE_INSENSITIVE_URI),
            kind: Kind::HtmlAsciiCaseInsensitive,
        }
    }

    /// Urdr's fold collation ([`FOLD_URI`]).
    pub fn fold() -> Self {
        Collation {
            uri: Arc::from(FOLD_URI),
            kind: Kind::Fold,
        }
    }

    /// A UCA collation with the given options.
    pub fn uca(options: &UcaOptions) -> Result<Self, CollationError> {
        let uri = uca_uri(options);
        let collator = uca_collator(&uri, options)?;
        Ok(Collation {
            uri: Arc::from(uri),
            kind: Kind::Uca(Arc::new(collator), numeric(options), bounded(options)),
        })
    }

    /// Resolves an absolute collation URI. Relative URIs must be resolved
    /// against the static base URI by the caller first.
    ///
    /// ```
    /// use urdr_collation::Collation;
    /// let cs = Collation::from_uri("http://www.w3.org/2013/collation/UCA?lang=cs").unwrap();
    /// assert!(cs.compare("hrad", "chata").is_lt()); // ch comes after h in Czech
    /// ```
    pub fn from_uri(uri: &str) -> Result<Self, CollationError> {
        if uri == CODEPOINT_URI {
            return Ok(Collation::codepoint());
        }
        if uri == HTML_ASCII_CASE_INSENSITIVE_URI {
            return Ok(Collation::html_ascii_case_insensitive());
        }
        if uri == FOLD_URI {
            return Ok(Collation::fold());
        }
        let query = match uri.strip_prefix(UCA_URI) {
            Some("") => "",
            Some(rest) => match rest.strip_prefix('?') {
                Some(query) => query,
                None => return Err(not_known(uri)),
            },
            None => return Err(not_known(uri)),
        };
        let options = uri::parse_uca_params(uri, query)?;
        let collator = uca_collator(uri, &options)?;
        Ok(Collation {
            uri: Arc::from(uri),
            kind: Kind::Uca(Arc::new(collator), numeric(&options), bounded(&options)),
        })
    }

    /// The same collation under another URI, for a collation a host
    /// defines under its own name. Collations compare equal by URI, so
    /// this one is equal only to others made under `uri`.
    ///
    /// ```
    /// use urdr_collation::Collation;
    /// let c = Collation::fold().with_uri("http://example.com/blind");
    /// assert_eq!(c.uri(), "http://example.com/blind");
    /// assert!(c.equals("Straße", "STRASSE"));
    /// ```
    #[must_use]
    pub fn with_uri(mut self, uri: &str) -> Self {
        self.uri = Arc::from(uri);
        self
    }

    /// The collation's URI, as given to [`Collation::from_uri`].
    pub fn uri(&self) -> &str {
        &self.uri
    }

    /// Whether this is the code point collation, where comparing strings is
    /// comparing their UTF-8 bytes.
    pub fn is_codepoint(&self) -> bool {
        matches!(self.kind, Kind::Codepoint)
    }

    /// Compares two strings.
    pub fn compare(&self, a: &str, b: &str) -> Ordering {
        match &self.kind {
            // UTF-8 byte order is code point order.
            Kind::Codepoint => a.cmp(b),
            Kind::HtmlAsciiCaseInsensitive => a
                .bytes()
                .map(|b| b.to_ascii_lowercase())
                .cmp(b.bytes().map(|b| b.to_ascii_lowercase())),
            Kind::Uca(c, ..) => c.compare(a, b),
            Kind::Fold => fold(a).cmp(&fold(b)),
        }
    }

    /// Whether the collation can match parts of strings ("collation units"),
    /// as `fn:contains`, `fn:starts-with`, `fn:ends-with`,
    /// `fn:substring-before` and `fn:substring-after` need. A numeric UCA
    /// collation cannot: it compares a run of digits as one number, so
    /// `10` is not a prefix of `100` under it. Those functions raise
    /// `FOCH0004` for such a collation.
    pub fn supports_collation_units(&self) -> bool {
        !matches!(self.kind, Kind::Uca(_, true, _))
    }

    /// Whether two strings are equal under this collation.
    pub fn equals(&self, a: &str, b: &str) -> bool {
        self.compare(a, b) == Ordering::Equal
    }

    /// Whether `haystack` contains `needle` under this collation (XPath's
    /// "collation units"), as `fn:contains` needs. A zero-length `needle`,
    /// or one the collation ignores entirely, is contained in every string.
    pub fn contains(&self, haystack: &str, needle: &str) -> bool {
        match &self.kind {
            Kind::Codepoint => haystack.contains(needle),
            Kind::HtmlAsciiCaseInsensitive => haystack
                .to_ascii_lowercase()
                .contains(&needle.to_ascii_lowercase()),
            Kind::Fold => fold(haystack).contains(&fold(needle)),
            Kind::Uca(..) => self.find(haystack, needle).is_some(),
        }
    }

    /// Whether `haystack` starts with `needle` under this collation
    /// (`fn:starts-with`).
    pub fn starts_with(&self, haystack: &str, needle: &str) -> bool {
        match &self.kind {
            Kind::Codepoint => haystack.starts_with(needle),
            Kind::HtmlAsciiCaseInsensitive => haystack
                .to_ascii_lowercase()
                .starts_with(&needle.to_ascii_lowercase()),
            Kind::Fold => fold(haystack).starts_with(&fold(needle)),
            Kind::Uca(..) => search::prefix(haystack, needle, &|a, b| self.compare(a, b)).is_some(),
        }
    }

    /// Whether `haystack` ends with `needle` under this collation
    /// (`fn:ends-with`).
    pub fn ends_with(&self, haystack: &str, needle: &str) -> bool {
        match &self.kind {
            Kind::Codepoint => haystack.ends_with(needle),
            Kind::HtmlAsciiCaseInsensitive => haystack
                .to_ascii_lowercase()
                .ends_with(&needle.to_ascii_lowercase()),
            Kind::Fold => fold(haystack).ends_with(&fold(needle)),
            Kind::Uca(..) => search::suffix(haystack, needle, &|a, b| self.compare(a, b)).is_some(),
        }
    }

    /// The byte range of the first minimal match of `needle` in
    /// `haystack` under this collation, as `fn:substring-before` and
    /// `fn:substring-after` need. A zero-length `needle` matches at the
    /// start. See the `search` module for how matches are found.
    pub fn find(&self, haystack: &str, needle: &str) -> Option<std::ops::Range<usize>> {
        match &self.kind {
            Kind::Codepoint => haystack.find(needle).map(|i| i..i + needle.len()),
            // ASCII lower-casing keeps every byte offset.
            Kind::HtmlAsciiCaseInsensitive => {
                let needle = needle.to_ascii_lowercase();
                haystack
                    .to_ascii_lowercase()
                    .find(&needle)
                    .map(|i| i..i + needle.len())
            }
            Kind::Fold | Kind::Uca(..) => {
                search::find(haystack, needle, &|a, b| self.compare(a, b))
            }
        }
    }

    /// The sort key of `s`: comparing two keys byte by byte gives the same
    /// result as [`Collation::compare`] on the strings.
    pub fn sort_key(&self, s: &str) -> Vec<u8> {
        let mut key = Vec::with_capacity(s.len() * 2);
        self.write_sort_key(s, &mut key);
        key
    }

    /// Appends the sort key of `s` to `out`.
    pub fn write_sort_key(&self, s: &str, out: &mut Vec<u8>) {
        match &self.kind {
            Kind::Codepoint => out.extend_from_slice(s.as_bytes()),
            Kind::HtmlAsciiCaseInsensitive => {
                out.extend(s.bytes().map(|b| b.to_ascii_lowercase()));
            }
            Kind::Uca(c, ..) => {
                // Writing into a Vec cannot fail.
                let Ok(()) = c.write_sort_key_to(s, out);
            }
            Kind::Fold => out.extend_from_slice(fold(s).as_bytes()),
        }
    }
}

impl Collation {
    /// A lower bound on where strings sort in this collation, from their
    /// folded keys, when the collation keeps one: a UCA collation of the
    /// root order or of a language in [`FoldedBound::LANGS`], with spaces,
    /// punctuation and digits handled by default. A top-N lookup over the
    /// value index uses it to stop reading early.
    pub fn folded_bound(&self) -> Option<FoldedBound> {
        match &self.kind {
            Kind::Uca(_, _, Some(options)) => FoldedBound::new(options),
            _ => None,
        }
    }
}

impl PartialEq for Collation {
    /// Two collations are equal if they were made from the same URI.
    fn eq(&self, other: &Self) -> bool {
        self.uri == other.uri
    }
}

impl Eq for Collation {}

fn not_known(uri: &str) -> CollationError {
    CollationError::Unsupported {
        uri: uri.to_owned(),
        reason: "not a known collation URI".to_owned(),
    }
}

fn uca_collator(
    uri: &str,
    options: &UcaOptions,
) -> Result<CollatorBorrowed<'static>, CollationError> {
    // `backwards` is CLDR's `fr-CA` tailoring: the root collation, which
    // English and French use, compared backwards at the second level.
    let lang = if options.backwards {
        Some("fr-CA")
    } else {
        options.lang.as_deref()
    };
    let mut prefs = match lang {
        Some(lang) => {
            let locale = icu_locale_core::Locale::try_from_str(lang).map_err(|e| {
                CollationError::Unsupported {
                    uri: uri.to_owned(),
                    reason: format!("`lang={lang}` is not a language tag: {e}"),
                }
            })?;
            CollatorPreferences::from(&locale)
        }
        None => CollatorPreferences::default(),
    };
    if options.case_first.is_some() {
        prefs.case_first = options.case_first;
    }
    if options.numeric.is_some() {
        prefs.numeric_ordering = options.numeric;
    }
    let mut icu_options = CollatorOptions::default();
    icu_options.strength = match options.strength {
        Some(Strength::Quaternary) if options.blanked => Some(Strength::Tertiary),
        s => s,
    };
    icu_options.alternate_handling = options.alternate;
    icu_options.max_variable = options.max_variable;
    icu_options.case_level = options.case_level;
    CollatorBorrowed::try_new(prefs, icu_options).map_err(|e| CollationError::Unsupported {
        uri: uri.to_owned(),
        reason: e.to_string(),
    })
}

fn bounded(options: &UcaOptions) -> Option<Arc<UcaOptions>> {
    FoldedBound::holds_for(options).then(|| Arc::new(options.clone()))
}

fn numeric(options: &UcaOptions) -> bool {
    options.numeric == Some(icu_collator::preferences::CollationNumericOrdering::True)
}

/// The canonical URI for a set of UCA options.
fn uca_uri(options: &UcaOptions) -> String {
    use icu_collator::options::{AlternateHandling, CaseLevel, MaxVariable, Strength};
    use icu_collator::preferences::{CollationCaseFirst, CollationNumericOrdering};

    let mut params: Vec<String> = Vec::new();
    if let Some(lang) = &options.lang {
        params.push(format!("lang={lang}"));
    }
    if let Some(s) = options.strength {
        params.push(
            match s {
                Strength::Primary => "strength=primary",
                Strength::Secondary => "strength=secondary",
                Strength::Quaternary => "strength=quaternary",
                Strength::Identical => "strength=identical",
                _ => "strength=tertiary",
            }
            .to_owned(),
        );
    }
    if let Some(a) = options.alternate {
        params.push(
            match a {
                AlternateHandling::Shifted if options.blanked => "alternate=blanked",
                AlternateHandling::Shifted => "alternate=shifted",
                _ => "alternate=non-ignorable",
            }
            .to_owned(),
        );
    }
    if let Some(m) = options.max_variable {
        params.push(
            match m {
                MaxVariable::Space => "maxVariable=space",
                MaxVariable::Symbol => "maxVariable=symbol",
                MaxVariable::Currency => "maxVariable=currency",
                _ => "maxVariable=punct",
            }
            .to_owned(),
        );
    }
    if let Some(c) = options.case_level {
        params.push(
            match c {
                CaseLevel::On => "caseLevel=yes",
                _ => "caseLevel=no",
            }
            .to_owned(),
        );
    }
    if let Some(c) = options.case_first {
        match c {
            CollationCaseFirst::Upper => params.push("caseFirst=upper".to_owned()),
            CollationCaseFirst::Lower => params.push("caseFirst=lower".to_owned()),
            _ => {}
        }
    }
    if let Some(n) = options.numeric {
        params.push(
            match n {
                CollationNumericOrdering::True => "numeric=yes",
                _ => "numeric=no",
            }
            .to_owned(),
        );
    }
    if options.backwards {
        params.push("backwards=yes".to_owned());
    }
    if params.is_empty() {
        UCA_URI.to_owned()
    } else {
        format!("{UCA_URI}?{}", params.join(";"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Tests may unwrap (CLAUDE.md).
mod tests {
    use super::*;

    #[test]
    fn known_uris_resolve() {
        assert!(Collation::from_uri(CODEPOINT_URI).unwrap().is_codepoint());
        assert!(Collation::from_uri(HTML_ASCII_CASE_INSENSITIVE_URI).is_ok());
        assert!(Collation::from_uri(UCA_URI).is_ok());
        assert!(Collation::from_uri(&format!("{UCA_URI}?lang=cs;strength=primary")).is_ok());
    }

    #[test]
    fn unknown_uris_fail_with_foch0002() {
        for uri in [
            "http://example.com/collation",
            "http://www.w3.org/2013/collation/UCAX",
            "http://www.w3.org/2013/collation/UCA?fallback=no;version=1.0",
            "http://www.w3.org/2013/collation/UCA?lang=cs;lang=de",
        ] {
            let err = Collation::from_uri(uri).unwrap_err();
            assert_eq!(err.code(), "FOCH0002", "{uri}");
        }
    }

    #[test]
    fn html_ascii_case_insensitive_folds_only_ascii() {
        let c = Collation::html_ascii_case_insensitive();
        assert!(c.equals("HeLLo", "hello"));
        assert!(!c.equals("É", "é"));
        assert!(c.compare("a", "B").is_lt());
        assert_eq!(c.sort_key("ABC"), b"abc");
    }

    #[test]
    fn uca_substring_matching() {
        let primary = Collation::from_uri(&format!("{UCA_URI}?lang=en;strength=primary")).unwrap();
        assert!(primary.contains("Le Café", "cafe"));
        assert!(primary.starts_with("ÉCOLE", "eco"));
        assert!(primary.ends_with("naïve", "IVE"));
        assert!(!primary.contains("abc", "abd"));
        assert!(primary.contains("abc", ""));
        assert_eq!(primary.find("xx Ab yy", "ab"), Some(3..5));
        let tertiary =
            Collation::from_uri(&format!("{UCA_URI}?lang=en;strength=tertiary")).unwrap();
        assert!(!tertiary.contains("Le Café", "cafe"));
        // `e` does not match the first half of a decomposed `é`.
        assert!(!tertiary.contains("cafe\u{301}", "cafe"));
        assert!(primary.contains("cafe\u{301}", "cafe"));
        let shifted = Collation::from_uri(&format!(
            "{UCA_URI}?lang=en;alternate=shifted;strength=primary"
        ))
        .unwrap();
        assert!(shifted.contains("co-operate", "cooperate"));
        assert_eq!(shifted.find("a-b-c", "bc"), Some(2..5));
    }

    #[test]
    fn blanked_ignores_spaces_at_every_level() {
        let uca = |q: &str| Collation::from_uri(&format!("{UCA_URI}?{q}")).unwrap();
        let blanked = uca("lang=en;alternate=blanked;strength=quaternary");
        assert!(blanked.equals("database", "data base"));
        let shifted = uca("lang=en;alternate=shifted;strength=quaternary");
        assert!(!shifted.equals("database", "data base"));
        assert_eq!(
            Collation::from_uri(blanked.uri()).unwrap().uri(),
            blanked.uri()
        );
    }

    #[test]
    fn numeric_collations_have_no_collation_units() {
        let numeric = Collation::from_uri(&format!("{UCA_URI}?numeric=yes")).unwrap();
        assert!(!numeric.supports_collation_units());
        assert!(numeric.compare("a2", "a10").is_lt());
        assert!(
            Collation::from_uri(UCA_URI)
                .unwrap()
                .supports_collation_units()
        );
        assert!(Collation::codepoint().supports_collation_units());
    }

    #[test]
    fn backwards_compares_accents_from_the_end() {
        let forwards = Collation::from_uri(&format!("{UCA_URI}?lang=en")).unwrap();
        let backwards = Collation::from_uri(&format!("{UCA_URI}?lang=en;backwards=yes")).unwrap();
        // The last accent decides when accents are read from the end.
        assert_eq!(forwards.compare("cote", "côte"), Ordering::Less);
        assert_eq!(forwards.compare("côte", "coté"), Ordering::Greater);
        assert_eq!(backwards.compare("côte", "coté"), Ordering::Less);
        assert_eq!(backwards.uri(), format!("{UCA_URI}?lang=en;backwards=yes"));
    }

    #[test]
    fn uca_options_round_trip_through_their_uri() {
        let options = UcaOptions {
            lang: Some("cs".to_owned()),
            strength: Some(icu_collator::options::Strength::Primary),
            ..UcaOptions::default()
        };
        let c = Collation::uca(&options).unwrap();
        assert_eq!(c.uri(), format!("{UCA_URI}?lang=cs;strength=primary"));
        assert_eq!(Collation::from_uri(c.uri()).unwrap(), c);
    }
}
