//! Numbers spelled out in French and Italian, and written in Japanese
//! kanji numerals, for `fn:format-integer` and the date pictures.

/// French words for `n`, lower case: "quatre-vingt-dix-sept". An ordinal
/// takes `variant` (`-e` or `-ère` makes "première").
pub(super) fn french(n: u128, ordinal: Option<&str>) -> String {
    let cardinal = french_cardinal(n);
    let Some(variant) = ordinal else {
        return cardinal;
    };
    if n == 1 {
        let feminine = matches!(variant, "-e" | "-ère" | "-re" | "e" | "ère");
        return if feminine { "première" } else { "premier" }.into();
    }
    let split = cardinal.rfind([' ', '-']).map_or(0, |i| i + 1);
    let (head, last) = cardinal.split_at(split);
    let stem = match last {
        "cinq" => "cinqu".to_owned(),
        "neuf" => "neuv".to_owned(),
        // "quatre-vingts", "deux cents": the plural s goes.
        l if l.ends_with("ts") => l[..l.len() - 1].to_owned(),
        l => l.strip_suffix('e').unwrap_or(l).to_owned(),
    };
    format!("{head}{stem}ième")
}

const FR_ONES: [&str; 17] = [
    "zéro", "un", "deux", "trois", "quatre", "cinq", "six", "sept", "huit", "neuf", "dix", "onze",
    "douze", "treize", "quatorze", "quinze", "seize",
];
const FR_TENS: [&str; 7] = [
    "",
    "dix",
    "vingt",
    "trente",
    "quarante",
    "cinquante",
    "soixante",
];

/// Below 100, as the traditional spelling writes it: "soixante et onze",
/// "quatre-vingts", "quatre-vingt-un".
fn french_below_100(n: u128) -> String {
    if n <= 16 {
        return FR_ONES[n as usize].into();
    }
    if n < 20 {
        return format!("dix-{}", FR_ONES[(n - 10) as usize]);
    }
    // 70 to 79 count on from 60, 90 to 99 from 80.
    let (tens, units) = match n {
        70..=79 => (60, n - 60),
        80..=99 => (80, n - 80),
        _ => (n / 10 * 10, n % 10),
    };
    let tens_word = if tens == 80 {
        if units == 0 {
            "quatre-vingts"
        } else {
            "quatre-vingt"
        }
        .to_owned()
    } else {
        FR_TENS[(tens / 10) as usize].to_owned()
    };
    match units {
        0 => tens_word,
        1 | 11 if tens != 80 => format!("{tens_word} et {}", french_below_100(units)),
        u => format!("{tens_word}-{}", french_below_100(u)),
    }
}

fn french_below_1000(n: u128, last: bool) -> String {
    let (h, rest) = (n / 100, n % 100);
    let hundreds = match h {
        0 => String::new(),
        1 => "cent".into(),
        // "deux cents", but "deux cent un" and "deux cent mille".
        h if rest == 0 && last => format!("{} cents", FR_ONES[h as usize]),
        h => format!("{} cent", FR_ONES[h as usize]),
    };
    match (hundreds.is_empty(), rest) {
        (true, r) => french_below_100(r),
        (false, 0) => hundreds,
        (false, r) => format!("{hundreds} {}", french_below_100(r)),
    }
}

fn french_cardinal(n: u128) -> String {
    if n < 1000 {
        return french_below_1000(n, true);
    }
    const SCALES: [(u128, &str, &str); 4] = [
        (1_000_000_000_000, "billion", "billions"),
        (1_000_000_000, "milliard", "milliards"),
        (1_000_000, "million", "millions"),
        (1_000, "mille", "mille"),
    ];
    let mut parts = Vec::new();
    let mut rest = n;
    for (scale, one, many) in SCALES {
        let count = rest / scale;
        rest %= scale;
        if count == 0 {
            continue;
        }
        match (count, scale) {
            // "mille", not "un mille".
            (1, 1_000) => parts.push("mille".to_owned()),
            (1, _) => parts.push(format!("un {one}")),
            (c, 1_000) => parts.push(format!("{} mille", french_below_1000(c, false))),
            (c, _) => parts.push(format!("{} {many}", french_cardinal(c))),
        }
    }
    if rest > 0 {
        parts.push(french_below_1000(rest, true));
    }
    parts.join(" ")
}

