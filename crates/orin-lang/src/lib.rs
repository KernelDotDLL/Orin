pub mod error;
pub mod lexer;
pub mod span;
pub mod token;
pub use error::{ErrorKind, OrinError, OrinResult, TraceFrame};
pub use lexer::Lexer;
pub use span::Span;
pub use token::{Token, TokenKind};
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub fn about() -> String {
    format!("Orin scripting language {}", VERSION)
}