//! Numbers as pictures say: the format tokens shared by `fn:format-integer`
//! (Functions and Operators 3.1, section 4.6.1) and the components of
//! `fn:format-date` and its relatives (section 9.8.4).
//!
//! A format token is either a decimal digit pattern such as `001` or
//! `#,##0` (digits from any Unicode digit family), or one of `a`, `A`
//! (letters), `i`, `I` (Roman numerals), `w`, `W`, `Ww` (words). A second
//! modifier `o` asks for an ordinal ("1st", "first").

use urdr_xdm::{XdmError, XdmResult};

/// The zero digit of each Unicode decimal digit family (general category
/// Nd); each family is the ten code points from its zero.
const ZEROS: &[u32] = &[
    0x30, 0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66,
    0xDE6, 0xE50, 0xED0, 0xF20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90,
    0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0, 0xFF10,
    0x104A0, 0x10D30, 0x11066, 0x110F0, 0x11136, 0x111D0, 0x112F0, 0x11450, 0x114D0, 0x11650,
    0x116C0, 0x11730, 0x118E0, 0x11950, 0x11C50, 0x11D50, 0x11DA0, 0x16A60, 0x16B50, 0x1D7CE,
    0x1D7D8, 0x1D7E2, 0x1D7EC, 0x1D7F6, 0x1E140, 0x1E2F0, 0x1E950, 0x1FBF0,
];

/// The zero of the digit family `c` belongs to, if it is a decimal digit.
pub(super) fn digit_zero(c: char) -> Option<u32> {
    let c = u32::from(c);
    ZEROS.iter().copied().find(|z| (*z..*z + 10).contains(&c))
}

/// Whether `c` is a letter or digit of any script (Unicode L* or N*).
fn alphanumeric(c: char) -> bool {
    c.is_alphanumeric()
}

/// A parsed decimal digit pattern.
#[derive(Debug, Clone)]
pub(super) struct DigitPattern {
    /// The zero of the digit family.
    pub zero: u32,
    /// Mandatory digits.
    pub mandatory: usize,
    /// Optional digits (`#`).
    pub optional: usize,
    /// Grouping separators: position counted from the right, in digits,
    /// and the separator.
    groups: Vec<(usize, char)>,
    /// If the separators are regular, the interval at which they repeat.
    regular: Option<(usize, char)>,
}

impl DigitPattern {
    /// Parses `s` as a decimal digit pattern; `None` if it is not one.
    pub(super) fn parse(s: &str) -> Option<DigitPattern> {
        let mut zero = None;
        let mut mandatory = 0;
        let mut optional = 0;
        let mut seen_mandatory = false;
        // Separators as (digits to their left so far, char).
        let mut seps: Vec<(usize, char)> = Vec::new();
        let mut digits = 0;
        let mut last_was_sep = true; // No separator at the start.
        for c in s.chars() {
            if c == '#' {
                if seen_mandatory {
                    return None;
                }
                optional += 1;
                digits += 1;
                last_was_sep = false;
            } else if let Some(z) = digit_zero(c) {
                if zero.is_some_and(|zz| zz != z) {
                    return None;
                }
                zero = Some(z);
                seen_mandatory = true;
                mandatory += 1;
                digits += 1;
                last_was_sep = false;
            } else if !alphanumeric(c) {
                if last_was_sep {
                    return None;
                }
                seps.push((digits, c));
                last_was_sep = true;
            } else {
                return None;
            }
        }
        if last_was_sep || zero.is_none() {
            return None;
        }
        let groups: Vec<(usize, char)> = seps.iter().map(|(at, c)| (digits - at, *c)).collect();
        // Separators repeat only if no more digits stand left of the
        // leftmost one than the interval.
        let regular = regular_grouping(&groups)
            .filter(|(interval, _)| seps.first().is_some_and(|(left, _)| left <= interval));
        Some(DigitPattern {
            zero: zero?,
            mandatory,
            optional,
            groups,
            regular,
        })
    }

