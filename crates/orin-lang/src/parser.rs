use crate::ast::{BinaryOp, Expr, ExprKind, FunctionDecl, LogicalOp, Stmt, StmtKind, UnaryOp};
use crate::{ErrorKind, OrinError, OrinResult, Span, Token, TokenKind};
use std::mem::discriminant;
use std::rc::Rc;

pub struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    source_name: String,
}

impl Parser {
    pub fn new(tokens: Vec<Token>, source_name: impl Into<String>) -> Self {
        Self {
            tokens,
            pos: 0,
            source_name: source_name.into(),
        }
    }
    pub fn parse_program(&mut self) -> OrinResult<Vec<Stmt>> {
        let mut stmts = Vec::new();
        while !self.at(&TokenKind::Eof) {
            if self.at(&TokenKind::Semi) {
                self.advance();
                continue;
            }
            stmts.push(self.parse_stmt()?);
        }
        Ok(stmts)
    }

    // ------------------------------------------------------------------
    // Token helpers
    // ------------------------------------------------------------------
    fn peek(&self) -> &Token {
        &self.tokens[self.pos]
    }
    fn at(&self, kind: &TokenKind) -> bool {
        discriminant(&self.peek().kind) == discriminant(kind)
    }
    fn advance(&mut self) -> Token {
        let token = self.tokens[self.pos].clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        token
    }
    fn last_span(&self) -> Span {
        if self.pos == 0 {
            Span::default()
        } else {
            self.tokens[self.pos - 1].span
        }
    }
    fn expect(&mut self, kind: TokenKind, context: &str) -> OrinResult<Token> {
        if self.at(&kind) {
            Ok(self.advance())
        } else {
            Err(self.error_here(format!(
                "{context}: expected {}, found {}",
                kind.describe(),
                self.peek().kind.describe()
            )))
        }
    }

    fn expect_ident(&mut self, context: &str) -> OrinResult<(String, Span)> {
        let token = self.advance();
        match token.kind {
            TokenKind::Ident(name) => Ok((name, token.span)),
            other => Err(self.error_at(
                token.span,
                format!("{context}: expected a name, found {}", other.describe()),
            )),
        }
    }
    fn error_here(&self, message: impl Into<String>) -> OrinError {
        self.error_at(self.peek().span, message)
    }
    fn error_at(&self, span: Span, message: impl Into<String>) -> OrinError {
        OrinError::at(ErrorKind::Parse, message, span).with_source(self.source_name.clone())
    }

    // ------------------------------------------------------------------
    // Statements
    // ------------------------------------------------------------------
    fn parse_stmt(&mut self) -> OrinResult<Stmt> {
        if self.at(&TokenKind::Var) {
            return self.parse_var_decl();
        }
        if self.at(&TokenKind::Print) {
            return self.parse_print();
        }
        if self.at(&TokenKind::If) {
            return self.parse_if();
        }
        if self.at(&TokenKind::While) {
            return self.parse_while();
        }
        if self.at(&TokenKind::For) {
            return self.parse_for();
        }
        if self.at(&TokenKind::Fn) {
            let named = matches!(
                self.tokens.get(self.pos + 1).map(|t| &t.kind),
                Some(TokenKind::Ident(_))
            );
            if named {
                return self.parse_fn_decl();
            }
        }
        if self.at(&TokenKind::Return) {
            return self.parse_return();
        }
        if self.at(&TokenKind::Break) {
            let start = self.advance().span;
            let semi = self.expect(TokenKind::Semi, "expected `;` after `break`")?;
            return Ok(Stmt::new(StmtKind::Break, start.merge(semi.span)));
        }
        if self.at(&TokenKind::Continue) {
            let start = self.advance().span;
            let semi = self.expect(TokenKind::Semi, "expected `;` after `continue`")?;
            return Ok(Stmt::new(StmtKind::Continue, start.merge(semi.span)));
        }
        if self.at(&TokenKind::Use) {
            return self.parse_use();
        }
        if self.at(&TokenKind::LBrace) {
            let start = self.peek().span;
            let body = self.parse_block("a bare block")?;
            let span = start.merge(self.last_span());
            self.eat_optional_semi();
            return Ok(Stmt::new(StmtKind::Block(body), span));
        }
        if self.at(&TokenKind::Else) {
            return Err(self.error_here("`else` does not have a matching `if`"));
        }
        if self.at(&TokenKind::RBrace) {
            return Err(self.error_here("unexpected `}` with no open block"));
        }
        if self.at(&TokenKind::Eof) {
            return Err(self.error_here("unexpected end of file; expected a statement"));
        }
        self.parse_expr_stmt()
    }
    fn parse_var_decl(&mut self) -> OrinResult<Stmt> {
        let start = self.expect(TokenKind::Var, "expected `var`")?.span;
        let (name, _) = self.expect_ident("after `var`")?;
        if self.at(&TokenKind::Arrow) {
            return Err(self.error_here("`var` uses `=`, not `=>`: write `var name = value;`"));
        }
        self.expect(TokenKind::Assign, "after the name in a `var` declaration")?;
        let value = self.parse_expression()?;
        let semi = self.expect(TokenKind::Semi, "expected `;` after the declaration")?;
        Ok(Stmt::new(
            StmtKind::VarDecl { name, value },
            start.merge(semi.span),
        ))
    }

