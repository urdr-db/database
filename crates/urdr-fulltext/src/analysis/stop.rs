//! Stop words: the most common words of each language, as written. The
//! analyzer brings them to search form, so accents and the spelling rules
//! do not matter here. Lists are short on purpose: a word that is also a
//! meaningful search term (Czech `byt`, "flat", folds like `být`) is left
//! out.

use super::Language;

const CZECH: &[&str] = &[
    "a", "aby", "ale", "ani", "ano", "asi", "až", "bez", "bude", "budou", "by", "byl", "byla",
    "byli", "bylo", "co", "či", "do", "ho", "i", "jak", "jako", "je", "jeho", "jej", "její",
    "jejich", "jen", "ještě", "ji", "jsem", "jsi", "jsme", "jsou", "jste", "k", "kde", "kdo",
    "kdy", "když", "ke", "která", "které", "kterou", "který", "kteří", "ku", "mezi", "mi", "mu",
    "na", "nad", "ne", "nebo", "není", "než", "o", "od", "on", "ona", "oni", "ono", "pak", "po",
    "pod", "podle", "pro", "proto", "protože", "před", "při", "s", "se", "si", "sice", "ta", "tak",
    "také", "takže", "tam", "tedy", "ten", "tento", "to", "tom", "tomu", "tu", "ty", "u", "už",
    "v", "ve", "však", "z", "za", "ze", "že",
];

const LATIN: &[&str] = &[
    "a", "ab", "ac", "ad", "an", "at", "atque", "aut", "autem", "cum", "de", "dum", "e", "ea",
    "eius", "enim", "eo", "est", "et", "etiam", "eum", "ex", "haec", "hic", "iam", "id", "igitur",
    "in", "inter", "is", "ita", "nam", "ne", "nec", "neque", "nisi", "non", "ob", "per", "post",
    "pro", "quae", "quam", "qui", "quia", "quibus", "quid", "quidem", "quo", "quod", "quoque",
    "sed", "si", "sic", "sine", "sub", "sunt", "tam", "tamen", "tunc", "ubi", "ut", "vel",
];

const ENGLISH: &[&str] = &[
    "a", "about", "after", "all", "also", "an", "and", "any", "are", "as", "at", "be", "been",
    "before", "being", "but", "by", "can", "could", "did", "do", "does", "for", "from", "had",
    "has", "have", "he", "her", "him", "his", "i", "if", "in", "into", "is", "it", "its", "may",
    "me", "more", "most", "my", "no", "not", "of", "on", "only", "or", "our", "out", "over", "she",
    "so", "such", "than", "that", "the", "their", "them", "then", "there", "these", "they", "this",
    "those", "to", "up", "us", "was", "we", "were", "what", "when", "which", "who", "will", "with",
    "would", "you", "your",
];

/// The stop words of `language`; none for [`Language::Other`].
pub(super) fn words(language: Language) -> &'static [&'static str] {
    match language {
        Language::Czech => CZECH,
        Language::Latin => LATIN,
        Language::English => ENGLISH,
        Language::Other => &[],
    }
}
