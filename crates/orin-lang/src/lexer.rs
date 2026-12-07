use std::str::CharIndices;
use crate::error::{ErrorKind, OrinError, OrinResult};
use crate::span::Span;
use crate::token::{Token, TokenKind};

/// here is a cool reality. in my first versions of making lexers i never actually considered to have lines and columns
/// so it was practically lost, and you could never know where the code actually failed
pub struct Lexer<'a> {
    input: &'a str,
    name: String,
    chars: CharIndices<'a>,
    current: Option<(usize, char)>,
    line: u32,
    column: u32,
}

impl<'a> Lexer<'a> {
    pub fn new(input: &'a str, source_name: impl Into<String>) -> Self {
        let mut chars = input.char_indices();
        let current = chars.next();
        Self {
            input,
            name: source_name.into(),
            chars,
            current,
            line: 1,
            column: 1,
        }
    }

    /// Consume the current character and return it with its byte offset.
    /// After this call, `line` and `column` describe the next character.
    fn bump(&mut self) -> Option<(usize, char)> {
        let prev = self.current;
        if let Some((_, ch)) = prev {
            self.current = self.chars.next();
            if ch == '\n' {
                self.line += 1;
                self.column = 1;
            } else {
                self.column += 1;
            }
        }
        prev
    }

    fn offset(&self) -> usize {
        match self.current {
            Some((i, _)) => i,
            None => self.input.len(),
        }
    }

    fn error(&self, message: impl Into<String>, span: Span) -> OrinError {
        OrinError::at(ErrorKind::Lex, message, span).with_source(self.name.clone())
    }

    /// Look at the character after the current one, without consuming it.
    fn peek_next(&self) -> Option<char> {
        self.chars.clone().next().map(| (_, c) | c)
    }

