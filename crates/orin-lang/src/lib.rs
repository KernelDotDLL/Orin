//! Orin: a small, embeddable scripting language.
//!
//! This crate is the whole language: lexer, parser, interpreter, and the
//! public embedding API. The `orin` binary is only one possible host.

pub mod ast;
pub mod environment;
pub mod error;
pub mod interpreter;
pub mod lexer;
pub mod parser;
pub mod span;
pub mod stdlib;
pub mod token;
pub mod value;
pub mod vm;

pub use ast::{BinaryOp, Expr, ExprKind, FunctionDecl, LogicalOp, Stmt, StmtKind, UnaryOp};
pub use environment::{EnvRef, Environment};
pub use error::{ErrorKind, OrinError, OrinResult, TraceFrame};
pub use interpreter::{Interpreter, Output};
pub use lexer::Lexer;
pub use parser::Parser;
pub use span::Span;
pub use token::{Token, TokenKind};
pub use value::{Arity, Function, MapData, NativeFunction, Value};
pub use vm::{disassemble, Vm};

/// The language version reported by the CLI and by embedders.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A friendly one-line description, useful in `--version` output.
pub fn about() -> String {
    format!("Orin scripting language {}", VERSION)
}

/// Lex and parse a complete source string.
///
/// This is the "front end" as one call: no evaluation happens here.
pub fn parse(source: &str, source_name: &str) -> OrinResult<Vec<Stmt>> {
    let tokens = Lexer::new(source, source_name).tokenize()?;
    Parser::new(tokens, source_name).parse_program()
}

/// True when a REPL line needs more input: the parser reached the end of the
/// text while still expecting something (a `}`, `)`, `;`, and so on).
/// Real errors in the middle of the line are reported immediately.
pub fn is_incomplete(source: &str) -> bool {
    let tokens = match Lexer::new(source, "<repl>").tokenize() {
        Ok(tokens) => tokens,
        Err(_) => return false,
    };
    match Parser::new(tokens, "<repl>").parse_program() {
        Ok(_) => false,
        Err(error) => error.span.is_some_and(|span| span.start >= source.len()),
    }
}
