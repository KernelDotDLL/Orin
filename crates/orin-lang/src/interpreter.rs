//! The tree-walking interpreter.
//!
//! "Tree-walking" means: look at the AST node, do the thing, recurse into its
//! children. It is the simplest real interpreter design. A bytecode VM
//! (checkpoint 7) keeps the same values but replaces recursion over the AST
//! with a loop over instructions.

use crate::ast::{BinaryOp, Expr, ExprKind, LogicalOp, Stmt, StmtKind, UnaryOp};
use crate::error::{ErrorKind, OrinError, OrinResult, TraceFrame};
use crate::span::Span;
use crate::value::{Arity, Function, NativeFunction, Value};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use crate::environment::{EnvRef, Environment};

/// Where `print` writes. A host can capture output instead of printing it.
pub enum Output {
    Stdout,
    Buffer(String),
    Callback(Box<dyn FnMut(&str)>),
}

pub struct Interpreter {
    globals: EnvRef,
    output: Output,
    steps: u64,
    max_steps: Option<u64>,
    call_depth: usize,
    max_call_depth: usize,
    source_name: String,
    sources: HashMap<String, Rc<str>>,
    modules: HashMap<String, Value>,
    module_cache: HashMap<PathBuf, Value>,
    loading: Vec<PathBuf>,
}

enum Flow {
    Normal(Value),
    Return(Value),
    Break,
    Continue,
}

impl Interpreter {
    pub fn new() -> Self {
        Self::with_output(Output::Stdout)
    }

    pub fn with_output(output: Output) -> Self {
        let mut interpreter = Self {
            globals: Environment::new(),
            output,
            steps: 0,
            max_steps: None,
            call_depth: 0,
            max_call_depth: 256,
            source_name: "<input>".to_string(),
            sources: HashMap::new(),
            modules: HashMap::new(),
            module_cache: HashMap::new(),
            loading: Vec::new(),
        };
        crate::stdlib::install(&mut interpreter);
        interpreter
    }

    pub fn globals(&self) -> EnvRef {
        self.globals.clone()
    }

    pub fn set_max_steps(&mut self, max_steps: u64) {
        self.max_steps = Some(max_steps);
    }

    pub fn clear_step_limit(&mut self) {
        self.max_steps = None;
    }

    pub fn set_max_call_depth(&mut self, depth: usize) {
        self.max_call_depth = depth;
    }

    pub fn steps(&self) -> u64 {
        self.steps
    }

    pub fn take_output(&mut self) -> String {
        match &mut self.output {
            Output::Stdout => String::new(),
            Output::Buffer(buffer) => std::mem::take(buffer),
            Output::Callback(_) => String::new(),
        }
    }

    pub fn register_native<F>(&mut self, name: &str, arity: Arity, callback: F)
    where
        F: Fn(&mut Interpreter, &[Value]) -> OrinResult<Value> + 'static,
    {
        let native = NativeFunction::new(name, arity, callback);
        self.globals
            .borrow_mut()
            .define(name.to_string(), Value::Native(Rc::new(native)));
    }

    pub fn set_global(&mut self, name: &str, value: Value) {
        self.globals.borrow_mut().define(name.to_string(), value);
    }

    pub fn get_global(&self, name: &str) -> Option<Value> {
        self.globals.borrow().get(name)
    }

    pub fn global_names(&self) -> Vec<String> {
        let mut names = self.globals.borrow().local_names();
        names.sort();
        names
    }

    /// Register a value that `use "name" as alias;` can import directly.
    /// A host module is usually a map, but any value is allowed.
    pub fn register_module(&mut self, name: &str, value: Value) {
        self.modules.insert(name.to_string(), value);
    }

    /// Evaluate a file, keeping its path for relative `use` resolution.
    pub fn eval_file(&mut self, path: impl AsRef<Path>) -> OrinResult<Value> {
        let path = path.as_ref();
        let source = std::fs::read_to_string(path).map_err(|error| {
            OrinError::new(
                ErrorKind::Module,
                format!("failed to read `{}`: {error}", path.display()),
            )
        })?;
        self.eval(&source, &path.display().to_string())
    }

    pub(crate) fn load_module(&mut self, requested: &str, span: Span) -> OrinResult<Value> {
        if let Some(module) = self.modules.get(requested) {
            return Ok(module.clone());
        }

        let path = self.resolve_module_path(requested);
        let canonical = std::fs::canonicalize(&path).map_err(|_| {
            self.module_error(
                span,
                format!(
                    "cannot find module `{requested}` (looked at `{}`)",
                    path.display()
                ),
            )
        })?;

        if let Some(module) = self.module_cache.get(&canonical) {
            return Ok(module.clone());
        }
        if self.loading.contains(&canonical) {
            let mut chain = self
                .loading
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>();
            chain.push(canonical.display().to_string());
            return Err(self.module_error(span, format!("module cycle: {}", chain.join(" -> "))));
        }

        let source = std::fs::read_to_string(&canonical).map_err(|error| {
            self.module_error(
                span,
                format!("failed to read `{}`: {error}", canonical.display()),
            )
        })?;
        let display_name = canonical.display().to_string();
        self.sources
            .insert(display_name.clone(), Rc::from(source.as_str()));
        let program = crate::parse(&source, &display_name)?;

        self.loading.push(canonical.clone());
        let result = self.eval_module(&program, &display_name);
        self.loading.pop();
        let exports = result?;

        self.module_cache.insert(canonical, exports.clone());
        Ok(exports)
    }

