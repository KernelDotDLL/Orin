//! The abstract syntax tree (AST).
//!
//! A token stream is flat: `var x = 1 + 2;`. The AST is a tree that shows
//! the meaning: a declaration whose value is a binary expression. Every node
//! keeps a `Span` so errors can point back at the source
//! -------------------------------------------------------------------------

use crate::Span;
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
pub enum ExprKind {
    Number(f64),
    Str(String),
    Bool(bool),
    Nil,
    Variable(String),
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    /// `and` / `or`; unlike `Binary`, these short-circuit
    Logical {
        op: LogicalOp,
        left: Box<Expr>,
        right: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<Expr>,
    },
    Index {
        object: Box<Expr>,
        index: Box<Expr>,
    },
    Field {
        object: Box<Expr>,
        name: String,
    },
    List(Vec<Expr>),
    Map(Vec<(String, Expr)>),
    Function(Rc<FunctionDecl>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UnaryOp {
    Negate,
    Not,
}

impl UnaryOp {
    pub fn symbol(self) -> &'static str {
        match self {
            UnaryOp::Negate => "-",
            UnaryOp::Not => "not",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BinaryOp {
    Add,
    Sub,
    Mul,
    Div,
    Remainder,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

impl Expr {
    pub fn new(kind: ExprKind, span: Span) -> Self {
        Self { kind, span }
    }
}

impl BinaryOp {
    pub fn symbol(&self) -> &'static str {
        match self {
            BinaryOp::Add => "+",
            BinaryOp::Sub => "-",
            BinaryOp::Mul => "*",
            BinaryOp::Div => "/",
            BinaryOp::Remainder => "%",
            BinaryOp::Equal => "==",
            BinaryOp::NotEqual => "!=",
            BinaryOp::Less => "<",
            BinaryOp::LessEqual => "<=",
            BinaryOp::Greater => ">",
            BinaryOp::GreaterEqual => ">=",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LogicalOp {
    And,
    Or,
}

impl LogicalOp {
    pub fn symbol(self) -> &'static str {
        match self {
            LogicalOp::And => "and",
            LogicalOp::Or => "or",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FunctionDecl {
    /// `None` for an anonymous function expression.
    pub name: Option<String>,
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}
impl Stmt {
    pub fn new(kind: StmtKind, span: Span) -> Self {
        Self { kind, span }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum StmtKind {
    /// `var name = value;`
    VarDecl { name: String, value: Expr },
    /// `target => value;` where target is a name, index, or field.
    Assign { target: Expr, value: Expr },
    /// `print a, b, c;`
    Print(Vec<Expr>),
    /// `if cond { ... } else if ... { ... } else { ... }`
    If {
        branches: Vec<(Expr, Vec<Stmt>)>,
        otherwise: Option<Vec<Stmt>>,
    },
    /// `while cond { ... }`
    While { condition: Expr, body: Vec<Stmt> },
    /// `for name in iterable { ... }`
    ForIn {
        name: String,
        iterable: Expr,
        body: Vec<Stmt>,
    },
    /// `fn name(a, b) { ... }`
    FnDecl(Rc<FunctionDecl>),
    /// `return expr;` or `return;`
    Return(Option<Expr>),
    /// `break;`
    Break,
    /// `continue;`
    Continue,
    /// `use "path" as name;`
    Use { path: String, alias: String },
    /// A bare `{ ... }` block.
    Block(Vec<Stmt>),
    /// An expression used for its side effect or value: `f();`
    Expr(Expr),
}

// ----------------------------------------------------------------------
// A compact, human-readable AST printer for `orin ast`
// The derived `Debug` output is still available with `orin ast --debug`.
// ----------------------------------------------------------------------

pub fn pretty_program(program: &[Stmt]) -> String {
    let mut out = String::new();
    for stmt in program {
        pretty_stmt(stmt, 0, &mut out);
    }
    out
}

fn pad(level: usize, out: &mut String) {
    out.push_str(&" ".repeat(level));
}

fn pretty_stmt(stmt: &Stmt, level: usize, out: &mut String) {
    match &stmt.kind {
        StmtKind::VarDecl { name, value } => {
            pad(level, out);
            out.push_str(&format!("var {name} = {};\n", pretty_expr(value)));
        }
        StmtKind::Assign { target, value } => {
            pad(level, out);
            out.push_str(&format!(
                "{} => {};\n",
                pretty_expr(target),
                pretty_expr(value)
            ));
        }
        StmtKind::Print(values) => {
            pad(level, out);
            out.push_str("print");
            for (i, value) in values.iter().enumerate() {
                out.push_str(if i == 0 { " " } else { ", " });
                out.push_str(&pretty_expr(value));
            }
            out.push_str(";\n");
        }
        StmtKind::If {
            branches,
            otherwise,
        } => {
            for (i, (condition, body)) in branches.iter().enumerate() {
                pad(level, out);
                if i == 0 {
                    out.push_str(&format!("if {} {{\n", pretty_expr(condition)));
                } else {
                    out.push_str(&format!("}} else if {} {{\n", pretty_expr(condition)));
                }
                for stmt in body {
                    pretty_stmt(stmt, level + 1, out);
                }
            }
            if let Some(body) = otherwise {
                pad(level, out);
                out.push_str("} else {\n");
                for stmt in body {
                    pretty_stmt(stmt, level + 1, out);
                }
            }
            pad(level, out);
            out.push_str("}\n");
        }
        StmtKind::While { condition, body } => {
            pad(level, out);
            out.push_str(&format!("while {} {{\n", pretty_expr(condition)));
            for stmt in body {
                pretty_stmt(stmt, level + 1, out);
            }
            pad(level, out);
            out.push_str("}\n");
        }
        StmtKind::ForIn {
            name,
            iterable,
            body,
        } => {
            pad(level, out);
            out.push_str(&format!("for {name} in {} {{\n", pretty_expr(iterable)));
            for stmt in body {
                pretty_stmt(stmt, level + 1, out);
            }
            pad(level, out);
            out.push_str("}\n");
        }
        StmtKind::FnDecl(decl) => {
            pad(level, out);
            out.push_str(&format!(
                "fn {}({}) {{\n",
                decl.name.as_deref().unwrap_or("<anonymous>"),
                decl.params.join(", ")
            ));
            for stmt in &decl.body {
                pretty_stmt(stmt, level + 1, out);
            }
            pad(level, out);
            out.push_str("}\n");
        }
        StmtKind::Return(value) => {
            pad(level, out);
            out.push_str("return");
            if let Some(value) = value {
                out.push(' ');
                out.push_str(&pretty_expr(value));
            }
            out.push_str(";\n");
        }
        StmtKind::Break => {
            pad(level, out);
            out.push_str("break;\n");
        }
        StmtKind::Continue => {
            pad(level, out);
            out.push_str("continue;\n");
        }
        StmtKind::Use { path, alias } => {
            pad(level, out);
            out.push_str(&format!("use {path:?} as {alias};\n"));
        }
        StmtKind::Block(body) => {
            pad(level, out);
            out.push_str("{\n");
            for stmt in body {
                pretty_stmt(stmt, level + 1, out);
            }
            pad(level, out);
            out.push_str("}\n");
        }
        StmtKind::Expr(expr) => {
            pad(level, out);
            out.push_str(&pretty_expr(expr));
            out.push_str(";\n");
        }
    }
}

pub fn pretty_expr(expr: &Expr) -> String {
    match &expr.kind {
        ExprKind::Number(n) => format!("{n}"),
        ExprKind::Str(s) => format!("{s:?}"),
        ExprKind::Bool(b) => format!("{b}"),
        ExprKind::Nil => "nil".to_string(),
        ExprKind::Variable(name) => name.clone(),
        ExprKind::Unary { op, expr } => format!("({}{})", op.symbol(), pretty_expr(expr)),
        ExprKind::Binary { op, left, right } => {
            format!(
                "({} {} {})",
                pretty_expr(left),
                op.symbol(),
                pretty_expr(right)
            )
        }
        ExprKind::Logical { op, left, right } => {
            format!(
                "({} {} {})",
                pretty_expr(left),
                op.symbol(),
                pretty_expr(right)
            )
        }
        ExprKind::Call { callee, args } => {
            let args = args.iter().map(pretty_expr).collect::<Vec<_>>().join(", ");
            format!("{}({args})", pretty_expr(callee))
        }
        ExprKind::Index { object, index } => {
            format!("{}[{}]", pretty_expr(object), pretty_expr(index))
        }
        ExprKind::Field { object, name } => format!("{}.{name}", pretty_expr(object)),
        ExprKind::List(items) => {
            let items = items.iter().map(pretty_expr).collect::<Vec<_>>().join(", ");
            format!("[{items}]")
        }
        ExprKind::Map(entries) => {
            let entries = entries
                .iter()
                .map(|(key, value)| format!("{key}: {}", pretty_expr(value)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{{entries}}}")
        }
        ExprKind::Function(decl) => {
            format!(
                "fn({}) [{} statement(s)]",
                decl.params.join(", "),
                decl.body.len()
            )
        }
    }
}
