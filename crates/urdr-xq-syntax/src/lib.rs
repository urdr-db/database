//! XPath/XQuery lexer, parser and AST with source spans and version-aware grammar.
//!
//! Layer: 5. See `ARCHITECTURE.md` for what this crate may depend on.
//!
//! The lexer ([`lexer`]) is context-sensitive and driven by the parser, which
//! names the lexical [`Mode`] for every token. Comments are kept as trivia so that
//! tools such as the formatter can restore them.
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod ast;
mod chars;
pub mod error;
mod ft;
pub mod lexer;
pub mod parser;
pub mod printer;
pub mod span;
pub mod suggest;
pub mod token;
pub mod version;

pub use error::SyntaxError;
pub use lexer::{Language, Lexer, Mode, tokenize};
pub use parser::{ParseOptions, parse, parse_expr_in, parse_sequence_type_in};
pub use printer::{print_expr, print_module};
pub use span::Span;
pub use token::{Token, TokenKind};
pub use version::Version;