    fn eval_module(&mut self, program: &[Stmt], display_name: &str) -> OrinResult<Value> {
        let env = Environment::child(&self.globals);
        let saved_source = std::mem::replace(&mut self.source_name, display_name.to_string());
        let flow = self.eval_stmts(program, &env);
        self.source_name = saved_source;

        match flow? {
            Flow::Normal(_) => {}
            Flow::Return(_) => {
                return Err(OrinError::new(
                    ErrorKind::Runtime,
                    "`return` cannot be used at module top level",
                )
                    .with_source(display_name.to_string()))
            }
            Flow::Break | Flow::Continue => {
                return Err(OrinError::new(
                    ErrorKind::Runtime,
                    "loop control cannot be used at module top level",
                )
                    .with_source(display_name.to_string()))
            }
        }

        // Imported aliases and names that start with `_` stay private.
        let imported: HashSet<String> = program
            .iter()
            .filter_map(|stmt| match &stmt.kind {
                StmtKind::Use { alias, .. } => Some(alias.clone()),
                _ => None,
            })
            .collect();
        let mut entries = Vec::new();
        for (name, value) in env.borrow().snapshot() {
            if !name.starts_with('_') && !imported.contains(&name) {
                entries.push((name, value));
            }
        }
        Ok(Value::map(entries))
    }

