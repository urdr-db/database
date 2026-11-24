//! Printing XQuery Full Text selections and match options.

use super::{Printer, level};
use crate::ast::*;

impl Printer {
    pub(super) fn ft_selection(&mut self, s: &FtSelection) {
        match &s.kind {
            FtSelectionKind::Words {
                value,
                anyall,
                times,
            } => {
                match value {
                    FtWordsValue::Literal(l) => self.string_lit(l),
                    FtWordsValue::Expr(e) => {
                        self.w("{ ");
                        self.expr(e);
                        self.w(" }");
                    }
                }
                self.w(match anyall {
                    FtAnyAll::Any => "",
                    FtAnyAll::AnyWord => " any word",
                    FtAnyAll::All => " all",
                    FtAnyAll::AllWords => " all words",
                    FtAnyAll::Phrase => " phrase",
                });
                if let Some(r) = times {
                    self.w(" occurs ");
                    self.ft_range(r);
                    self.w(" times");
                }
            }
            FtSelectionKind::Or(ops) => self.ft_ops(ops, " ftor "),
            FtSelectionKind::And(ops) => self.ft_ops(ops, " ftand "),
            FtSelectionKind::MildNot(a, b) => {
                self.ft_operand(a, true);
                self.w(" not in ");
                self.ft_operand(b, false);
            }
            FtSelectionKind::Not(a) => {
                self.w("ftnot ");
                self.ft_operand(a, false);
            }
            FtSelectionKind::WithOptions {
                selection,
                options,
                weight,
            } => {
                self.ft_operand(selection, false);
                self.ft_options(options);
                if let Some(w) = weight {
                    self.w(" weight { ");
                    self.expr(w);
                    self.w(" }");
                }
            }
            FtSelectionKind::Filtered { selection, filters } => {
                // Filters apply to a whole `FTOr`, so a filtered selection
                // that is itself filtered needs no parentheses.
                match selection.kind {
                    FtSelectionKind::Filtered { .. } => {
                        self.w("(");
                        self.ft_selection(selection);
                        self.w(")");
                    }
                    _ => self.ft_selection(selection),
                }
                for f in filters {
                    self.w(" ");
                    self.ft_filter(f);
                }
            }
            FtSelectionKind::Extension { pragmas, selection } => {
                self.pragmas(pragmas);
                self.w(" { ");
                if let Some(s) = selection {
                    self.ft_selection(s);
                }
                self.w(" }");
            }
        }
    }

    fn ft_ops(&mut self, ops: &[FtSelection], sep: &str) {
        for (i, o) in ops.iter().enumerate() {
            if i > 0 {
                self.w(sep);
            }
            self.ft_operand(o, false);
        }
    }

    /// An operand of a full-text operator: parenthesized unless it is a
    /// primary (words, a parenthesized selection or an extension). The
    /// left operand of `not in` may itself be a `not in`.
    fn ft_operand(&mut self, s: &FtSelection, mild_not_lhs: bool) {
        let primary = matches!(
            s.kind,
            FtSelectionKind::Words { .. } | FtSelectionKind::Extension { .. }
        ) || (mild_not_lhs && matches!(s.kind, FtSelectionKind::MildNot(..)));
        if primary {
            self.ft_selection(s);
        } else {
            self.w("(");
            self.ft_selection(s);
            self.w(")");
        }
    }

    fn ft_range(&mut self, r: &FtRange) {
        match r {
            FtRange::Exactly(e) => {
                self.w("exactly ");
                self.operand(e, level::ADDITIVE);
            }
            FtRange::AtLeast(e) => {
                self.w("at least ");
                self.operand(e, level::ADDITIVE);
            }
            FtRange::AtMost(e) => {
                self.w("at most ");
                self.operand(e, level::ADDITIVE);
            }
            FtRange::FromTo(a, b) => {
                self.w("from ");
                self.operand(a, level::ADDITIVE);
                self.w(" to ");
                self.operand(b, level::ADDITIVE);
            }
        }
    }