    /// Formats the decimal digits `digits` (ASCII, no sign), padded to at
    /// least `min` digits.
    /// Parses `s` as the digit pattern of fractional seconds, which reads
    /// from the left: mandatory digits first, then optional `#`.
    pub(super) fn parse_fraction(s: &str) -> Option<DigitPattern> {
        let reversed: String = s.chars().rev().collect();
        let mut p = DigitPattern::parse(&reversed)?;
        // Separators now count from the left.
        p.regular = None;
        Some(p)
    }

    /// Formats fractional digits `digits` (ASCII), grouping from the left.
    pub(super) fn format_fraction(&self, digits: &str) -> String {
        let mut out = String::new();
        for (i, d) in digits.chars().enumerate() {
            if i > 0 {
                if let Some((_, c)) = self.groups.iter().find(|(at, _)| *at == i) {
                    out.push(*c);
                }
            }
            let v = d.to_digit(10).unwrap_or(0);
            out.push(char::from_u32(self.zero + v).unwrap_or(d));
        }
        out
    }

    pub(super) fn format(&self, digits: &str, min: usize) -> String {
        let min = min.max(self.mandatory);
        let mut ds: Vec<char> = digits.chars().collect();
        while ds.len() < min {
            ds.insert(0, '0');
        }
        let mut out: Vec<char> = Vec::new();
        let n = ds.len();
        for (i, d) in ds.iter().enumerate() {
            let from_right = n - i;
            if i > 0 {
                if let Some(c) = self.separator_at(from_right) {
                    out.push(c);
                }
            }
            let v = d.to_digit(10).unwrap_or(0);
            out.push(char::from_u32(self.zero + v).unwrap_or(*d));
        }
        out.into_iter().collect()
    }

    /// The separator before the digit that has `from_right` digits from
    /// it to the end, inclusive.
    fn separator_at(&self, from_right: usize) -> Option<char> {
        let pos = from_right;
        if let Some((interval, c)) = self.regular {
            return (pos % interval == 0).then_some(c);
        }
        self.groups
            .iter()
            .find(|(at, _)| *at == pos)
            .map(|(_, c)| *c)
    }
}

/// Separators repeat when they are one character at equal intervals from
/// the right, starting one interval from the end.
fn regular_grouping(groups: &[(usize, char)]) -> Option<(usize, char)> {
    let (first, c) = *groups.first()?;
    let mut positions: Vec<usize> = groups.iter().map(|(p, _)| *p).collect();
    positions.sort_unstable();
    let interval = positions[0];
    if interval == 0 || groups.iter().any(|(_, x)| *x != c) {
        return None;
    }
    let _ = first;
    positions
        .iter()
        .enumerate()
        .all(|(i, p)| *p == interval * (i + 1))
        .then_some((interval, c))
}