    fn resolve_module_path(&self, requested: &str) -> PathBuf {
        let requested = Path::new(requested);
        if requested.is_absolute() {
            return requested.to_path_buf();
        }
        let base = if self.source_name.starts_with('<') {
            std::env::current_dir().unwrap_or_default()
        } else {
            let source = Path::new(&self.source_name);
            match source.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
                _ => std::env::current_dir().unwrap_or_default(),
            }
        };
        base.join(requested)
    }

    fn module_error(&self, span: Span, message: impl Into<String>) -> OrinError {
        OrinError::at(ErrorKind::Module, message, span).with_source(self.source_name.clone())
    }

    pub fn eval(&mut self, source: &str, source_name: &str) -> OrinResult<Value> {
        self.sources
            .insert(source_name.to_string(), Rc::from(source));
        self.source_name = source_name.to_string();
        self.steps = 0;
        let program = crate::parse(source, source_name)?;
        self.eval_program(&program)
    }

    /// Prepare the interpreter for a VM run. Keeps source text for errors,
    /// sets the current source name, and resets the step counter.
    pub(crate) fn begin_source(&mut self, source: &str, source_name: &str) {
        self.sources
            .insert(source_name.to_string(), Rc::from(source));
        self.source_name = source_name.to_string();
        self.steps = 0;
    }

    pub(crate) fn max_call_depth(&self) -> usize {
        self.max_call_depth
    }

    pub(crate) fn current_source_name(&self) -> &str {
        &self.source_name
    }

    /// Render an error using the source text that `eval` remembered.
    pub fn render_error(&self, error: &OrinError) -> String {
        let source = error
            .source_name
            .as_ref()
            .and_then(|name| self.sources.get(name))
            .map(|source| source.as_ref())
            .unwrap_or("");
        error.render(source)
    }

    fn eval_program(&mut self, program: &[Stmt]) -> OrinResult<Value> {
        let globals = self.globals.clone();
        match self.eval_stmts(program, &globals)? {
            Flow::Normal(value) => Ok(value),
            Flow::Return(_) => Err(self.flow_error("`return` can only be used inside a function")),
            Flow::Break => Err(self.flow_error("`break` can only be used inside a loop")),
            Flow::Continue => Err(self.flow_error("`continue` can only be used inside a loop")),
        }
    }

    fn eval_stmts(&mut self, stmts: &[Stmt], env: &EnvRef) -> OrinResult<Flow> {
        let mut last = Value::Nil;
        for stmt in stmts {
            match self.eval_stmt(stmt, env)? {
                Flow::Normal(value) => last = value,
                other => return Ok(other),
            }
        }
        Ok(Flow::Normal(last))
    }

    fn eval_stmt(&mut self, stmt: &Stmt, env: &EnvRef) -> OrinResult<Flow> {
        self.tick(&stmt.span)?;
        match &stmt.kind {
            StmtKind::VarDecl { name, value } => {
                let value = self.eval_expr(value, env)?;
                env.borrow_mut().define(name.clone(), value);
                Ok(Flow::Normal(Value::Nil))
            }
            StmtKind::Assign { target, value } => {
                let value = self.eval_expr(value, env)?;
                self.assign_target(target, value, env)?;
                Ok(Flow::Normal(Value::Nil))
            }
            StmtKind::Print(values) => {
                let mut parts = Vec::with_capacity(values.len());
                for value in values {
                    parts.push(self.eval_expr(value, env)?.display());
                }
                let mut text = parts.join(" ");
                text.push('\n');
                self.write_output(&text);
                Ok(Flow::Normal(Value::Nil))
            }
            StmtKind::If {
                branches,
                otherwise,
            } => {
                for (condition, body) in branches {
                    if self.eval_expr(condition, env)?.is_truthy() {
                        let child = Environment::child(env);
                        return match self.eval_stmts(body, &child)? {
                            Flow::Normal(_) => Ok(Flow::Normal(Value::Nil)),
                            other => Ok(other),
                        };
                    }
                }
                if let Some(body) = otherwise {
                    let child = Environment::child(env);
                    return match self.eval_stmts(body, &child)? {
                        Flow::Normal(_) => Ok(Flow::Normal(Value::Nil)),
                        other => Ok(other),
                    };
                }
                Ok(Flow::Normal(Value::Nil))
            }
            StmtKind::While { condition, body } => {
                loop {
                    self.tick(&stmt.span)?;
                    if !self.eval_expr(condition, env)?.is_truthy() {
                        break;
                    }
                    let child = Environment::child(env);
                    match self.eval_stmts(body, &child)? {
                        Flow::Normal(_) => {}
                        Flow::Break => break,
                        Flow::Continue => continue,
                        Flow::Return(value) => return Ok(Flow::Return(value)),
                    }
                }
                Ok(Flow::Normal(Value::Nil))
            }
            StmtKind::ForIn {
                name,
                iterable,
                body,
            } => {
                let iterable = self.eval_expr(iterable, env)?;
                let items = match iterable {
                    Value::List(items) => items.borrow().clone(),
                    Value::Str(text) => text
                        .chars()
                        .map(|ch| Value::string(ch.to_string()))
                        .collect(),
                    Value::Map(map) => map.borrow().keys().into_iter().map(Value::string).collect(),
                    other => {
                        return Err(self.type_error(
                            stmt.span,
                            format!("cannot iterate over a {}", other.type_name()),
                        ))
                    }
                };
                for item in items {
                    self.tick(&stmt.span)?;
                    let child = Environment::child(env);
                    child.borrow_mut().define(name.clone(), item);
                    match self.eval_stmts(body, &child)? {
                        Flow::Normal(_) => {}
                        Flow::Break => break,
                        Flow::Continue => continue,
                        Flow::Return(value) => return Ok(Flow::Return(value)),
                    }
                }
                Ok(Flow::Normal(Value::Nil))
            }
            StmtKind::FnDecl(decl) => {
                let Some(name) = decl.name.clone() else {
                    return Err(
                        self.runtime_error(stmt.span, "a function declaration needs a name")
                    );
                };
                let function = Rc::new(Function {
                    decl: decl.clone(),
                    closure: env.clone(),
                    source_name: self.source_name.clone(),
                });
                env.borrow_mut().define(name, Value::Function(function));
                Ok(Flow::Normal(Value::Nil))
            }
            StmtKind::Return(value) => {
                let value = match value {
                    Some(expr) => self.eval_expr(expr, env)?,
                    None => Value::Nil,
                };
                Ok(Flow::Return(value))
            }
            StmtKind::Break => Ok(Flow::Break),
            StmtKind::Continue => Ok(Flow::Continue),
            StmtKind::Use { path, alias } => {
                let module = self.load_module(path, stmt.span)?;
                env.borrow_mut().define(alias.clone(), module);
                Ok(Flow::Normal(Value::Nil))
            }
            StmtKind::Block(body) => {
                let child = Environment::child(env);
                match self.eval_stmts(body, &child)? {
                    Flow::Normal(_) => Ok(Flow::Normal(Value::Nil)),
                    other => Ok(other),
                }
            }
            StmtKind::Expr(expr) => {
                let value = self.eval_expr(expr, env)?;
                Ok(Flow::Normal(value))
            }
        }
    }

    fn eval_expr(&mut self, expr: &Expr, env: &EnvRef) -> OrinResult<Value> {
        self.tick(&expr.span)?;
        match &expr.kind {
            ExprKind::Number(number) => Ok(Value::Number(*number)),
            ExprKind::Str(text) => Ok(Value::string(text.clone())),
            ExprKind::Bool(value) => Ok(Value::Bool(*value)),
            ExprKind::Nil => Ok(Value::Nil),
            ExprKind::Variable(name) => match env.borrow().get(name) {
                Some(value) => Ok(value),
                None => Err(self.name_error(expr.span, format!("undefined name `{name}`"))),
            },
            ExprKind::Unary { op, expr: inner } => {
                let value = self.eval_expr(inner, env)?;
                match op {
                    UnaryOp::Not => Ok(Value::Bool(!value.is_truthy())),
                    UnaryOp::Negate => match value.as_number() {
                        Some(number) => Ok(Value::Number(-number)),
                        None => Err(self.type_error(
                            expr.span,
                            format!("cannot negate a {}", value.type_name()),
                        )),
                    },
                }
            }
            ExprKind::Binary { op, left, right } => {
                let left = self.eval_expr(left, env)?;
                let right = self.eval_expr(right, env)?;
                self.eval_binary(*op, left, right, expr.span)
            }
            ExprKind::Logical { op, left, right } => {
                let left = self.eval_expr(left, env)?;
                match op {
                    LogicalOp::And => {
                        if !left.is_truthy() {
                            Ok(Value::Bool(false))
                        } else {
                            let right = self.eval_expr(right, env)?;
                            Ok(Value::Bool(right.is_truthy()))
                        }
                    }
                    LogicalOp::Or => {
                        if left.is_truthy() {
                            Ok(Value::Bool(true))
                        } else {
                            let right = self.eval_expr(right, env)?;
                            Ok(Value::Bool(right.is_truthy()))
                        }
                    }
                }
            }
            ExprKind::Call { callee, args } => {
                let callee = self.eval_expr(callee, env)?;
                let mut values = Vec::with_capacity(args.len());
                for arg in args {
                    values.push(self.eval_expr(arg, env)?);
                }
                self.call_value(callee, values, expr.span)
            }
            ExprKind::Index { object, index } => {
                let object = self.eval_expr(object, env)?;
                let index = self.eval_expr(index, env)?;
                self.get_index(object, index, expr.span)
            }
            ExprKind::Field { object, name } => {
                let object = self.eval_expr(object, env)?;
                match object {
                    Value::Map(map) => match map.borrow().get_cloned(name) {
                        Some(value) => Ok(value),
                        None => {
                            Err(self.runtime_error(expr.span, format!("map has no field `{name}`")))
                        }
                    },
                    other => Err(self.type_error(
                        expr.span,
                        format!("only a map has fields; got a {}", other.type_name()),
                    )),
                }
            }
            ExprKind::List(items) => {
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(self.eval_expr(item, env)?);
                }
                Ok(Value::list(values))
            }
            ExprKind::Map(entries) => {
                let mut values = Vec::with_capacity(entries.len());
                for (key, value) in entries {
                    values.push((key.clone(), self.eval_expr(value, env)?));
                }
                Ok(Value::map(values))
            }
            ExprKind::Function(decl) => {
                // A named task expression gets a private scope holding its
                // own name, so `task fact(n) then give fact(n - 1); done`
                // can call itself without leaking `fact` outward.
                let closure = if decl.name.is_some() {
                    Environment::child(env)
                } else {
                    env.clone()
                };
                let function = Rc::new(Function {
                    decl: decl.clone(),
                    closure: closure.clone(),
                    source_name: self.source_name.clone(),
                });
                if let Some(name) = &decl.name {
                    closure
                        .borrow_mut()
                        .define(name.clone(), Value::Function(function.clone()));
                }
                Ok(Value::Function(function))
            }
        }
    }

    pub(crate) fn eval_binary(
        &self,
        op: BinaryOp,
        left: Value,
        right: Value,
        span: Span,
    ) -> OrinResult<Value> {
        match op {
            BinaryOp::Equal => Ok(Value::Bool(left == right)),
            BinaryOp::NotEqual => Ok(Value::Bool(left != right)),
            BinaryOp::Add => match (&left, &right) {
                (Value::Number(a), Value::Number(b)) => Ok(Value::Number(a + b)),
                (Value::Str(a), Value::Str(b)) => {
                    let mut text = String::with_capacity(a.len() + b.len());
                    text.push_str(a);
                    text.push_str(b);
                    Ok(Value::string(text))
                }
                (Value::List(a), Value::List(b)) => {
                    let mut items = a.borrow().clone();
                    items.extend(b.borrow().iter().cloned());
                    Ok(Value::list(items))
                }
                _ => Err(self.type_error(
                    span,
                    format!(
                        "cannot add a {} and a {}",
                        left.type_name(),
                        right.type_name()
                    ),
                )),
            },
            BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Remainder => {
                let (Some(a), Some(b)) = (left.as_number(), right.as_number()) else {
                    return Err(self.type_error(
                        span,
                        format!(
                            "cannot apply `{}` to a {} and a {}",
                            op.symbol(),
                            left.type_name(),
                            right.type_name()
                        ),
                    ));
                };
                match op {
                    BinaryOp::Sub => Ok(Value::Number(a - b)),
                    BinaryOp::Mul => Ok(Value::Number(a * b)),
                    BinaryOp::Div => {
                        if b == 0.0 {
                            Err(self.runtime_error(span, "division by zero"))
                        } else {
                            Ok(Value::Number(a / b))
                        }
                    }
                    BinaryOp::Remainder => {
                        if b == 0.0 {
                            Err(self.runtime_error(span, "remainder by zero"))
                        } else {
                            Ok(Value::Number(a % b))
                        }
                    }
                    _ => unreachable!(),
                }
            }
            BinaryOp::Less | BinaryOp::LessEqual | BinaryOp::Greater | BinaryOp::GreaterEqual => {
                match (&left, &right) {
                    (Value::Number(a), Value::Number(b)) => Ok(Value::Bool(match op {
                        BinaryOp::Less => a < b,
                        BinaryOp::LessEqual => a <= b,
                        BinaryOp::Greater => a > b,
                        BinaryOp::GreaterEqual => a >= b,
                        _ => unreachable!(),
                    })),
                    (Value::Str(a), Value::Str(b)) => Ok(Value::Bool(match op {
                        BinaryOp::Less => a < b,
                        BinaryOp::LessEqual => a <= b,
                        BinaryOp::Greater => a > b,
                        BinaryOp::GreaterEqual => a >= b,
                        _ => unreachable!(),
                    })),
                    _ => Err(self.type_error(
                        span,
                        format!(
                            "cannot compare a {} and a {} with `{}`",
                            left.type_name(),
                            right.type_name(),
                            op.symbol()
                        ),
                    )),
                }
            }
        }
    }

    /// Call any callable value: a user task or a host native function.
    pub fn call_value(&mut self, callee: Value, args: Vec<Value>, span: Span) -> OrinResult<Value> {
        if self.call_depth >= self.max_call_depth {
            return Err(self.limit_error(
                span,
                format!(
                    "call depth limit exceeded ({} nested calls)",
                    self.max_call_depth
                ),
            ));
        }

        match callee {
            Value::Function(function) => {
                if args.len() != function.decl.params.len() {
                    return Err(self.runtime_error(
                        span,
                        format!(
                            "function `{}` expects {} argument(s), got {}",
                            function.display_name(),
                            function.decl.params.len(),
                            args.len()
                        ),
                    ));
                }

                let caller_source = self.source_name.clone();
                let saved_source =
                    std::mem::replace(&mut self.source_name, function.source_name.clone());
                self.call_depth += 1;
                let result = self.exec_function(&function, args);
                self.call_depth -= 1;
                self.source_name = saved_source;

                match result {
                    Ok(value) => Ok(value),
                    Err(mut error) => {
                        error.trace.push(TraceFrame {
                            function: function.display_name(),
                            span: Some(span),
                            source_name: Some(caller_source),
                        });
                        Err(error)
                    }
                }
            }
            Value::Closure(_) => Err(self.type_error(
                span,
                "a bytecode function cannot be called by the tree-walking interpreter",
            )),
            Value::Native(native) => {
                if !native.arity.accepts(args.len()) {
                    return Err(self.runtime_error(
                        span,
                        format!(
                            "native function `{}` expects {}, got {}",
                            native.name,
                            native.arity.describe(),
                            args.len()
                        ),
                    ));
                }
                self.call_depth += 1;
                let callback = native.callback.clone();
                let result = callback(self, &args);
                self.call_depth -= 1;
                match result {
                    Ok(value) => Ok(value),
                    Err(mut error) => {
                        if error.span.is_none() {
                            error.span = Some(span);
                        }
                        if error.source_name.is_none() {
                            error.source_name = Some(self.source_name.clone());
                        }
                        Err(error)
                    }
                }
            }
            other => Err(self.type_error(span, format!("a {} is not callable", other.type_name()))),
        }
    }

    fn exec_function(&mut self, function: &Function, args: Vec<Value>) -> OrinResult<Value> {
        let call_env = Environment::child(&function.closure);
        for (name, value) in function.decl.params.iter().zip(args) {
            call_env.borrow_mut().define(name.clone(), value);
        }
        match self.eval_stmts(&function.decl.body, &call_env)? {
            Flow::Normal(value) => Ok(value),
            Flow::Return(value) => Ok(value),
            Flow::Break => Err(self.runtime_error(
                function.decl.span,
                format!(
                    "`break` escaped function `{}`; it can only break a loop",
                    function.display_name()
                ),
            )),
            Flow::Continue => Err(self.runtime_error(
                function.decl.span,
                format!(
                    "`continue` escaped function `{}`; it can only continue a loop",
                    function.display_name()
                ),
            )),
        }
    }

    /// Call a global task by name. This is the simplest embedding hook.
    pub fn call_global(&mut self, name: &str, args: Vec<Value>) -> OrinResult<Value> {
        let callee =
            self.globals.borrow().get(name).ok_or_else(|| {
                OrinError::new(ErrorKind::Name, format!("undefined name `{name}`"))
            })?;
        self.call_value(callee, args, Span::default())
    }

    fn assign_target(&mut self, target: &Expr, value: Value, env: &EnvRef) -> OrinResult<()> {
        match &target.kind {
            ExprKind::Variable(name) => {
                if env.borrow_mut().assign(name, value) {
                    Ok(())
                } else {
                    Err(self.name_error(
                        target.span,
                        format!("cannot assign to undefined name `{name}`"),
                    ))
                }
            }
            ExprKind::Index { object, index } => {
                let object = self.eval_expr(object, env)?;
                let index = self.eval_expr(index, env)?;
                self.set_index(object, index, value, target.span)
            }
            ExprKind::Field { object, name } => {
                let object = self.eval_expr(object, env)?;
                match object {
                    Value::Map(map) => {
                        map.borrow_mut().set(name.clone(), value);
                        Ok(())
                    }
                    other => Err(self.type_error(
                        target.span,
                        format!("only a map has fields; got a {}", other.type_name()),
                    )),
                }
            }
            _ => Err(self.runtime_error(
                target.span,
                "only a name, an index, or a field can be assigned to",
            )),
        }
    }

    pub(crate) fn get_index(&self, object: Value, index: Value, span: Span) -> OrinResult<Value> {
        match object {
            Value::List(items) => {
                let items = items.borrow();
                let index = self.index_position(&index, items.len(), span, "list")?;
                Ok(items[index].clone())
            }
            Value::Str(text) => {
                let count = text.chars().count();
                let index = self.index_position(&index, count, span, "string")?;
                Ok(Value::string(text.chars().nth(index).unwrap().to_string()))
            }
            Value::Map(map) => {
                let Some(key) = index.as_str() else {
                    return Err(self.type_error(
                        span,
                        format!("a map key must be a string, got a {}", index.type_name()),
                    ));
                };
                Ok(map.borrow().get_cloned(key).unwrap_or(Value::Nil))
            }
            other => Err(self.type_error(span, format!("cannot index a {}", other.type_name()))),
        }
    }

    pub(crate) fn set_index(
        &self,
        object: Value,
        index: Value,
        value: Value,
        span: Span,
    ) -> OrinResult<()> {
        match object {
            Value::List(items) => {
                let mut items = items.borrow_mut();
                let index = self.index_position(&index, items.len(), span, "list")?;
                items[index] = value;
                Ok(())
            }
            Value::Map(map) => {
                let Some(key) = index.as_str() else {
                    return Err(self.type_error(
                        span,
                        format!("a map key must be a string, got a {}", index.type_name()),
                    ));
                };
                map.borrow_mut().set(key.to_string(), value);
                Ok(())
            }
            Value::Str(_) => Err(self.runtime_error(span, "strings are immutable")),
            other => {
                Err(self.type_error(span, format!("cannot assign into a {}", other.type_name())))
            }
        }
    }

    fn index_position(
        &self,
        index: &Value,
        len: usize,
        span: Span,
        what: &str,
    ) -> OrinResult<usize> {
        let Some(number) = index.as_number() else {
            return Err(self.type_error(
                span,
                format!(
                    "a {what} index must be a number, got a {}",
                    index.type_name()
                ),
            ));
        };
        if !number.is_finite() || number.fract() != 0.0 {
            return Err(self.type_error(
                span,
                format!("a {what} index must be a whole number, got {number}"),
            ));
        }
        let mut position = number as i64;
        if position < 0 {
            position += len as i64;
        }
        if position < 0 || position as usize >= len {
            return Err(self.runtime_error(
                span,
                format!("{what} index {number} is out of range (length {len})"),
            ));
        }
        Ok(position as usize)
    }

    pub(crate) fn write_output(&mut self, text: &str) {
        match &mut self.output {
            Output::Stdout => {
                let _ = std::io::stdout().write_all(text.as_bytes());
            }
            Output::Buffer(buffer) => buffer.push_str(text),
            Output::Callback(callback) => callback(text),
        }
    }

    pub(crate) fn tick(&mut self, span: &Span) -> OrinResult<()> {
        self.steps += 1;
        if let Some(limit) = self.max_steps {
            if self.steps > limit {
                return Err(self.limit_error(*span, format!("step limit exceeded ({limit} steps)")));
            }
        }
        Ok(())
    }

    fn runtime_error(&self, span: Span, message: impl Into<String>) -> OrinError {
        OrinError::at(ErrorKind::Runtime, message, span).with_source(self.source_name.clone())
    }

    fn type_error(&self, span: Span, message: impl Into<String>) -> OrinError {
        OrinError::at(ErrorKind::Type, message, span).with_source(self.source_name.clone())
    }

    fn name_error(&self, span: Span, message: impl Into<String>) -> OrinError {
        OrinError::at(ErrorKind::Name, message, span).with_source(self.source_name.clone())
    }

    fn limit_error(&self, span: Span, message: impl Into<String>) -> OrinError {
        OrinError::at(ErrorKind::Limit, message, span).with_source(self.source_name.clone())
    }

    fn flow_error(&self, message: impl Into<String>) -> OrinError {
        OrinError::new(ErrorKind::Runtime, message).with_source(self.source_name.clone())
    }
}

