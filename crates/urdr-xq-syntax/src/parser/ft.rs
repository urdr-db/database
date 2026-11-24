//! Parsing XQuery and XPath Full Text 3.0 (FT-06): `contains text`, the
//! full-text selection after it and `declare ft-option`.
//!
//! None of the Full Text syntax is a valid expression without it, so it is
//! always on: `a contains text "b"` was a syntax error before.

use super::{K, Mode, PResult, Parser, syntax};
use crate::ast::*;
use crate::span::Span;

impl Parser<'_> {
    /// `FTContainsExpr ::= StringConcatExpr ("contains" "text" FTSelection
    /// FTIgnoreOption?)?`
    pub(super) fn ft_contains(&mut self) -> PResult<Expr> {
        let lhs = self.concat()?;
        let [a, b] = self.peek_op_n::<2>()?;
        if !(self.is_kw(a, "contains") && self.is_kw(b, "text")) {
            return Ok(lhs);
        }
        self.bump_in(Mode::Operator)?;
        self.bump_in(Mode::Operator)?;
        self.enter(a.span)?;
        let selection = self.ft_selection();
        self.leave();
        let selection = selection?;
        let ignore = if self.at_kw("without")? {
            self.bump_in(Mode::Operator)?;
            self.expect_kw("content")?;
            Some(Box::new(self.union()?))
        } else {
            None
        };
        let span = self.span_from(lhs.span);
        Ok(Expr::new(
            ExprKind::FtContains {
                expr: Box::new(lhs),
                selection: Box::new(selection),
                ignore,
            },
            span,
        ))
    }

    /// The next `n` tokens, all in operator mode.
    fn peek_op_n<const N: usize>(&mut self) -> PResult<[crate::token::Token; N]> {
        let pos = self.lx.position();
        let mut out = [crate::token::Token {
            kind: K::Eof,
            span: Span::default(),
        }; N];
        for slot in &mut out {
            match self.lx.next_token(Mode::Operator) {
                Ok(t) => *slot = t,
                Err(_) => break,
            }
        }
        self.lx.reset(pos);
        Ok(out)
    }

    /// Whether the next two tokens are the keywords `a` and `b`.
    fn at_kw2(&mut self, a: &str, b: &str) -> PResult<bool> {
        let [x, y] = self.peek_op_n::<2>()?;
        Ok(self.is_kw(x, a) && self.is_kw(y, b))
    }

    /// `FTSelection ::= FTOr FTPosFilter*`
    fn ft_selection(&mut self) -> PResult<FtSelection> {
        let start = self.peek()?.span;
        let selection = self.ft_or()?;
        let mut filters = Vec::new();
        while let Some(f) = self.ft_pos_filter()? {
            filters.push(f);
        }
        if filters.is_empty() {
            return Ok(selection);
        }
        Ok(FtSelection::new(
            FtSelectionKind::Filtered {
                selection: Box::new(selection),
                filters,
            },
            self.span_from(start),
        ))
    }

    /// A chain of operands joined by the keyword `kw`.
    fn ft_chain(
        &mut self,
        kw: &str,
        next: fn(&mut Self) -> PResult<FtSelection>,
        make: fn(Vec<FtSelection>) -> FtSelectionKind,
    ) -> PResult<FtSelection> {
        let start = self.peek()?.span;
        let first = next(self)?;
        if !self.at_kw(kw)? {
            return Ok(first);
        }
        let mut operands = vec![first];
        while self.eat_kw(kw)? {
            operands.push(next(self)?);
        }
        Ok(FtSelection::new(make(operands), self.span_from(start)))
    }

    /// `FTOr ::= FTAnd ( "ftor" FTAnd )*`
    fn ft_or(&mut self) -> PResult<FtSelection> {
        self.ft_chain("ftor", Self::ft_and, FtSelectionKind::Or)
    }

    /// `FTAnd ::= FTMildNot ( "ftand" FTMildNot )*`
    fn ft_and(&mut self) -> PResult<FtSelection> {
        self.ft_chain("ftand", Self::ft_mild_not, FtSelectionKind::And)
    }

    /// `FTMildNot ::= FTUnaryNot ( "not" "in" FTUnaryNot )*`
    fn ft_mild_not(&mut self) -> PResult<FtSelection> {
        let start = self.peek()?.span;
        let mut lhs = self.ft_unary_not()?;
        while self.at_kw2("not", "in")? {
            let t = self.bump_in(Mode::Operator)?;
            self.bump_in(Mode::Operator)?;
            self.enter(t.span)?;
            let rhs = self.ft_unary_not();
            self.leave();
            lhs = FtSelection::new(
                FtSelectionKind::MildNot(Box::new(lhs), Box::new(rhs?)),
                self.span_from(start),
            );
        }
        Ok(lhs)
    }

    /// `FTUnaryNot ::= ("ftnot")? FTPrimaryWithOptions`
    fn ft_unary_not(&mut self) -> PResult<FtSelection> {
        let t = self.peek()?;
        if self.is_kw(t, "ftnot") {
            self.bump()?;
            self.enter(t.span)?;
            let inner = self.ft_primary_with_options();
            self.leave();
            return Ok(FtSelection::new(
                FtSelectionKind::Not(Box::new(inner?)),
                self.span_from(t.span),
            ));
        }
        self.ft_primary_with_options()
    }

    /// `FTPrimaryWithOptions ::= FTPrimary FTMatchOptions? FTWeight?`
    fn ft_primary_with_options(&mut self) -> PResult<FtSelection> {
        let start = self.peek()?.span;
        let primary = self.ft_primary()?;
        let options = self.ft_match_options()?;
        let weight = if self.at_kw("weight")? {
            self.bump_in(Mode::Operator)?;
            self.expect_in(K::LBrace, Mode::Operator, "'{'")?;
            let e = self.expr()?;
            self.expect_rbrace()?;
            Some(Box::new(e))
        } else {
            None
        };
        if options.is_empty() && weight.is_none() {
            return Ok(primary);
        }
        Ok(FtSelection::new(
            FtSelectionKind::WithOptions {
                selection: Box::new(primary),
                options,
                weight,
            },
            self.span_from(start),
        ))
    }

    /// `FTPrimary ::= (FTWords FTTimes?) | ("(" FTSelection ")") |
    /// FTExtensionSelection`
    fn ft_primary(&mut self) -> PResult<FtSelection> {
        let t = self.peek()?;
        match t.kind {
            K::LParen => {
                self.bump()?;
                self.enter(t.span)?;
                let inner = self.ft_selection();
                self.leave();
                let inner = inner?;
                self.expect(K::RParen, "')'")?;
                Ok(inner)
            }
            K::PragmaOpen => {
                let pragmas = self.pragmas()?;
                self.expect_in(K::LBrace, Mode::Operator, "'{'")?;
                let selection = if self.peek()?.kind == K::RBrace {
                    None
                } else {
                    self.enter(t.span)?;
                    let s = self.ft_selection();
                    self.leave();
                    Some(Box::new(s?))
                };
                self.expect_rbrace()?;
                Ok(FtSelection::new(
                    FtSelectionKind::Extension { pragmas, selection },
                    self.span_from(t.span),
                ))
            }
            K::StringLiteral | K::LBrace => {
                let value = if t.kind == K::StringLiteral {
                    FtWordsValue::Literal(self.string_literal()?)
                } else {
                    self.bump()?;
                    let e = self.expr()?;
                    self.expect_rbrace()?;
                    FtWordsValue::Expr(Box::new(e))
                };
                let anyall = self.ft_anyall()?;
                let times = if self.at_kw("occurs")? {
                    self.bump_in(Mode::Operator)?;
                    let r = self.ft_range()?;
                    self.expect_kw("times")?;
                    Some(r)
                } else {
                    None
                };
                Ok(FtSelection::new(
                    FtSelectionKind::Words {
                        value,
                        anyall,
                        times,
                    },
                    self.span_from(t.span),
                ))
            }
            _ => Err(self.unexpected(t, "a full-text selection")),
        }
    }

    /// `FTAnyallOption ::= ("any" "word"?) | ("all" "words"?) | "phrase"`
    fn ft_anyall(&mut self) -> PResult<FtAnyAll> {
        Ok(if self.eat_kw("any")? {
            if self.eat_kw("word")? {
                FtAnyAll::AnyWord
            } else {
                FtAnyAll::Any
            }
        } else if self.eat_kw("all")? {
            if self.eat_kw("words")? {
                FtAnyAll::AllWords
            } else {
                FtAnyAll::All
            }
        } else if self.eat_kw("phrase")? {
            FtAnyAll::Phrase
        } else {
            FtAnyAll::Any
        })
    }

    /// `FTRange ::= ("exactly" AdditiveExpr) | ("at" "least" AdditiveExpr)
    /// | ("at" "most" AdditiveExpr) | ("from" AdditiveExpr "to"
    /// AdditiveExpr)`
    fn ft_range(&mut self) -> PResult<FtRange> {
        let t = self.bump_in(Mode::Operator)?;
        let kw = if t.kind == K::Name { self.text(t) } else { "" };
        Ok(match kw {
            "exactly" => FtRange::Exactly(Box::new(self.additive()?)),
            "at" => {
                if self.eat_kw("least")? {
                    FtRange::AtLeast(Box::new(self.additive()?))
                } else {
                    self.expect_kw("most")?;
                    FtRange::AtMost(Box::new(self.additive()?))
                }
            }
            "from" => {
                let from = self.additive()?;
                self.expect_kw("to")?;
                FtRange::FromTo(Box::new(from), Box::new(self.additive()?))
            }
            _ => return Err(self.unexpected(t, "'exactly', 'at least', 'at most' or 'from'")),
        })
    }

    /// `FTLiteralRange`: as [`Self::ft_range`] with integer literals.
    fn ft_literal_range(&mut self) -> PResult<FtLiteralRange> {
        let t = self.bump_in(Mode::Operator)?;
        let kw = if t.kind == K::Name { self.text(t) } else { "" };
        Ok(match kw {
            "exactly" => FtLiteralRange::Exactly(self.integer_literal()?),
            "at" => {
                if self.eat_kw("least")? {
                    FtLiteralRange::AtLeast(self.integer_literal()?)
                } else {
                    self.expect_kw("most")?;
                    FtLiteralRange::AtMost(self.integer_literal()?)
                }
            }
            "from" => {
                let from = self.integer_literal()?;
                self.expect_kw("to")?;
                FtLiteralRange::FromTo(from, self.integer_literal()?)
            }
            _ => return Err(self.unexpected(t, "'exactly', 'at least', 'at most' or 'from'")),
        })
    }

    /// An integer literal; values past `u64::MAX` saturate (a thesaurus
    /// has far fewer levels).
    fn integer_literal(&mut self) -> PResult<u64> {
        let t = self.expect_in(K::IntegerLiteral, Mode::Operand, "an integer literal")?;
        let text = self.text(t).replace('_', "");
        Ok(text.parse().unwrap_or(u64::MAX))
    }

    /// `FTPosFilter ::= FTOrder | FTWindow | FTDistance | FTScope |
    /// FTContent`, if one follows.
    fn ft_pos_filter(&mut self) -> PResult<Option<FtPosFilter>> {
        let [a, b] = self.peek_op_n::<2>()?;
        if a.kind != K::Name {
            return Ok(None);
        }
        let filter = match self.text(a) {
            "ordered" => {
                self.bump_in(Mode::Operator)?;
                FtPosFilter::Ordered
            }
            "window" => {
                self.bump_in(Mode::Operator)?;
                let n = self.additive()?;
                FtPosFilter::Window(Box::new(n), self.ft_unit()?)
            }
            "distance" => {
                self.bump_in(Mode::Operator)?;
                let r = self.ft_range()?;
                FtPosFilter::Distance(r, self.ft_unit()?)
            }
            same @ ("same" | "different")
                if self.is_kw(b, "sentence") || self.is_kw(b, "paragraph") =>
            {
                let same = same == "same";
                self.bump_in(Mode::Operator)?;
                let unit = self.bump_in(Mode::Operator)?;
                let unit = if self.text(unit) == "sentence" {
                    FtBigUnit::Sentence
                } else {
                    FtBigUnit::Paragraph
                };
                FtPosFilter::Scope(same, unit)
            }
            "at" if self.is_kw(b, "start") || self.is_kw(b, "end") => {
                self.bump_in(Mode::Operator)?;
                let w = self.bump_in(Mode::Operator)?;
                FtPosFilter::Content(if self.text(w) == "start" {
                    FtContent::AtStart
                } else {
                    FtContent::AtEnd
                })
            }
            "entire" if self.is_kw(b, "content") => {
                self.bump_in(Mode::Operator)?;
                self.bump_in(Mode::Operator)?;
                FtPosFilter::Content(FtContent::EntireContent)
            }
            _ => return Ok(None),
        };
        Ok(Some(filter))
    }

    /// `FTUnit ::= "words" | "sentences" | "paragraphs"`
    fn ft_unit(&mut self) -> PResult<FtUnit> {
        Ok(match self.one_of(&["words", "sentences", "paragraphs"])? {
            "words" => FtUnit::Words,
            "sentences" => FtUnit::Sentences,
            _ => FtUnit::Paragraphs,
        })
    }

    /// `FTMatchOptions ::= ("using" FTMatchOption)+`, or nothing.
    fn ft_match_options(&mut self) -> PResult<Vec<FtMatchOption>> {
        let mut options = Vec::new();
        while self.eat_kw("using")? {
            options.push(self.ft_match_option()?);
        }
        Ok(options)
    }

    /// `FTMatchOptions` that must be there, as in `declare ft-option`.
    pub(super) fn ft_match_options_required(&mut self) -> PResult<Vec<FtMatchOption>> {
        if !self.at_kw("using")? {
            let t = self.peek_op()?;
            return Err(self.unexpected(t, "'using'"));
        }
        self.ft_match_options()
    }

    /// One `FTMatchOption`, after `using`.
    fn ft_match_option(&mut self) -> PResult<FtMatchOption> {
        let t = self.bump_in(Mode::Operator)?;
        let kw = if t.kind == K::Name { self.text(t) } else { "" };
        Ok(match kw {
            "language" => FtMatchOption::Language(self.string_literal()?),
            "wildcards" => FtMatchOption::Wildcards(true),
            "stemming" => FtMatchOption::Stemming(true),
            "lowercase" => FtMatchOption::Case(FtCase::Lowercase),
            "uppercase" => FtMatchOption::Case(FtCase::Uppercase),
            "case" => FtMatchOption::Case(
                if self.one_of(&["sensitive", "insensitive"])? == "sensitive" {
                    FtCase::Sensitive
                } else {
                    FtCase::Insensitive
                },
            ),
            "diacritics" => FtMatchOption::Diacritics(
                self.one_of(&["sensitive", "insensitive"])? == "sensitive",
            ),
            "thesaurus" => FtMatchOption::Thesaurus(self.ft_thesaurus()?),
            "stop" => {
                self.expect_kw("words")?;
                FtMatchOption::StopWords(self.ft_stop_words()?)
            }
            "option" => {
                let name = self.eqname()?;
                let value = self.string_literal()?;
                FtMatchOption::Extension { name, value }
            }
            "no" => match self.one_of(&["wildcards", "stemming", "thesaurus", "stop"])? {
                "wildcards" => FtMatchOption::Wildcards(false),
                "stemming" => FtMatchOption::Stemming(false),
                "thesaurus" => FtMatchOption::Thesaurus(FtThesaurusOption::None),
                _ => {
                    self.expect_kw("words")?;
                    FtMatchOption::StopWords(FtStopWordOption::None)
                }
            },
            _ => return Err(self.unexpected(t, "a match option")),
        })
    }

    /// The rest of `using thesaurus …`.
    fn ft_thesaurus(&mut self) -> PResult<FtThesaurusOption> {
        let (mut default, mut ids) = (false, Vec::new());
        if self.eat(K::LParen)?.is_some() {
            if self.eat_kw("default")? {
                default = true;
            } else {
                ids.push(self.ft_thesaurus_id()?);
            }
            while self.eat(K::Comma)?.is_some() {
                ids.push(self.ft_thesaurus_id()?);
            }
            self.expect(K::RParen, "')'")?;
        } else if self.eat_kw("default")? {
            default = true;
        } else {
            ids.push(self.ft_thesaurus_id()?);
        }
        Ok(FtThesaurusOption::Thesauri { default, ids })
    }

    /// `FTThesaurusID ::= "at" URILiteral ("relationship" StringLiteral)?
    /// (FTLiteralRange "levels")?`
    fn ft_thesaurus_id(&mut self) -> PResult<FtThesaurusId> {
        let start = self.expect_kw("at")?.span;
        let uri = self.string_literal()?;
        let relationship = if self.eat_kw("relationship")? {
            Some(self.string_literal()?)
        } else {
            None
        };
        let [a, b] = self.peek_op_n::<2>()?;
        let is_range = a.kind == K::Name
            && match self.text(a) {
                "exactly" | "from" => true,
                "at" => self.is_kw(b, "least") || self.is_kw(b, "most"),
                _ => false,
            };
        let levels = if is_range {
            let r = self.ft_literal_range()?;
            self.expect_kw("levels")?;
            Some(r)
        } else {
            None
        };
        Ok(FtThesaurusId {
            uri,
            relationship,
            levels,
            span: self.span_from(start),
        })
    }

    /// The rest of `using stop words …`.
    fn ft_stop_words(&mut self) -> PResult<FtStopWordOption> {
        let base = if self.eat_kw("default")? {
            None
        } else {
            Some(self.ft_stop_word_list()?)
        };
        let mut changes = Vec::new();
        loop {
            let union = if self.eat_kw("union")? {
                true
            } else if self.eat_kw("except")? {
                false
            } else {
                break;
            };
            changes.push((union, self.ft_stop_word_list()?));
        }
        Ok(FtStopWordOption::StopWords { base, changes })
    }

    /// `FTStopWords ::= ("at" URILiteral) | ("(" StringLiteral (","
    /// StringLiteral)* ")")`
    fn ft_stop_word_list(&mut self) -> PResult<FtStopWords> {
        if self.eat(K::LParen)?.is_some() {
            let mut words = vec![self.string_literal()?];
            while self.eat(K::Comma)?.is_some() {
                words.push(self.string_literal()?);
            }
            self.expect(K::RParen, "')'")?;
            return Ok(FtStopWords::List(words));
        }
        let at = self.peek_op()?;
        if !self.is_kw(at, "at") {
            return Err(syntax(at.span, "expected 'at' or '(' after 'stop words'"));
        }
        self.bump_in(Mode::Operator)?;
        let uri = self.string_literal()?;
        Ok(FtStopWords::At(uri, self.span_from(at.span)))
    }
}