/// How a number is shown.
#[derive(Debug, Clone)]
pub(super) enum Numbering {
    Digits(DigitPattern),
    Alpha {
        upper: bool,
    },
    Roman {
        upper: bool,
    },
    Words(Case),
    /// A sequence of single-character symbols, such as `①`: ①, ②, ③...;
    /// ASCII digits where it has no symbol.
    Symbols(&'static Symbols),
    /// Letters of an alphabet, as `a`: a, b, ..., z, aa, ab...
    Letters(&'static [char]),
    /// Greek small letters, as `α`: α, β, ..., ρ, ς, σ, ..., ω, αα... by
    /// code point, or the 24 letters of the alphabet (no `ς`) when the
    /// language is Greek.
    GreekLower,
    /// Japanese kanji numerals, as `一`: 一, 二, ..., 十, 十一...
    Kanji,
}

/// The language numbers are spelled out in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WordLang {
    English,
    German,
    French,
    Italian,
    /// Greek: numbers are spelled as in English, and the letters that
    /// number are the 24 of the alphabet (decision
    /// `greek-numbering-final-sigma`).
    Greek,
}

impl WordLang {
    /// The language of a tag such as `fr-CA`, if Urdr spells numbers in it.
    pub(super) fn of(tag: &str) -> Option<WordLang> {
        let primary = tag.split(['-', '_']).next().unwrap_or("");
        match primary.to_ascii_lowercase().as_str() {
            "en" => Some(WordLang::English),
            "de" => Some(WordLang::German),
            "fr" => Some(WordLang::French),
            "it" => Some(WordLang::Italian),
            "el" | "ell" | "gre" | "grc" => Some(WordLang::Greek),
            _ => None,
        }
    }
}

/// A numbering sequence of single Unicode characters, such as circled
/// digits: runs of consecutive code points, each standing for a run of
/// consecutive numbers. Numbers no run covers are written in ASCII digits,
/// as the specification of `xsl:number` and `fn:format-integer` allows.
#[derive(Debug)]
pub(super) struct Symbols {
    /// `(first, last, char of first)`: `first..=last` are written with the
    /// code points from `char of first` on.
    runs: &'static [(u32, u32, char)],
}

impl Symbols {
    fn get(&self, n: u128) -> Option<char> {
        let n = u32::try_from(n).ok()?;
        self.runs
            .iter()
            .find(|(first, last, _)| (*first..=*last).contains(&n))
            .and_then(|(first, _, c)| char::from_u32(*c as u32 + (n - first)))
    }
}

/// The sequences a format token of their symbol for one selects. Zero is
/// included where Unicode has a matching symbol for it.
const SYMBOLS: &[(char, Symbols)] = &[
    // CIRCLED DIGIT ZERO, ONE to TWENTY, CIRCLED NUMBER TWENTY ONE to FIFTY.
    (
        '①',
        Symbols {
            runs: &[(0, 0, '⓪'), (1, 20, '①'), (21, 35, '㉑'), (36, 50, '㊱')],
        },
    ),
    (
        '⑴',
        Symbols {
            runs: &[(1, 20, '⑴')],
        },
    ),
    // DIGIT ZERO FULL STOP, DIGIT ONE FULL STOP to NUMBER TWENTY FULL STOP.
    (
        '⒈',
        Symbols {
            runs: &[(0, 0, '\u{1F100}'), (1, 20, '⒈')],
        },
    ),
    // DIGIT ZERO COMMA to DIGIT NINE COMMA.
    (
        '\u{1F102}',
        Symbols {
            runs: &[(0, 9, '\u{1F101}')],
        },
    ),
    // NEGATIVE CIRCLED DIGIT ZERO, the dingbat ones to ten, then NEGATIVE
    // CIRCLED NUMBER ELEVEN to TWENTY.
    (
        '❶',
        Symbols {
            runs: &[(0, 0, '⓿'), (1, 10, '❶'), (11, 20, '⓫')],
        },
    ),
    (
        '⓵',
        Symbols {
            runs: &[(1, 10, '⓵')],
        },
    ),
    (
        '➀',
        Symbols {
            runs: &[(0, 0, '\u{1F10B}'), (1, 10, '➀')],
        },
    ),
    (
        '➊',
        Symbols {
            runs: &[(0, 0, '\u{1F10C}'), (1, 10, '➊')],
        },
    ),
    (
        '㈠',
        Symbols {
            runs: &[(1, 10, '㈠')],
        },
    ),
    (
        '㊀',
        Symbols {
            runs: &[(1, 10, '㊀')],
        },
    ),
    // AEGEAN NUMBER ONE to TEN.
    (
        '\u{10107}',
        Symbols {
            runs: &[(1, 10, '\u{10107}')],
        },
    ),
    // COPTIC EPACT DIGIT ONE to NINE, then NUMBER TEN.
    (
        '\u{102E1}',
        Symbols {
            runs: &[(1, 10, '\u{102E1}')],
        },
    ),
    // RUMI DIGIT ONE to NINE, then NUMBER TEN.
    (
        '\u{10E60}',
        Symbols {
            runs: &[(1, 10, '\u{10E60}')],
        },
    ),
    // BRAHMI NUMBER ONE to TEN.
    (
        '\u{11052}',
        Symbols {
            runs: &[(1, 10, '\u{11052}')],
        },
    ),
    // SINHALA ARCHAIC DIGIT ONE to NINE, then NUMBER TEN.
    (
        '\u{111E1}',
        Symbols {
            runs: &[(1, 10, '\u{111E1}')],
        },
    ),
    // COUNTING ROD UNIT DIGIT ONE to NINE.
    (
        '\u{1D360}',
        Symbols {
            runs: &[(1, 9, '\u{1D360}')],
        },
    ),
    // MENDE KIKAKUI DIGIT ONE to NINE.
    (
        '\u{1E8C7}',
        Symbols {
            runs: &[(1, 9, '\u{1E8C7}')],
        },
    ),
];

const GREEK_UPPER: [char; 24] = [
    'Α', 'Β', 'Γ', 'Δ', 'Ε', 'Ζ', 'Η', 'Θ', 'Ι', 'Κ', 'Λ', 'Μ', 'Ν', 'Ξ', 'Ο', 'Π', 'Ρ', 'Σ', 'Τ',
    'Υ', 'Φ', 'Χ', 'Ψ', 'Ω',
];
const GREEK_LOWER: [char; 24] = [
    'α', 'β', 'γ', 'δ', 'ε', 'ζ', 'η', 'θ', 'ι', 'κ', 'λ', 'μ', 'ν', 'ξ', 'ο', 'π', 'ρ', 'σ', 'τ',
    'υ', 'φ', 'χ', 'ψ', 'ω',
];
/// The code points from α to ω, as other processors and the XSLT 3.0 test
/// suite number with `α`: the final sigma `ς`, a form of σ, is the 18th
/// of 25.
const GREEK_LOWER_RUN: [char; 25] = [
    'α', 'β', 'γ', 'δ', 'ε', 'ζ', 'η', 'θ', 'ι', 'κ', 'λ', 'μ', 'ν', 'ξ', 'ο', 'π', 'ρ', 'ς', 'σ',
    'τ', 'υ', 'φ', 'χ', 'ψ', 'ω',
];

fn letters_for(mut n: u128, letters: &[char]) -> String {
    let base = letters.len() as u128;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        // The remainder is below the alphabet's length.
        out.push(letters[(n % base) as usize]);
        n /= base;
    }
    out.iter().rev().collect()
}