    fn ft_literal_range(&mut self, r: FtLiteralRange) {
        let text = match r {
            FtLiteralRange::Exactly(n) => format!("exactly {n}"),
            FtLiteralRange::AtLeast(n) => format!("at least {n}"),
            FtLiteralRange::AtMost(n) => format!("at most {n}"),
            FtLiteralRange::FromTo(a, b) => format!("from {a} to {b}"),
        };
        self.w(&text);
    }

    fn ft_unit(&mut self, u: FtUnit) {
        self.w(match u {
            FtUnit::Words => " words",
            FtUnit::Sentences => " sentences",
            FtUnit::Paragraphs => " paragraphs",
        });
    }

    fn ft_filter(&mut self, f: &FtPosFilter) {
        match f {
            FtPosFilter::Ordered => self.w("ordered"),
            FtPosFilter::Window(e, u) => {
                self.w("window ");
                self.operand(e, level::ADDITIVE);
                self.ft_unit(*u);
            }
            FtPosFilter::Distance(r, u) => {
                self.w("distance ");
                self.ft_range(r);
                self.ft_unit(*u);
            }
            FtPosFilter::Scope(same, unit) => {
                self.w(if *same { "same " } else { "different " });
                self.w(match unit {
                    FtBigUnit::Sentence => "sentence",
                    FtBigUnit::Paragraph => "paragraph",
                });
            }
            FtPosFilter::Content(c) => self.w(match c {
                FtContent::AtStart => "at start",
                FtContent::AtEnd => "at end",
                FtContent::EntireContent => "entire content",
            }),
        }
    }

    pub(super) fn ft_options(&mut self, options: &[FtMatchOption]) {
        for o in options {
            self.w(" using ");
            match o {
                FtMatchOption::Language(l) => {
                    self.w("language ");
                    self.string_lit(l);
                }
                FtMatchOption::Wildcards(on) => {
                    self.w(if *on { "wildcards" } else { "no wildcards" });
                }
                FtMatchOption::Stemming(on) => {
                    self.w(if *on { "stemming" } else { "no stemming" });
                }
                FtMatchOption::Case(c) => self.w(match c {
                    FtCase::Insensitive => "case insensitive",
                    FtCase::Sensitive => "case sensitive",
                    FtCase::Lowercase => "lowercase",
                    FtCase::Uppercase => "uppercase",
                }),
                FtMatchOption::Diacritics(sensitive) => self.w(if *sensitive {
                    "diacritics sensitive"
                } else {
                    "diacritics insensitive"
                }),
                FtMatchOption::Thesaurus(FtThesaurusOption::None) => self.w("no thesaurus"),
                FtMatchOption::Thesaurus(FtThesaurusOption::Thesauri { default, ids }) => {
                    self.w("thesaurus (");
                    if *default {
                        self.w("default");
                    }
                    for (i, id) in ids.iter().enumerate() {
                        if i > 0 || *default {
                            self.w(", ");
                        }
                        self.w("at ");
                        self.string_lit(&id.uri);
                        if let Some(r) = &id.relationship {
                            self.w(" relationship ");
                            self.string_lit(r);
                        }
                        if let Some(l) = id.levels {
                            self.w(" ");
                            self.ft_literal_range(l);
                            self.w(" levels");
                        }
                    }
                    self.w(")");
                }
                FtMatchOption::StopWords(FtStopWordOption::None) => self.w("no stop words"),
                FtMatchOption::StopWords(FtStopWordOption::StopWords { base, changes }) => {
                    self.w("stop words ");
                    match base {
                        None => self.w("default"),
                        Some(l) => self.ft_stop_list(l),
                    }
                    for (union, l) in changes {
                        self.w(if *union { " union " } else { " except " });
                        self.ft_stop_list(l);
                    }
                }
                FtMatchOption::Extension { name, value } => {
                    self.w("option ");
                    self.name(name);
                    self.w(" ");
                    self.string_lit(value);
                }
            }
        }
    }

    fn ft_stop_list(&mut self, l: &FtStopWords) {
        match l {
            FtStopWords::At(uri, _) => {
                self.w("at ");
                self.string_lit(uri);
            }
            FtStopWords::List(words) => {
                self.w("(");
                for (i, w) in words.iter().enumerate() {
                    if i > 0 {
                        self.w(", ");
                    }
                    self.string_lit(w);
                }
                self.w(")");
            }
        }
    }
}