    fn parse_print(&mut self) -> OrinResult<Stmt> {
        let start = self.expect(TokenKind::Print, "expected `print`")?.span;
        let mut values = Vec::new();
        while !self.at(&TokenKind::Semi) {
            values.push(self.parse_expression()?);
            if self.at(&TokenKind::Comma) {
                self.advance();
                if self.at(&TokenKind::Semi) {
                    break;
                }
            } else {
                break;
            }
        }
        let semi = self.expect(TokenKind::Semi, "expected `;` after `print`")?;
        Ok(Stmt::new(StmtKind::Print(values), start.merge(semi.span)))
    }

    fn parse_if(&mut self) -> OrinResult<Stmt> {
        let start = self.expect(TokenKind::If, "expected `if`")?.span;
        let condition = self.parse_expression()?;
        let body = self.parse_block("after the `if` condition")?;
        let mut branches = vec![(condition, body)];
        let mut otherwise = None;
        if self.at(&TokenKind::Else) {
            self.advance();
            if self.at(&TokenKind::If) {
                let nested = self.parse_if()?;
                if let StmtKind::If {
                    branches: nested_branches,
                    otherwise: nested_otherwise,
                } = nested.kind
                {
                    branches.extend(nested_branches);
                    otherwise = nested_otherwise;
                }
            } else {
                otherwise = Some(self.parse_block("after `else`")?);
            }
        }
        let span = start.merge(self.last_span());
        self.eat_optional_semi();
        Ok(Stmt::new(
            StmtKind::If {
                branches,
                otherwise,
            },
            span,
        ))
    }

    fn parse_while(&mut self) -> OrinResult<Stmt> {
        let start = self.expect(TokenKind::While, "expected `while`")?.span;
        let condition = self.parse_expression()?;
        let body = self.parse_block("after the `while` condition")?;
        let span = start.merge(self.last_span());
        self.eat_optional_semi();
        Ok(Stmt::new(StmtKind::While { condition, body }, span))
    }
    fn parse_for(&mut self) -> OrinResult<Stmt> {
        let start = self.expect(TokenKind::For, "expected `for`")?.span;
        let (name, _) = self.expect_ident("after `for`")?;
        self.expect(TokenKind::In, "after the loop name in `for`")?;
        let iterable = self.parse_expression()?;
        let body = self.parse_block("after the `for` iterable")?;
        let span = start.merge(self.last_span());
        self.eat_optional_semi();
        Ok(Stmt::new(
            StmtKind::ForIn {
                name,
                iterable,
                body,
            },
            span,
        ))
    }

    fn parse_fn_decl(&mut self) -> OrinResult<Stmt> {
        let start = self.expect(TokenKind::Fn, "expected `fn`")?.span;
        let (name, _) = self.expect_ident("after `fn`")?;
        let decl = self.parse_fn_rest(Some(name), start)?;
        let span = decl.span;
        self.eat_optional_semi();
        Ok(Stmt::new(StmtKind::FnDecl(Rc::new(decl)), span))
    }
    fn parse_return(&mut self) -> OrinResult<Stmt> {
        let start = self.expect(TokenKind::Return, "expected `return`")?.span;
        let value = if self.at(&TokenKind::Semi) {
            None
        } else {
            Some(self.parse_expression()?)
        };
        let semi = self.expect(TokenKind::Semi, "expected `;` after `return`")?;
        Ok(Stmt::new(StmtKind::Return(value), start.merge(semi.span)))
    }
    fn parse_use(&mut self) -> OrinResult<Stmt> {
        let start = self.expect(TokenKind::Use, "expected `use`")?.span;
        let path_token = self.advance();
        let path = match path_token.kind {
            TokenKind::Str(path) => path,
            other => {
                return Err(self.error_at(
                    path_token.span,
                    format!(
                        "a module path must be a string literal, found {}",
                        other.describe()
                    ),
                ))
            }
        };
        self.expect(TokenKind::As, "after the module path")?;
        let (alias, _) = self.expect_ident("after `as`")?;
        let semi = self.expect(TokenKind::Semi, "expected `;` after `use`")?;
        Ok(Stmt::new(
            StmtKind::Use { path, alias },
            start.merge(semi.span),
        ))
    }