/// Letter case for words and names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Case {
    Lower,
    Upper,
    Title,
}

impl Case {
    pub(super) fn apply(self, s: &str) -> String {
        match self {
            Case::Lower => s.to_lowercase(),
            Case::Upper => s.to_uppercase(),
            Case::Title => {
                let mut out = String::with_capacity(s.len());
                let mut start = true;
                for c in s.chars() {
                    if start {
                        out.extend(c.to_uppercase());
                    } else {
                        out.extend(c.to_lowercase());
                    }
                    start = c == ' ' || c == '-';
                }
                out
            }
        }
    }
}

impl Numbering {
    /// Reads a primary format token; `None` if it is not one of the
    /// recognized tokens.
    pub(super) fn parse(token: &str) -> Option<Numbering> {
        let mut chars = token.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && let Some((_, symbols)) = SYMBOLS.iter().find(|(one, _)| *one == c)
        {
            return Some(Numbering::Symbols(symbols));
        }
        Some(match token {
            "a" => Numbering::Alpha { upper: false },
            "A" => Numbering::Alpha { upper: true },
            "i" => Numbering::Roman { upper: false },
            "I" => Numbering::Roman { upper: true },
            "w" => Numbering::Words(Case::Lower),
            "W" => Numbering::Words(Case::Upper),
            "Ww" => Numbering::Words(Case::Title),
            "Α" => Numbering::Letters(&GREEK_UPPER),
            "α" => Numbering::GreekLower,
            "\u{4e00}" => Numbering::Kanji,
            _ => Numbering::Digits(DigitPattern::parse(token)?),
        })
    }