impl Default for Interpreter {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorKind;

    fn run(source: &str) -> Result<String, OrinError> {
        run_with_limit(source, None)
    }

    fn run_with_limit(source: &str, limit: Option<u64>) -> Result<String, OrinError> {
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        if let Some(limit) = limit {
            interpreter.set_max_steps(limit);
        }
        interpreter.eval(source, "test.orin")?;
        Ok(interpreter.take_output())
    }

    #[test]
    fn arithmetic_and_print() {
        assert_eq!(run("print 1 + 2 * 3;").unwrap(), "7\n");
        assert_eq!(run("print (1 + 2) * 3;").unwrap(), "9\n");
        assert_eq!(run("print 10 / 4;").unwrap(), "2.5\n");
        assert_eq!(run("print 10 % 4;").unwrap(), "2\n");
    }

    #[test]
    fn strings_and_booleans() {
        assert_eq!(
            run(r#"print "a" + "b"; print true; print nil; print 1 < 2;"#).unwrap(),
            "ab\ntrue\nnil\ntrue\n"
        );
    }

    #[test]
    fn variables_and_scope() {
        let source = r#"
            var x = 1;
            if true {
                var x = 2;
                print x;
            }
            print x;
        "#;
        assert_eq!(run(source).unwrap(), "2\n1\n");
    }

    #[test]
    fn assignment_changes_the_nearest_binding() {
        let source = r#"
            var x = 1;
            if true {
                x => 2;
            }
            print x;
        "#;
        assert_eq!(run(source).unwrap(), "2\n");
    }

    #[test]
    fn while_loop_and_break_continue() {
        let source = r#"
            var i = 0;
            while i < 5 {
                i => i + 1;
                if i == 2 { continue; }
                if i == 4 { break; }
                print i;
            }
        "#;
        assert_eq!(run(source).unwrap(), "1\n3\n");
    }

    #[test]
    fn lists_and_maps() {
        let source = r#"
            var items = [10, 20, 30];
            items[0] => 11;
            print items;
            print items[-1];
            var person = {"name": "Ada", age: 36};
            print person.name;
            person.name => "Grace";
            print person["name"];
        "#;
        assert_eq!(run(source).unwrap(), "[11, 20, 30]\n30\nAda\nGrace\n");
    }

    #[test]
    fn equality_is_structural() {
        assert_eq!(
            run(r#"print [1, 2] == [1, 2]; print {"a": 1} == {a: 1};"#).unwrap(),
            "true\ntrue\n"
        );
    }

    #[test]
    fn short_circuit_skips_the_right_hand_side() {
        assert_eq!(
            run("print false and (1 / 0 == 0); print true or (1 / 0 == 0);").unwrap(),
            "false\ntrue\n"
        );
    }

    #[test]
    fn undefined_name_reports_a_name_error_with_a_span() {
        let err = run("print missing;").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Name);
        assert_eq!(err.span.unwrap().line, 1);
        assert!(err.message.contains("missing"));
    }

    #[test]
    fn division_by_zero_is_an_error() {
        let err = run("print 1 / 0;").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Runtime);
        assert!(err.message.contains("division by zero"));
    }