    fn parse_expr_stmt(&mut self) -> OrinResult<Stmt> {
        let target = self.parse_expression()?;
        if self.at(&TokenKind::Arrow) {
            self.advance();
            if !is_assignable(&target) {
                return Err(self.error_at(
                    target.span,
                    "only a name, an index, or a field can be assigned to",
                ));
            }
            let value = self.parse_expression()?;
            let semi = self.expect(TokenKind::Semi, "expected `;` after assignment")?;
            let span = target.span.merge(semi.span);
            return Ok(Stmt::new(StmtKind::Assign { target, value }, span));
        }
        if self.at(&TokenKind::Assign) {
            return Err(self.error_here(
                "`=` only appears in declarations; use `=>` to assign or `==` to compare",
            ));
        }
        let semi = self.expect(TokenKind::Semi, "expected `;` after expression")?;
        Ok(Stmt::new(StmtKind::Expr(target), semi.span))
    }
    fn parse_block(&mut self, context: &str) -> OrinResult<Vec<Stmt>> {
        self.expect(TokenKind::LBrace, context)?;
        let mut stmts = Vec::new();
        while !self.at(&TokenKind::RBrace) {
            if self.at(&TokenKind::Eof) {
                return Err(self.error_here("expected `}` to close the block"));
            }
            if self.at(&TokenKind::Semi) {
                self.advance();
                continue;
            }
            stmts.push(self.parse_stmt()?);
        }
        self.expect(TokenKind::RBrace, "expected `}` to close the block")?;
        Ok(stmts)
    }
    fn eat_optional_semi(&mut self) {
        if self.at(&TokenKind::Semi) {
            self.advance();
        }
    }
    // ------------------------------------------------------------------
    // Expressions: lowest precedence first
    // ------------------------------------------------------------------
    fn parse_expression(&mut self) -> OrinResult<Expr> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> OrinResult<Expr> {
        let mut expr = self.parse_and()?;
        while self.at(&TokenKind::Or) {
            self.advance();
            let right = self.parse_and()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Logical {
                    op: LogicalOp::Or,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }
    fn parse_and(&mut self) -> OrinResult<Expr> {
        let mut expr = self.parse_equality()?;
        while self.at(&TokenKind::And) {
            self.advance();
            let right = self.parse_equality()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Logical {
                    op: LogicalOp::And,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }
    fn parse_equality(&mut self) -> OrinResult<Expr> {
        let mut expr = self.parse_comparison()?;
        loop {
            let op = if self.at(&TokenKind::Equal) {
                BinaryOp::Equal
            } else if self.at(&TokenKind::NotEqual) {
                BinaryOp::NotEqual
            } else {
                break;
            };
            self.advance();
            let right = self.parse_comparison()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    fn parse_comparison(&mut self) -> OrinResult<Expr> {
        let mut expr = self.parse_term()?;
        loop {
            let op = if self.at(&TokenKind::Less) {
                BinaryOp::Less
            } else if self.at(&TokenKind::LessEqual) {
                BinaryOp::LessEqual
            } else if self.at(&TokenKind::Greater) {
                BinaryOp::Greater
            } else if self.at(&TokenKind::GreaterEqual) {
                BinaryOp::GreaterEqual
            } else {
                break;
            };
            self.advance();
            let right = self.parse_term()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    fn parse_term(&mut self) -> OrinResult<Expr> {
        let mut expr = self.parse_factor()?;
        loop {
            let op = if self.at(&TokenKind::Plus) {
                BinaryOp::Add
            } else if self.at(&TokenKind::Minus) {
                BinaryOp::Sub
            } else {
                break;
            };
            self.advance();
            let right = self.parse_factor()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }
    fn parse_factor(&mut self) -> OrinResult<Expr> {
        let mut expr = self.parse_unary()?;
        loop {
            let op = if self.at(&TokenKind::Star) {
                BinaryOp::Mul
            } else if self.at(&TokenKind::Slash) {
                BinaryOp::Div
            } else if self.at(&TokenKind::Percent) {
                BinaryOp::Remainder
            } else {
                break;
            };
            self.advance();
            let right = self.parse_unary()?;
            let span = expr.span.merge(right.span);
            expr = Expr::new(
                ExprKind::Binary {
                    op,
                    left: Box::new(expr),
                    right: Box::new(right),
                },
                span,
            );
        }
        Ok(expr)
    }

    fn parse_unary(&mut self) -> OrinResult<Expr> {
        if self.at(&TokenKind::Not) || self.at(&TokenKind::Minus) {
            let token = self.advance();
            let op = if matches!(token.kind, TokenKind::Not) {
                UnaryOp::Not
            } else {
                UnaryOp::Negate
            };
            let expr = self.parse_unary()?;
            let span = token.span.merge(expr.span);
            return Ok(Expr::new(
                ExprKind::Unary {
                    op,
                    expr: Box::new(expr),
                },
                span,
            ));
        }
        self.parse_call()
    }

    fn parse_call(&mut self) -> OrinResult<Expr> {
        let mut expr = self.parse_primary()?;
        loop {
            if self.at(&TokenKind::LParen) {
                self.advance();
                let mut args = Vec::new();
                while !self.at(&TokenKind::RParen) {
                    args.push(self.parse_expression()?);
                    if self.at(&TokenKind::Comma) {
                        self.advance();
                        if self.at(&TokenKind::RParen) {
                            break;
                        }
                    } else {
                        break;
                    }
                }
                let rparen = self.expect(TokenKind::RParen, "expected `)` after call arguments")?;
                let span = expr.span.merge(rparen.span);
                expr = Expr::new(
                    ExprKind::Call {
                        callee: Box::new(expr),
                        args,
                    },
                    span,
                );
            } else if self.at(&TokenKind::LBracket) {
                self.advance();
                let index = self.parse_expression()?;
                let rbracket = self.expect(TokenKind::RBracket, "expected `]` after the index")?;
                let span = expr.span.merge(rbracket.span);
                expr = Expr::new(
                    ExprKind::Index {
                        object: Box::new(expr),
                        index: Box::new(index),
                    },
                    span,
                );
            } else if self.at(&TokenKind::Dot) {
                self.advance();
                let (name, name_span) = self.expect_ident("after `.`")?;
                let span = expr.span.merge(name_span);
                expr = Expr::new(
                    ExprKind::Field {
                        object: Box::new(expr),
                        name,
                    },
                    span,
                );
            } else {
                break;
            }
        }
        Ok(expr)
    }

    fn parse_primary(&mut self) -> OrinResult<Expr> {
        let token = self.advance();
        match token.kind {
            TokenKind::Number(n) => Ok(Expr::new(ExprKind::Number(n), token.span)),
            TokenKind::Str(s) => Ok(Expr::new(ExprKind::Str(s), token.span)),
            TokenKind::True => Ok(Expr::new(ExprKind::Bool(true), token.span)),
            TokenKind::False => Ok(Expr::new(ExprKind::Bool(false), token.span)),
            TokenKind::Nil => Ok(Expr::new(ExprKind::Nil, token.span)),
            TokenKind::Ident(name) => Ok(Expr::new(ExprKind::Variable(name), token.span)),
            TokenKind::LParen => {
                let mut inner = self.parse_expression()?;
                let rparen = self.expect(TokenKind::RParen, "expected `)` to close the group")?;
                inner.span = token.span.merge(rparen.span);
                Ok(inner)
            }
            TokenKind::LBracket => self.parse_list(token.span),
            TokenKind::LBrace => self.parse_map(token.span),
            TokenKind::Fn => self.parse_fn_expr(token.span),
            other => Err(self.error_at(
                token.span,
                format!("expected an expression, found {}", other.describe()),
            )),
        }
    }
    fn parse_list(&mut self, start: Span) -> OrinResult<Expr> {
        let mut items = Vec::new();
        while !self.at(&TokenKind::RBracket) {
            items.push(self.parse_expression()?);
            if self.at(&TokenKind::Comma) {
                self.advance();
                if self.at(&TokenKind::RBracket) {
                    break;
                }
            } else {
                break;
            }
        }
        let rbracket = self.expect(TokenKind::RBracket, "expected `]` to close the list")?;
        Ok(Expr::new(ExprKind::List(items), start.merge(rbracket.span)))
    }
    fn parse_map(&mut self, start: Span) -> OrinResult<Expr> {
        let mut entries: Vec<(String, Expr)> = Vec::new();
        while !self.at(&TokenKind::RBrace) {
            let key_token = self.advance();
            let key = match key_token.kind {
                TokenKind::Ident(name) => name,
                TokenKind::Str(name) => name,
                other => {
                    return Err(self.error_at(
                        key_token.span,
                        format!(
                            "a map key must be a name or a string, found {}",
                            other.describe()
                        ),
                    ))
                }
            };
            if entries.iter().any(|(existing, _)| existing == &key) {
                return Err(self.error_at(key_token.span, format!("duplicate map key `{key}`")));
            }
            self.expect(TokenKind::Colon, "after a map key")?;
            let value = self.parse_expression()?;
            entries.push((key, value));
            if self.at(&TokenKind::Comma) {
                self.advance();
                if self.at(&TokenKind::RBrace) {
                    break;
                }
            } else {
                break;
            }
        }
        let rbrace = self.expect(TokenKind::RBrace, "expected `}` to close the map")?;
        Ok(Expr::new(ExprKind::Map(entries), start.merge(rbrace.span)))
    }
    fn parse_fn_rest(&mut self, name: Option<String>, start: Span) -> OrinResult<FunctionDecl> {
        self.expect(TokenKind::LParen, "after the function name")?;
        let mut params: Vec<String> = Vec::new();
        while !self.at(&TokenKind::RParen) {
            let (param, span) = self.expect_ident("in the parameter list")?;
            if params.contains(&param) {
                return Err(self.error_at(span, format!("duplicate parameter `{param}`")));
            }
            params.push(param);
            if self.at(&TokenKind::Comma) {
                self.advance();
                if self.at(&TokenKind::RParen) {
                    break;
                }
            } else {
                break;
            }
        }
        self.expect(TokenKind::RParen, "expected `)` after the parameters")?;
        let body = self.parse_block("after the function parameters")?;
        Ok(FunctionDecl {
            name,
            params,
            body,
            span: start.merge(self.last_span()),
        })
    }
    fn parse_fn_expr(&mut self, start: Span) -> OrinResult<Expr> {
        let name = if let TokenKind::Ident(name) = &self.peek().kind {
            let name = name.clone();
            self.advance();
            Some(name)
        } else {
            None
        };
        let decl = self.parse_fn_rest(name, start)?;
        Ok(Expr::new(ExprKind::Function(Rc::new(decl)), start))
    }
}

fn is_assignable(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Variable(_) | ExprKind::Index { .. } | ExprKind::Field { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::Lexer;

    fn parse(src: &str) -> Vec<Stmt> {
        let tokens = Lexer::new(src, "test.orin").tokenize().unwrap();
        Parser::new(tokens, "test.orin").parse_program().unwrap()
    }

    fn parse_err(src: &str) -> OrinError {
        let tokens = Lexer::new(src, "test.orin").tokenize().unwrap();
        Parser::new(tokens, "test.orin")
            .parse_program()
            .unwrap_err()
    }

    fn var_value(stmt: &Stmt) -> &Expr {
        match &stmt.kind {
            StmtKind::VarDecl { value, .. } => value,
            other => panic!("expected declaration, got {other:?}"),
        }
    }

    #[test]
    fn parses_declaration_and_print() {
        let stmts = parse("var x = 1 + 2; print x, 3;");
        assert_eq!(stmts.len(), 2);
        assert!(matches!(stmts[0].kind, StmtKind::VarDecl { .. }));
        assert!(matches!(stmts[1].kind, StmtKind::Print(_)));
    }

    #[test]
    fn multiplication_binds_tighter_than_addition() {
        let stmts = parse("var x = 1 + 2 * 3;");
        match &var_value(&stmts[0]).kind {
            ExprKind::Binary {
                op: BinaryOp::Add,
                left,
                right,
            } => {
                assert!(matches!(left.kind, ExprKind::Number(1.0)));
                assert!(matches!(
                    right.kind,
                    ExprKind::Binary {
                        op: BinaryOp::Mul,
                        ..
                    }
                ));
            }
            other => panic!("expected add at the top, got {other:?}"),
        }
    }

    #[test]
    fn subtraction_is_left_associative() {
        let stmts = parse("var x = 10 - 3 - 2;");
        match &var_value(&stmts[0]).kind {
            ExprKind::Binary {
                op: BinaryOp::Sub,
                left,
                right,
            } => {
                assert!(matches!(
                    left.kind,
                    ExprKind::Binary {
                        op: BinaryOp::Sub,
                        ..
                    }
                ));
                assert!(matches!(right.kind, ExprKind::Number(2.0)));
            }
            other => panic!("expected subtraction, got {other:?}"),
        }
    }

    #[test]
    fn parses_if_else_if_else() {
        let stmts = parse("if x > 1 { print 1; } else if x > 0 { print 0; } else { print -1; }");
        match &stmts[0].kind {
            StmtKind::If {
                branches,
                otherwise,
            } => {
                assert_eq!(branches.len(), 2);
                assert!(otherwise.is_some());
            }
            other => panic!("expected if, got {other:?}"),
        }
    }

    #[test]
    fn parses_loops_and_functions() {
        let stmts = parse(
            "while x < 3 { x => x + 1; }\n\
             for n in [1, 2, 3] { print n; }\n\
             fn add(a, b) { return a + b; }",
        );
        assert_eq!(stmts.len(), 3);
        assert!(matches!(stmts[0].kind, StmtKind::While { .. }));
        assert!(matches!(stmts[1].kind, StmtKind::ForIn { .. }));
        match &stmts[2].kind {
            StmtKind::FnDecl(decl) => {
                assert_eq!(decl.params, vec!["a", "b"]);
                assert_eq!(decl.name.as_deref(), Some("add"));
            }
            other => panic!("expected function, got {other:?}"),
        }
    }

    #[test]
    fn parses_assignment_to_name_index_and_field() {
        let stmts = parse("x => 1; list[0] => 2; map.key => 3;");
        assert_eq!(stmts.len(), 3);
        for stmt in stmts {
            assert!(matches!(stmt.kind, StmtKind::Assign { .. }));
        }
    }

    #[test]
    fn parses_collections_and_calls() {
        let stmts = parse("var x = {\"a\": [1, 2,], b: 3,}; print f(1, x.a);");
        assert!(matches!(var_value(&stmts[0]).kind, ExprKind::Map(_)));
        assert!(matches!(stmts[1].kind, StmtKind::Print(_)));
    }

    #[test]
    fn parses_anonymous_function_and_use() {
        let stmts = parse("var f = fn(x) { return x * 2; }; use \"m.orin\" as m; var g = fn fib(n) { return n; };");
        assert_eq!(stmts.len(), 3);
        assert!(matches!(var_value(&stmts[0]).kind, ExprKind::Function(_)));
        assert!(matches!(stmts[1].kind, StmtKind::Use { .. }));
        assert!(matches!(var_value(&stmts[2]).kind, ExprKind::Function(_)));
    }

    #[test]
    fn parses_bare_blocks_and_optional_semicolons() {
        let stmts = parse("{ var x = 1; print x; }; if true { print 1; } while false { }");
        assert_eq!(stmts.len(), 3);
        assert!(matches!(stmts[0].kind, StmtKind::Block(_)));
        assert!(matches!(stmts[1].kind, StmtKind::If { .. }));
    }

    #[test]
    fn missing_brace_reports_the_end_of_the_block() {
        let err = parse_err("if true { print 1;");
        assert_eq!(err.kind, ErrorKind::Parse);
        assert!(err.message.contains("`}`"));
        assert!(err.message.contains("close the block"));
    }

    #[test]
    fn bad_assignment_target_is_rejected() {
        let err = parse_err("1 => 2;");
        assert!(err.message.contains("only a name"));
    }

    #[test]
    fn equals_gives_a_helpful_error() {
        let err = parse_err("var x => 1;");
        assert!(err.message.contains("var"));
        let err = parse_err("x = 1;");
        assert!(err.message.contains("=>"));
    }

    #[test]
    fn duplicate_parameter_is_rejected() {
        let err = parse_err("fn f(a, a) { return a; }");
        assert!(err.message.contains("duplicate parameter"));
    }

    #[test]
    fn duplicate_map_key_is_rejected() {
        let err = parse_err("var m = {a: 1, a: 2};");
        assert!(err.message.contains("duplicate map key"));
    }

    #[test]
    fn empty_blocks_and_maps_are_distinguished_by_context() {
        let stmts = parse("if true { } var m = {};");
        assert!(matches!(stmts[0].kind, StmtKind::If { .. }));
        assert!(matches!(var_value(&stmts[1]).kind, ExprKind::Map(_)));
    }
}