    /// Ok this is here the actual magic happens lol
    pub fn tokenize(mut self) -> OrinResult<Vec<Token>> {
        let mut tokens = Vec::new();

        while let Some((idx, ch)) = self.current {
            if ch.is_whitespace() {
                self.bump();
                continue;
            }

            // now lets check if its comments or nah, stuff like // .... and /* .... */
            if ch == '/' && self.peek_next() == Some('/') {
                self.bump();
                self.bump();
                while let Some((_, c)) = self.current {
                    if c == '\n' {
                        break
                    }
                    self.bump();
                }
                continue;
            }
            if ch == '/' && self.peek_next() == Some('*') {
                let start = Span::new(idx, idx + 2, self.line, self.column);
                self.bump();
                self.bump();
                let mut closed = false;
                while let Some((_, c)) = self.current {
                    if c == '*' && self.peek_next() == Some('/') {
                        self.bump();
                        self.bump();
                        closed = true;
                        break;
                    }
                    self.bump();
                }
                if !closed {
                    let end = self.offset();
                    return Err(self.error(
                        "unterminated block comment (missing `*/`)",
                        Span { end, ..start },
                    ));
                }
                continue;
            }

            let line = self.line;
            let column = self.column;

            //ok now I'm confident to parse other stuff, starting from numbers ;P

            if ch.is_ascii_digit() {
                let start = idx;
                let mut end = idx + ch.len_utf8();
                self.bump();
                while let Some((i, c)) = self.current {
                    if c.is_ascii_digit() {
                        self.bump();
                        end = i + c.len_utf8();
                    } else {
                        break;
                    }
                }

                // A fractional part only if the dot is followed by a digi
                if self.current.map(|(_, c)| c) == Some('.')
                    && self.peek_next().is_some_and(|c| c.is_ascii_digit())
                {
                    self.bump();
                    end = self.offset();
                    while let Some((i, c)) = self.current {
                        if c.is_ascii_digit() {
                            self.bump();
                            end = i + c.len_utf8();
                        } else {
                            break;
                        }
                    }
                }

                // Exponent: 1e3, 1E-3.
                if matches!(self.current.map(|(_, c)| c), Some('e') | Some('E')) {
                    let mut look = self.chars.clone();
                    let mut next = look.next().map(|(_, c)| c);
                    if matches!(next, Some('+') | Some('-')) {
                        next = look.next().map(|(_, c)| c);
                    }
                    if next.is_some_and(|c| c.is_ascii_digit()) {
                        self.bump(); // e / E
                        if matches!(self.current.map(|(_, c)| c), Some('+') | Some('-')) {
                            self.bump();
                        }
                        while let Some((i, c)) = self.current {
                            if c.is_ascii_digit() {
                                self.bump();
                                end = i + c.len_utf8();
                            } else {
                                break;
                            }
                        }
                    }
                }
                let text = &self.input[start..end];
                let value: f64 = text.parse().map_err(|_| {
                    self.error(
                        format!("invalid number `{text}`"),
                        Span::new(start, end, line, column),
                    )
                })?;
                tokens.push(Token::new(
                    TokenKind::Number(value),
                    Span::new(start, end, line, column),
                ));
                continue;
            }

            // Identifiers and keywords
            if ch.is_alphabetic() || ch == '_' {
                let start = idx;
                let mut end = idx + ch.len_utf8();
                self.bump();
                while let Some((i, c)) = self.current {
                    if c.is_alphanumeric() || c == '_' {
                        self.bump();
                        end = i + c.len_utf8();
                    } else {
                        break;
                    }
                }
                let word = &self.input[start..end];
                let kind = match word {
                    "var" => TokenKind::Var,
                    "print" => TokenKind::Print,
                    "if" => TokenKind::If,
                    "else" => TokenKind::Else,
                    "while" => TokenKind::While,
                    "for" => TokenKind::For,
                    "in" => TokenKind::In,
                    "fn" => TokenKind::Fn,
                    "return" => TokenKind::Return,
                    "break" => TokenKind::Break,
                    "continue" => TokenKind::Continue,
                    "use" => TokenKind::Use,
                    "as" => TokenKind::As,
                    "true" => TokenKind::True,
                    "false" => TokenKind::False,
                    "nil" => TokenKind::Nil,
                    "and" => TokenKind::And,
                    "or" => TokenKind::Or,
                    "not" => TokenKind::Not,
                    _ => TokenKind::Ident(word.to_string()),
                };
                tokens.push(Token::new(kind, Span::new(start, end, line, column)));
                continue;
            }

            //Now the bloody String

            if ch == '"' {
                let start = idx;
                let start_line = line;
                let start_column = column;
                self.bump();
                let mut value = String::new();
                let mut closed = false;
                while let Some((_, c)) = self.current {
                    match c {
                        '"' => {
                            self.bump();
                            closed = true;
                            break;
                        }
                        '\\' => {
                            self.bump();
                            let Some((_, escaped)) = self.current else {
                                break;
                            };
                            match escaped {
                                'n' => value.push('\n'),
                                't' => value.push('\t'),
                                'r' => value.push('\r'),
                                '0' => value.push('\0'),
                                '\\' => value.push('\\'),
                                '"' => value.push('"'),
                                other => {
                                    let span =
                                        Span::new(idx, self.offset(), start_line, start_column);
                                    return Err(self.error(
                                        format!("unknown escape sequence `\\{other}`"),
                                        span,
                                    ));
                                }
                            }
                            self.bump();
                        }
                        _ => {
                            value.push(c);
                            self.bump();
                        }
                    }
                }
                let end = self.offset();
                let span = Span::new(start, end, start_line, start_column);
                if !closed {
                    return Err(self.error("unterminated string (missing closing `\"`)", span)
                    );
                }
                tokens.push(Token::new(TokenKind::Str(value), span));
                continue;
            }

            // Operators and punctuation. Two-character operators first.
            let two = self.peek_next();
            let (kind, width) = match (ch, two) {
                ('=', Some('>')) => (TokenKind::Arrow, 2),
                ('=', Some('=')) => (TokenKind::Equal, 2),
                ('!', Some('=')) => (TokenKind::NotEqual, 2),
                ('<', Some('=')) => (TokenKind::LessEqual, 2),
                ('>', Some('=')) => (TokenKind::GreaterEqual, 2),
                ('&', Some('&')) => (TokenKind::And, 2),
                ('|', Some('|')) => (TokenKind::Or, 2),
                ('+', _) => (TokenKind::Plus, 1),
                ('-', _) => (TokenKind::Minus, 1),
                ('*', _) => (TokenKind::Star, 1),
                ('/', _) => (TokenKind::Slash, 1),
                ('%', _) => (TokenKind::Percent, 1),
                ('=', _) => (TokenKind::Assign, 1),
                ('<', _) => (TokenKind::Less, 1),
                ('>', _) => (TokenKind::Greater, 1),
                ('!', _) => (TokenKind::Not, 1),
                ('(', _) => (TokenKind::LParen, 1),
                (')', _) => (TokenKind::RParen, 1),
                ('[', _) => (TokenKind::LBracket, 1),
                (']', _) => (TokenKind::RBracket, 1),
                ('{', _) => (TokenKind::LBrace, 1),
                ('}', _) => (TokenKind::RBrace, 1),
                (',', _) => (TokenKind::Comma, 1),
                ('.', _) => (TokenKind::Dot, 1),
                (':', _) => (TokenKind::Colon, 1),
                (';', _) => (TokenKind::Semi, 1),
                _ => {
                    let end = idx + ch.len_utf8();
                    return Err(self.error(
                        format!("unexpected character `{ch}`"),
                        Span::new(idx, end, line, column),
                    ));
                }
            };

            for _ in 0..width {
                self.bump();
            }
            let end = self.offset();
            tokens.push(Token::new(kind, Span::new(idx, end, line, column)))
        }

        tokens.push(Token::new(
            TokenKind::Eof,
            Span::new(self.input.len(), self.input.len(), self.line, self.column)
        ));

        Ok(tokens)
    }
}
