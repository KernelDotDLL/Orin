pub mod error;
pub mod lexer;
pub mod span;
pub mod token;
pub mod ast;
mod parser;

pub use error::{ErrorKind, OrinError, OrinResult, TraceFrame};
pub use lexer::Lexer;
pub use span::Span;
pub use token::{Token, TokenKind};
use crate::ast::Stmt;
use crate::parser::Parser;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn parse(source: &str, source_name: &str) -> OrinResult<Vec<Stmt>> {
    let tokens = Lexer::new(source, source_name).tokenize()?;
    Parser::new(tokens, source_name).parse_program()
}
pub fn about() -> String {
    format!("Orin scripting language {}", VERSION)
}