/// Italian words for `n`, lower case and in one word below a million:
/// "ventitré", "centoquattro". An ordinal ends in `-o` unless `variant`
/// asks for another ending (`-a`, `-i`, `-e`).
pub(super) fn italian(n: u128, ordinal: Option<&str>) -> String {
    let Some(variant) = ordinal else {
        return italian_cardinal(n);
    };
    // The variant is an ending (`-a`) or a CLDR rule set name
    // (`%spellout-ordinal-feminine`).
    let ending = if let Some(rule) = variant.strip_prefix('%') {
        match (rule.contains("feminine"), rule.contains("plural")) {
            (true, true) => 'e',
            (true, false) => 'a',
            (false, true) => 'i',
            (false, false) => 'o',
        }
    } else {
        variant
            .trim_start_matches('-')
            .chars()
            .next()
            .filter(|c| matches!(c, 'o' | 'a' | 'i' | 'e'))
            .unwrap_or('o')
    };
    let masculine = if (1..=10).contains(&n) {
        IT_ORDINALS[(n - 1) as usize].to_owned()
    } else {
        // The cardinal without its final vowel, then -esimo; "tré" and
        // "sei" keep theirs: ventitreesimo, ventiseiesimo.
        let c = italian_cardinal(n);
        let stem = if let Some(s) = c.strip_suffix('é') {
            format!("{s}e")
        } else if c.ends_with("sei") {
            c
        } else {
            let mut s = c;
            s.pop();
            s
        };
        format!("{stem}esimo")
    };
    let mut out = masculine;
    out.pop();
    out.push(ending);
    out
}

const IT_ORDINALS: [&str; 10] = [
    "primo", "secondo", "terzo", "quarto", "quinto", "sesto", "settimo", "ottavo", "nono", "decimo",
];
const IT_ONES: [&str; 20] = [
    "zero",
    "uno",
    "due",
    "tre",
    "quattro",
    "cinque",
    "sei",
    "sette",
    "otto",
    "nove",
    "dieci",
    "undici",
    "dodici",
    "tredici",
    "quattordici",
    "quindici",
    "sedici",
    "diciassette",
    "diciotto",
    "diciannove",
];
const IT_TENS: [&str; 10] = [
    "",
    "",
    "venti",
    "trenta",
    "quaranta",
    "cinquanta",
    "sessanta",
    "settanta",
    "ottanta",
    "novanta",
];

fn italian_below_1000(n: u128) -> String {
    let (h, rest) = (n / 100, n % 100);
    let hundreds = match h {
        0 => String::new(),
        1 => "cento".into(),
        h => format!("{}cento", IT_ONES[h as usize]),
    };
    let rest = if rest < 20 {
        if rest == 0 && h > 0 {
            String::new()
        } else {
            IT_ONES[rest as usize].into()
        }
    } else {
        let tens = IT_TENS[(rest / 10) as usize];
        match rest % 10 {
            0 => tens.into(),
            // "ventuno", "ventotto": the tens lose their vowel.
            u @ (1 | 8) => format!("{}{}", &tens[..tens.len() - 1], IT_ONES[u as usize]),
            3 => format!("{tens}tré"),
            u => format!("{tens}{}", IT_ONES[u as usize]),
        }
    };
    if h > 0 && rest.is_empty() {
        hundreds
    } else {
        format!("{hundreds}{rest}")
    }
}

fn italian_cardinal(n: u128) -> String {
    if n < 1000 {
        return italian_below_1000(n);
    }
    const SCALES: [(u128, &str, &str); 3] = [
        (1_000_000_000, "un miliardo", "miliardi"),
        (1_000_000, "un milione", "milioni"),
        (1_000, "mille", "mila"),
    ];
    let mut out = String::new();
    let mut rest = n;
    for (scale, one, many) in SCALES {
        let count = rest / scale;
        rest %= scale;
        if count == 0 {
            continue;
        }
        if !out.is_empty() && scale > 1_000 {
            out.push(' ');
        }
        if count == 1 {
            out.push_str(one);
        } else if scale == 1_000 {
            out.push_str(&italian_cardinal(count));
            out.push_str(many);
        } else {
            out.push_str(&italian_cardinal(count));
            out.push(' ');
            out.push_str(many);
        }
    }
    if rest > 0 {
        if n >= 1_000_000 {
            out.push(' ');
        }
        out.push_str(&italian_below_1000(rest));
    }
    out
}