    /// The default numbering, `1`.
    pub(super) fn decimal() -> Numbering {
        Numbering::Digits(DigitPattern {
            zero: 0x30,
            mandatory: 1,
            optional: 0,
            groups: Vec::new(),
            regular: None,
        })
    }

    /// Formats `n` (non-negative), at least `min` digits (or characters,
    /// padded with spaces) wide. `ordinal` asks for an ordinal, with the
    /// variant written in parentheses after `o` (`-er` in `o(-er)`).
    /// Words are in the language `lang` names.
    pub(super) fn format(
        &self,
        n: u128,
        min: usize,
        ordinal: Option<&str>,
        lang: WordLang,
    ) -> String {
        let mut s = self.format_bare(n, min, ordinal, lang);
        if !matches!(self, Numbering::Digits(_)) {
            while s.chars().count() < min {
                s.push(' ');
            }
        }
        s
    }

    fn format_bare(&self, n: u128, min: usize, ordinal: Option<&str>, lang: WordLang) -> String {
        match self {
            Numbering::Digits(p) => {
                let s = p.format(&n.to_string(), min);
                if ordinal.is_some()
                    && p.zero == 0x30
                    && matches!(lang, WordLang::English | WordLang::Greek)
                {
                    format!("{s}{}", ordinal_suffix(n))
                } else {
                    s
                }
            }
            Numbering::Alpha { upper } => {
                if n == 0 {
                    return "0".into();
                }
                alpha(n, *upper)
            }
            Numbering::Roman { upper } => {
                if n == 0 || n >= 5000 {
                    return n.to_string();
                }
                let r = roman(n);
                if *upper { r.to_uppercase() } else { r }
            }
            Numbering::Words(case) => match lang {
                WordLang::German if n < 1_000_000_000_000_000 => {
                    case.apply(&german_words(n, ordinal))
                }
                WordLang::French => case.apply(&super::number_words::french(n, ordinal)),
                WordLang::Italian => case.apply(&super::number_words::italian(n, ordinal)),
                _ => case.apply(&words(n, ordinal.is_some())),
            },
            Numbering::Kanji => super::number_words::kanji(n).unwrap_or_else(|| n.to_string()),
            Numbering::Symbols(symbols) => symbols
                .get(n)
                .map_or_else(|| n.to_string(), |c| c.to_string()),
            Numbering::Letters(letters) => {
                if n == 0 {
                    return "0".into();
                }
                letters_for(n, letters)
            }
            // The sequence of `α` is implementation-defined (XSLT 3.0,
            // section 12.4): the run of code points unless the language
            // is Greek, which has the alphabet.
            Numbering::GreekLower => {
                if n == 0 {
                    return "0".into();
                }
                if lang == WordLang::Greek {
                    letters_for(n, &GREEK_LOWER)
                } else {
                    letters_for(n, &GREEK_LOWER_RUN)
                }
            }
        }
    }
}

/// `st`, `nd`, `rd` or `th`.
fn ordinal_suffix(n: u128) -> &'static str {
    match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    }
}

fn alpha(mut n: u128, upper: bool) -> String {
    let base = if upper { b'A' } else { b'a' };
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        // n % 26 < 26 fits in a byte.
        out.push(base + (n % 26) as u8);
        n /= 26;
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_default()
}