    #[test]
    fn list_index_out_of_range_is_an_error() {
        let err = run("print [1, 2][9];").unwrap_err();
        assert!(err.message.contains("out of range"));
    }

    #[test]
    fn step_limit_stops_an_infinite_loop() {
        let err = run_with_limit("while true { print 1; }", Some(50)).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Limit);
        assert!(err.message.contains("step limit"));
    }

    #[test]
    fn return_outside_a_function_is_an_error() {
        let err = run("return 1;").unwrap_err();
        assert!(err.message.contains("inside a function"));
    }

    #[test]
    fn break_outside_a_loop_is_an_error() {
        let err = run("break;").unwrap_err();
        assert!(err.message.contains("inside a loop"));
    }

    #[test]
    fn function_declaration_and_implicit_return() {
        let source = r#"
            fn add(a, b) {
                return a + b;
            }
            fn double(x) {
                x * 2;
            }
            print add(2, 3);
            print double(21);
        "#;
        assert_eq!(run(source).unwrap(), "5\n42\n");
    }

    #[test]
    fn closures_remember_their_environment() {
        let source = r#"
            fn make_counter(start) {
                var count = start;
                return fn() {
                    count => count + 1;
                    return count;
                };
            }

            var counter = make_counter(10);
            print counter();
            print counter();
            var other = make_counter(0);
            print other();
            print counter();
        "#;
        assert_eq!(run(source).unwrap(), "11\n12\n1\n13\n");
    }

    #[test]
    fn recursion_works() {
        let source = r#"
            fn fib(n) {
                if n < 2 { return n; }
                return fib(n - 1) + fib(n - 2);
            }
            print fib(10);
        "#;
        assert_eq!(run(source).unwrap(), "55\n");
    }

    #[test]
    fn named_function_expression_can_recurse_privately() {
        let source = r#"
            var fact = fn fact(n) {
                if n <= 1 { return 1; }
                return n * fact(n - 1);
            };
            print fact(5);
        "#;
        assert_eq!(run(source).unwrap(), "120\n");
    }

    #[test]
    fn for_in_iterates_lists_strings_and_map_keys() {
        let source = r#"
            var total = 0;
            for n in [1, 2, 3] { total => total + n; }
            print total;
            for ch in "abc" { print ch; }
            var m = {a: 1, b: 2};
            for key in m { print key; }
        "#;
        assert_eq!(run(source).unwrap(), "6\na\nb\nc\na\nb\n");
    }

    #[test]
    fn for_in_supports_break_and_continue() {
        let source = r#"
            var out = 0;
            for n in [1, 2, 3, 4] {
                if n == 2 { continue; }
                if n == 4 { break; }
                out => out + n;
            }
            print out;
        "#;
        assert_eq!(run(source).unwrap(), "4\n");
    }

    #[test]
    fn functions_are_values() {
        let source = r#"
            fn add(a, b) { return a + b; }
            var f = add;
            print f(2, 3);
        "#;
        assert_eq!(run(source).unwrap(), "5\n");
    }

    #[test]
    fn wrong_arity_is_reported_at_the_call() {
        let err = run("fn f(a) { return a; } f();").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Runtime);
        assert!(err.message.contains("expects 1 argument"));
        assert!(err.message.contains("got 0"));
        assert_eq!(err.span.unwrap().line, 1);
    }

    #[test]
    fn call_depth_is_limited() {
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        interpreter.set_max_call_depth(8);
        let err = interpreter
            .eval("fn f(n) { return f(n + 1); } f(0);", "test.orin")
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Limit);
        assert!(err.message.contains("call depth"));
    }

    #[test]
    fn errors_carry_a_call_stack() {
        let source = r#"
            fn a() { return b(); }
            fn b() { return 1 / 0; }
            a();
        "#;
        let err = run(source).unwrap_err();
        let names: Vec<&str> = err.trace.iter().map(|f| f.function.as_str()).collect();
        assert_eq!(names, vec!["b", "a"]);
        assert!(err.render(source).contains("in a"));
        assert!(err.render(source).contains("in b"));
    }

    #[test]
    fn host_native_functions_work() {
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        interpreter.register_native("double", Arity::Exact(1), |_, args| {
            Ok(Value::Number(args[0].as_number().unwrap() * 2.0))
        });
        interpreter.eval("print double(21);", "test.orin").unwrap();
        assert_eq!(interpreter.take_output(), "42\n");
    }

    #[test]
    fn native_errors_get_a_call_site() {
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        interpreter.register_native("boom", Arity::Exact(0), |_, _| {
            Err(OrinError::new(ErrorKind::Runtime, "boom!"))
        });
        let err = interpreter.eval("boom();", "test.orin").unwrap_err();
        assert_eq!(err.message, "boom!");
        assert_eq!(err.span.unwrap().line, 1);
    }

    #[test]
    fn string_values_round_trip_and_compare() {
        let source = r#"
            var a = "hello";
            var b = "hel" + "lo";
            print a == b;
            print a < "world";
            print len(a);
            print a[1];
            print slice(a, 1, -1);
        "#;
        assert_eq!(run(source).unwrap(), "true\ntrue\n5\ne\nell\n");
    }

    #[test]
    fn parentheses_are_optional_around_conditions() {
        assert_eq!(
            run("var x = 2; if (x > 1) { print \"yes\"; }").unwrap(),
            "yes\n"
        );
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("orin-test-{}-{name}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn loads_a_relative_module_and_hides_private_names() {
        let dir = temp_dir("relative");
        std::fs::write(
            dir.join("math.orin"),
            r#"
                print "loaded";
                fn square(x) { return x * x; }
                var pi = 3.14;
                var _secret = 1;
            "#,
        )
            .unwrap();
        let main = r#"
            use "./math.orin" as math;
            print math.square(5);
            print math.pi;
            print has(math, "_secret");
        "#;
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        interpreter
            .eval(main, &dir.join("main.orin").display().to_string())
            .unwrap();
        assert_eq!(interpreter.take_output(), "loaded\n25\n3.14\nfalse\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn modules_are_cached() {
        let dir = temp_dir("cache");
        std::fs::write(dir.join("m.orin"), "print \"loaded\"; var x = 1;").unwrap();
        let main = r#"
            use "./m.orin" as a;
            use "./m.orin" as b;
            print a.x + b.x;
        "#;
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        interpreter
            .eval(main, &dir.join("main.orin").display().to_string())
            .unwrap();
        assert_eq!(interpreter.take_output(), "loaded\n2\n");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn module_cycles_are_reported() {
        let dir = temp_dir("cycle");
        std::fs::write(dir.join("a.orin"), "use \"./b.orin\" as b; var a = 1;").unwrap();
        std::fs::write(dir.join("b.orin"), "use \"./a.orin\" as a; var b = 2;").unwrap();
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        let err = interpreter
            .eval(
                "use \"./a.orin\" as m;",
                &dir.join("main.orin").display().to_string(),
            )
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Module);
        assert!(err.message.contains("module cycle"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn host_modules_take_precedence() {
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        interpreter.register_module(
            "math",
            Value::map(vec![("pi".to_string(), Value::Number(3.5))]),
        );
        interpreter
            .eval("use \"math\" as m; print m.pi;", "test.orin")
            .unwrap();
        assert_eq!(interpreter.take_output(), "3.5\n");
    }

    #[test]
    fn errors_inside_modules_keep_the_module_source() {
        let dir = temp_dir("errors");
        std::fs::write(dir.join("bad.orin"), "var x = 1 / 0;").unwrap();
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        let err = interpreter
            .eval(
                "use \"./bad.orin\" as bad;",
                &dir.join("main.orin").display().to_string(),
            )
            .unwrap_err();
        let rendered = interpreter.render_error(&err);
        assert!(rendered.contains("division by zero"));
        assert!(rendered.contains("bad.orin"));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn eval_file_uses_the_file_as_its_source_name() {
        let dir = temp_dir("file");
        let path = dir.join("main.orin");
        std::fs::write(&path, "var x = 2; print x;").unwrap();
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        interpreter.eval_file(&path).unwrap();
        assert_eq!(interpreter.take_output(), "2\n");
        std::fs::remove_dir_all(dir).ok();
    }
}
