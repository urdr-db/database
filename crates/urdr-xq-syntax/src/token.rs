//! Tokens.

use crate::span::Span;
use crate::version::Version;

/// The kind of a token. Token text is not stored; take it from the source with
/// the token's [`Span`].
///
/// XQuery has no reserved words, so keywords arrive as [`TokenKind::Name`] and
/// the parser recognizes them by their text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TokenKind {
    // ---- Expression modes ----
    /// End of input.
    Eof,
    /// An NCName or a lexical QName (`prefix:local`).
    Name,
    /// A URI-qualified name, `Q{uri}local`.
    UriQualifiedName,
    /// A braced URI literal followed by `*`: `Q{uri}*`.
    UriWildcard,
    /// `prefix:*`.
    PrefixWildcard,
    /// `*:local`.
    LocalWildcard,
    /// An integer literal, such as `42`.
    IntegerLiteral,
    /// A decimal literal, such as `4.2` or `.5`.
    DecimalLiteral,
    /// A double literal, such as `4.2e1`.
    DoubleLiteral,
    /// A string literal including its quotes, escapes not yet resolved.
    StringLiteral,
    /// `(`
    LParen,
    /// `)`
    RParen,
    /// `[`
    LBracket,
    /// `]`
    RBracket,
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    /// `,`
    Comma,
    /// `;`
    Semicolon,
    /// `.`
    Dot,
    /// `..`
    DotDot,
    /// `@`
    At,
    /// `$`
    Dollar,
    /// `/`
    Slash,
    /// `//`
    SlashSlash,
    /// `|`
    Bar,
    /// `||`
    BarBar,
    /// `!`
    Bang,
    /// `!=`
    NotEq,
    /// `=`
    Eq,
    /// `<` used as an operator.
    Lt,
    /// `<=`
    LtEq,
    /// `<<`
    LtLt,
    /// `>`
    Gt,
    /// `>=`
    GtEq,
    /// `>>`
    GtGt,
    /// `+`
    Plus,
    /// `-`
    Minus,
    /// `*`
    Star,
    /// `?`
    Question,
    /// `#`
    Hash,
    /// `%`
    Percent,
    /// `=>`
    Arrow,
    /// `:`
    Colon,
    /// `::`
    ColonColon,
    /// `:=`
    Assign,
    /// `(#`, opening a pragma.
    PragmaOpen,
    /// `#)`, closing a pragma.
    PragmaClose,
    /// The contents of a pragma, after its name and up to `#)`.
    PragmaContents,
    /// ``` ``[ ```, opening a string constructor.
    StringConstructorOpen,
    /// ``}` ``, closing an interpolation in a string constructor.
    InterpolationClose,

    // ---- Direct constructors ----
    /// `<` immediately followed by a name, opening a direct element constructor
    /// (the span covers only `<`).
    StartTagOpen,
    /// `</`, opening an end tag.
    EndTagOpen,
    /// `>`, closing a start or end tag.
    TagClose,
    /// `/>`, closing an empty element.
    EmptyTagClose,
    /// Whitespace inside a tag.
    TagWhitespace,
    /// `"` or `'` opening or closing an attribute value.
    AttrQuote,
    /// A doubled quote inside an attribute value (`""` or `''`).
    EscapedQuote,
    /// A run of literal characters in element content or an attribute value.
    Chars,
    /// `{{` in element content or an attribute value.
    EscapedLBrace,
    /// `}}` in element content or an attribute value.
    EscapedRBrace,
    /// A predefined entity reference such as `&lt;`.
    EntityRef,
    /// A character reference such as `&#x20;`.
    CharRef,
    /// A whole direct comment constructor, `<!-- ... -->`.
    XmlComment,
    /// A whole direct processing-instruction constructor, `<?target ...?>`.
    XmlPi,
    /// A whole CDATA section, `<![CDATA[ ... ]]>`.
    CData,

    // ---- String constructors ----
    /// ``` `{ ```, opening an interpolation.
    InterpolationOpen,
    /// ``` ]`` ```, closing a string constructor.
    StringConstructorClose,
}

impl TokenKind {
    /// The language version the token first appears in.
    pub fn since(self) -> Version {
        match self {
            TokenKind::BarBar
            | TokenKind::Bang
            | TokenKind::Hash
            | TokenKind::Percent
            | TokenKind::UriQualifiedName
            | TokenKind::UriWildcard => Version::V3_0,
            TokenKind::Arrow
            | TokenKind::StringConstructorOpen
            | TokenKind::StringConstructorClose
            | TokenKind::InterpolationOpen
            | TokenKind::InterpolationClose => Version::V3_1,
            _ => Version::V1_0,
        }
    }
}

/// A token: its kind and where it is in the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    /// The token kind.
    pub kind: TokenKind,
    /// The bytes the token covers.
    pub span: Span,
}

impl Token {
    /// The token's text in `source`.
    pub fn text(self, source: &str) -> &str {
        self.span.text(source)
    }
}