fn roman(mut n: u128) -> String {
    const TABLE: &[(u128, &str)] = &[
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for (v, s) in TABLE {
        while n >= *v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];
const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];
const SCALES: [(u128, &str); 6] = [
    (1_000_000_000_000_000_000, "quintillion"),
    (1_000_000_000_000_000, "quadrillion"),
    (1_000_000_000_000, "trillion"),
    (1_000_000_000, "billion"),
    (1_000_000, "million"),
    (1_000, "thousand"),
];

/// English words for `n`, lower case: "one hundred and twenty-three".
pub(super) fn words(n: u128, ordinal: bool) -> String {
    let w = cardinal(n);
    if ordinal { ordinalize(&w) } else { w }
}

fn cardinal(n: u128) -> String {
    if n < 20 {
        return ONES[n as usize].into();
    }
    if n < 100 {
        let t = TENS[(n / 10) as usize];
        return if n % 10 == 0 {
            t.into()
        } else {
            format!("{t}-{}", ONES[(n % 10) as usize])
        };
    }
    if n < 1000 {
        let h = format!("{} hundred", ONES[(n / 100) as usize]);
        return if n % 100 == 0 {
            h
        } else {
            format!("{h} and {}", cardinal(n % 100))
        };
    }
    for (scale, name) in SCALES {
        if n >= scale {
            let head = format!("{} {name}", cardinal(n / scale));
            let rest = n % scale;
            return if rest == 0 {
                head
            } else if rest < 100 {
                format!("{head} and {}", cardinal(rest))
            } else {
                format!("{head} {}", cardinal(rest))
            };
        }
    }
    n.to_string()
}

const DE_ONES: [&str; 20] = [
    "null",
    "eins",
    "zwei",
    "drei",
    "vier",
    "fünf",
    "sechs",
    "sieben",
    "acht",
    "neun",
    "zehn",
    "elf",
    "zwölf",
    "dreizehn",
    "vierzehn",
    "fünfzehn",
    "sechzehn",
    "siebzehn",
    "achtzehn",
    "neunzehn",
];
const DE_TENS: [&str; 10] = [
    "", "", "zwanzig", "dreißig", "vierzig", "fünfzig", "sechzig", "siebzig", "achtzig", "neunzig",
];

/// German words for `n` below a million, written as one word
/// ("einhundertdreiundzwanzig"); `compound` drops the final `s` of `eins`
/// where another word follows.
fn german_cardinal(n: u128, compound: bool) -> String {
    let n = n as usize; // n < 1_000_000.
    if n == 1 && compound {
        return "ein".into();
    }
    if n < 20 {
        return DE_ONES[n].into();
    }
    if n < 100 {
        let t = DE_TENS[n / 10];
        return match n % 10 {
            0 => t.into(),
            1 => format!("einund{t}"),
            u => format!("{}und{t}", DE_ONES[u]),
        };
    }
    let (unit, name) = if n < 1000 {
        (100, "hundert")
    } else {
        (1000, "tausend")
    };
    let head = format!("{}{name}", german_cardinal((n / unit) as u128, true));
    match n % unit {
        0 => head,
        rest => format!("{head}{}", german_cardinal(rest as u128, compound)),
    }
}

/// German words for `n`, lower case; ordinals end in `e` unless the
/// variant gives another ending (`-er` gives "erster").
fn german_words(n: u128, ordinal: Option<&str>) -> String {
    // Millions and milliards are separate words: "zwei Millionen
    // einhundertvierunddreißigtausend...".
    if n >= 1_000_000 {
        let head = german_millions(n / 1_000_000);
        return match (n % 1_000_000, ordinal) {
            (0, None) => head,
            (0, Some(variant)) => {
                let ending = variant
                    .strip_prefix('-')
                    .filter(|e| !e.is_empty())
                    .unwrap_or("e");
                let stem = head.replace(' ', "").to_lowercase();
                let stem = stem.strip_suffix("en").unwrap_or(&stem);
                format!("{stem}st{ending}")
            }
            (rest, _) => format!("{head} {}", german_words(rest, ordinal)),
        };
    }
    let Some(variant) = ordinal else {
        return german_cardinal(n, false);
    };
    let ending = variant
        .strip_prefix('-')
        .filter(|e| !e.is_empty())
        .unwrap_or("e");
    let small = n % 100;
    let stem = if n == 0 || small == 0 || small >= 20 {
        format!("{}st", german_cardinal(n, false))
    } else {
        let head = if n >= 100 {
            german_cardinal(n - small, true)
        } else {
            String::new()
        };
        let tail = match small {
            1 => "erst".to_owned(),
            3 => "dritt".to_owned(),
            7 => "siebt".to_owned(),
            8 => "acht".to_owned(),
            s => format!("{}t", DE_ONES[s as usize]),
        };
        format!("{head}{tail}")
    };
    format!("{stem}{ending}")
}

/// `m` millions in German words: "eine Million", "zwei Millionen",
/// "eine Milliarde drei Millionen". `m` is below 10^9.
fn german_millions(m: u128) -> String {
    let millions = match m % 1000 {
        0 => String::new(),
        1 => "eine Million".to_owned(),
        k => format!("{} Millionen", german_cardinal(k, false)),
    };
    let milliards = match m / 1000 {
        0 => String::new(),
        1 => "eine Milliarde".to_owned(),
        k => format!("{} Milliarden", german_cardinal(k, false)),
    };
    match (milliards.is_empty(), millions.is_empty()) {
        (true, _) => millions,
        (false, true) => milliards,
        (false, false) => format!("{milliards} {millions}"),
    }
}

/// Turns the last word of an English cardinal into its ordinal.
fn ordinalize(w: &str) -> String {
    let split = w.rfind([' ', '-']).map_or(0, |i| i + 1);
    let (head, last) = w.split_at(split);
    let last = match last {
        "one" => "first".to_owned(),
        "two" => "second".to_owned(),
        "three" => "third".to_owned(),
        "five" => "fifth".to_owned(),
        "eight" => "eighth".to_owned(),
        "nine" => "ninth".to_owned(),
        "twelve" => "twelfth".to_owned(),
        l if l.ends_with('y') => format!("{}ieth", &l[..l.len() - 1]),
        l => format!("{l}th"),
    };
    format!("{head}{last}")
}

/// `fn:format-integer($value, $picture, $lang)`.
///
/// # Errors
/// `FODF1310` for an invalid picture.
pub(super) fn format_integer(
    value: &num_bigint::BigInt,
    picture: &str,
    lang: WordLang,
) -> XdmResult<String> {
    let bad = || XdmError::new("FODF1310", format!("invalid picture string {picture:?}"));
    let (token, modifier) = match picture.rfind(';') {
        Some(i) => (&picture[..i], &picture[i + 1..]),
        None => (picture, ""),
    };
    if token.is_empty() {
        return Err(bad());
    }
    let ordinal = parse_second_modifier(modifier).ok_or_else(bad)?;
    let numbering = if token.chars().any(|c| digit_zero(c).is_some()) {
        Numbering::Digits(DigitPattern::parse(token).ok_or_else(bad)?)
    } else {
        Numbering::parse(token).unwrap_or_else(Numbering::decimal)
    };
    let negative = value.sign() == num_bigint::Sign::Minus;
    let magnitude = value.magnitude();
    let text = match (u128::try_from(magnitude), &numbering) {
        (Ok(n), _) => numbering.format(n, 0, ordinal.as_deref(), lang),
        (Err(_), Numbering::Digits(p)) => p.format(&magnitude.to_string(), 0),
        (Err(_), _) => magnitude.to_string(),
    };
    Ok(if negative { format!("-{text}") } else { text })
}

/// Reads a second modifier: `o` or `c`, an optional variant in
/// parentheses, then an optional `a` or `t`. Returns the ordinal variant
/// (empty for plain `o`) or `None` inside for a cardinal; `None` outside
/// for a modifier that is not valid.
pub(super) fn parse_second_modifier(m: &str) -> Option<Option<String>> {
    let mut rest = m;
    let mut ordinal = None;
    if let Some(r) = rest.strip_prefix('o') {
        ordinal = Some(String::new());
        rest = r;
    } else if let Some(r) = rest.strip_prefix('c') {
        rest = r;
    }
    if let Some(r) = rest.strip_prefix('(') {
        let close = r.find(')')?;
        if let Some(o) = ordinal.as_mut() {
            *o = r[..close].to_owned();
        }
        rest = &r[close + 1..];
    }
    let rest = rest.strip_prefix(['a', 't']).unwrap_or(rest);
    rest.is_empty().then_some(ordinal)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fi(n: i64, p: &str) -> String {
        format_integer(&num_bigint::BigInt::from(n), p, WordLang::English)
            .unwrap_or_else(|e| e.code().to_string())
    }

    #[test]
    fn digit_patterns() {
        assert_eq!(fi(7, "001"), "007");
        assert_eq!(fi(1234567, "#,##0"), "1,234,567");
        assert_eq!(fi(1234567, "#,##,##0"), "12,34,567");
        assert_eq!(fi(12, "١"), "١٢");
        assert_eq!(fi(-5, "01"), "-05");
        assert_eq!(fi(5, "0,,0"), "FODF1310");
    }

    #[test]
    fn words_letters_and_numerals() {
        assert_eq!(fi(123, "w"), "one hundred and twenty-three");
        assert_eq!(fi(21, "Ww;o"), "Twenty-First");
        assert_eq!(fi(1999, "I"), "MCMXCIX");
        assert_eq!(fi(28, "a"), "ab");
        assert_eq!(fi(3, "1;o"), "3rd");
        assert_eq!(fi(12, "W;o"), "TWELFTH");
        assert_eq!(fi(3, "①"), "③");
        assert_eq!(fi(0, "①"), "⓪");
        assert_eq!(fi(21, "①"), "㉑");
        assert_eq!(fi(50, "①"), "㊿");
        assert_eq!(fi(51, "①"), "51");
        assert_eq!(fi(0, "❶"), "⓿");
        assert_eq!(fi(11, "❶"), "⓫");
        assert_eq!(fi(0, "⑴"), "0");
        assert_eq!(fi(10, "\u{1D360}"), "10");
        assert_eq!(fi(9, "\u{1D360}"), "\u{1D368}");
        // Decision `greek-numbering-final-sigma`: the final sigma counts,
        // unless the language is Greek.
        assert_eq!(fi(18, "α"), "ς");
        assert_eq!(fi(25, "α"), "ω");
        assert_eq!(fi(26, "α"), "αα");
        let el = |n: i64| {
            format_integer(&num_bigint::BigInt::from(n), "α", WordLang::Greek).unwrap_or_default()
        };
        assert_eq!(el(18), "σ");
        assert_eq!(el(25), "αα");
        assert_eq!(fi(25, "Α"), "ΑΑ");
    }

    #[test]
    fn german_words() {
        let de = |n: i64, p: &str| {
            format_integer(&num_bigint::BigInt::from(n), p, WordLang::German).unwrap_or_default()
        };
        assert_eq!(de(1, "Ww;o(-er)"), "Erster");
        assert_eq!(de(21, "w"), "einundzwanzig");
        assert_eq!(de(101, "w"), "einhunderteins");
        assert_eq!(de(1234, "w"), "eintausendzweihundertvierunddreißig");
        assert_eq!(de(3, "w;o"), "dritte");
        assert_eq!(de(20, "w;o"), "zwanzigste");
        assert_eq!(de(107, "w;o"), "einhundertsiebte");
        assert_eq!(
            de(2_134_816, "Ww"),
            "Zwei Millionen Einhundertvierunddreißigtausendachthundertsechzehn"
        );
        assert_eq!(de(1_000_005, "w"), "eine million fünf");
        assert_eq!(de(3_001_000_000, "w"), "drei milliarden eine million");
        assert_eq!(
            de(2_134_816, "w;o(-er)"),
            "zwei millionen einhundertvierunddreißigtausendachthundertsechzehnter"
        );
        assert_eq!(de(2_000_000, "w;o"), "zweimillionste");
    }
}