const KANJI_DIGITS: [char; 10] = ['〇', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

/// `n` in Japanese kanji numerals: 二千二十五. A one before 十, 百 and 千
/// is left out, but not before 万 and the larger units (一万). `None`
/// from 10^16 up, where the units run out.
pub(super) fn kanji(n: u128) -> Option<String> {
    if n == 0 {
        return Some("〇".into());
    }
    if n >= 10_000_000_000_000_000 {
        return None;
    }
    let mut out = String::new();
    for (scale, unit) in [
        (1_000_000_000_000u128, Some('兆')),
        (100_000_000, Some('億')),
        (10_000, Some('万')),
        (1, None),
    ] {
        let group = n / scale % 10_000;
        if group == 0 {
            continue;
        }
        for (place, mark) in [(1000, '千'), (100, '百'), (10, '十')] {
            let d = group / place % 10;
            if d > 1 {
                out.push(KANJI_DIGITS[d as usize]);
            }
            if d > 0 {
                out.push(mark);
            }
        }
        let ones = group % 10;
        if ones > 0 {
            out.push(KANJI_DIGITS[ones as usize]);
        }
        if let Some(unit) = unit {
            out.push(unit);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn french_numbers() {
        let cases = [
            (0, "zéro"),
            (17, "dix-sept"),
            (21, "vingt et un"),
            (71, "soixante et onze"),
            (72, "soixante-douze"),
            (80, "quatre-vingts"),
            (81, "quatre-vingt-un"),
            (91, "quatre-vingt-onze"),
            (200, "deux cents"),
            (201, "deux cent un"),
            (1000, "mille"),
            (2000, "deux mille"),
            (200_000, "deux cent mille"),
            (1_000_000, "un million"),
            (3_000_000, "trois millions"),
        ];
        for (n, w) in cases {
            assert_eq!(french(n, None), w, "{n}");
        }
        assert_eq!(french(1, Some("")), "premier");
        assert_eq!(french(1, Some("-e")), "première");
        assert_eq!(french(2, Some("")), "deuxième");
        assert_eq!(french(5, Some("")), "cinquième");
        assert_eq!(french(9, Some("")), "neuvième");
        assert_eq!(french(21, Some("")), "vingt et unième");
        assert_eq!(french(80, Some("")), "quatre-vingtième");
        assert_eq!(french(1000, Some("")), "millième");
    }

    #[test]
    fn italian_numbers() {
        let cases = [
            (1, "uno"),
            (21, "ventuno"),
            (23, "ventitré"),
            (28, "ventotto"),
            (100, "cento"),
            (104, "centoquattro"),
            (300, "trecento"),
            (1000, "mille"),
            (2025, "duemilaventicinque"),
            (1_000_000, "un milione"),
            (2_000_001, "due milioni uno"),
        ];
        for (n, w) in cases {
            assert_eq!(italian(n, None), w, "{n}");
        }
        assert_eq!(italian(5, Some("-o")), "quinto");
        assert_eq!(italian(5, Some("-a")), "quinta");
        assert_eq!(italian(11, Some("")), "undicesimo");
        assert_eq!(italian(23, Some("")), "ventitreesimo");
        assert_eq!(italian(26, Some("")), "ventiseiesimo");
        assert_eq!(italian(1000, Some("-a")), "millesima");
        assert_eq!(italian(2, Some("%spellout-ordinal-feminine")), "seconda");
        assert_eq!(italian(2, Some("%spellout-ordinal-masculine")), "secondo");
    }

    #[test]
    fn kanji_numerals() {
        assert_eq!(kanji(1).as_deref(), Some("一"));
        assert_eq!(kanji(10).as_deref(), Some("十"));
        assert_eq!(kanji(11).as_deref(), Some("十一"));
        assert_eq!(kanji(20).as_deref(), Some("二十"));
        assert_eq!(kanji(151).as_deref(), Some("百五十一"));
        assert_eq!(kanji(2025).as_deref(), Some("二千二十五"));
        assert_eq!(kanji(10_000).as_deref(), Some("一万"));
        assert_eq!(
            kanji(12_345_678).as_deref(),
            Some("千二百三十四万五千六百七十八")
        );
        assert_eq!(kanji(0).as_deref(), Some("〇"));
    }
}
