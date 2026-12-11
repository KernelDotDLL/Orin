//! A bytecode compiler and stack virtual machine.
//!
//! The tree-walker executes the AST directly. This backend first lowers the
//! AST to a flat list of instructions with jump targets and a constant pool.
//! Execution then becomes one loop: fetch instruction, change the stack,
//! repeat. That is the core idea behind CPython, the JVM, Lua, and V8.
//!
//! This VM keeps environments for variables and closures. It is therefore
//! not as fast as a slot-based VM, but it is much smaller and makes the
//! control-flow and call machinery easy to see. The book explains the next
//! optimization step: resolving locals to stack slots and capturing
//! upvalues.

use crate::ast::{BinaryOp, Expr, ExprKind, FunctionDecl, LogicalOp, Stmt, StmtKind, UnaryOp};
use crate::environment::{EnvRef, Environment};
use crate::error::{ErrorKind, OrinError, OrinResult, TraceFrame};
use crate::interpreter::Interpreter;
use crate::span::Span;
use crate::value::Value;
use std::rc::Rc;
// ----------------------------------------------------------------------
// Instructions and compiled functions
// ----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Instruction {
    Constant(u32),
    Nil,
    True,
    False,

    GetName(u32),
    SetName(u32),
    DefineName(u32),

    PushScope,
    PopScope,
    PopScopes(u16),

    Jump(u32),
    JumpIfFalse(u32),
    JumpIfTrue(u32),

    Pop,
    Truthy,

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
    Not,
    Negate,

    Print(u16),
    Call(u16),
    Return,

    BuildList(u16),
    BuildMap(u16),

    GetIndex,
    SetIndex,
    GetField(u32),
    SetField(u32),

    MakeClosure(u32),
    MakeNamedClosure(u32, u32),
    Import(u32),

    IterInit,
    IterLen,
    IterGet,
}

#[derive(Clone, Debug, Default)]
pub struct Chunk {
    pub code: Vec<Instruction>,
    pub constants: Vec<Value>,
    pub spans: Vec<Span>,
}

impl Chunk {
    fn emit(&mut self, instruction: Instruction, span: Span) -> usize {
        let index = self.code.len();
        self.code.push(instruction);
        self.spans.push(span);
        index
    }

    fn add_constant(&mut self, value: Value) -> u32 {
        let index = self.constants.len() as u32;
        self.constants.push(value);
        index
    }

    fn add_name(&mut self, name: &str) -> u32 {
        self.add_constant(Value::string(name))
    }

    fn patch_jump(&mut self, index: usize, target: usize) {
        match &mut self.code[index] {
            Instruction::Jump(slot)
            | Instruction::JumpIfFalse(slot)
            | Instruction::JumpIfTrue(slot) => *slot = target as u32,
            other => panic!("cannot patch a non-jump instruction: {other:?}"),
        }
    }

    fn constant_string(&self, index: u32) -> OrinResult<String> {
        match self.constants.get(index as usize) {
            Some(Value::Str(text)) => Ok(text.to_string()),
            _ => Err(OrinError::new(
                ErrorKind::Compile,
                format!("constant {index} is not a name"),
            )),
        }
    }
}

pub struct VmFunction {
    pub name: String,
    pub params: Vec<String>,
    pub chunk: Chunk,
    pub functions: Vec<Rc<VmFunction>>,
}

impl VmFunction {
    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            "<anonymous>"
        } else {
            &self.name
        }
    }

    fn arity(&self) -> usize {
        self.params.len()
    }
}

impl std::fmt::Debug for VmFunction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<vm fn {}>", self.display_name())
    }
}

pub struct VmClosure {
    pub function: Rc<VmFunction>,
    pub env: EnvRef,
}

impl std::fmt::Debug for VmClosure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<vm closure {}>", self.function.display_name())
    }
}

// ----------------------------------------------------------------------
// Compiler: AST -> instructions
// ----------------------------------------------------------------------

struct LoopContext {
    break_jumps: Vec<usize>,
    continue_jumps: Vec<usize>,
    scope_depth: usize,
    break_extra: u16,
}

struct Compiler<'a> {
    source_name: &'a str,
    function: VmFunction,
    scope_depth: usize,
    loops: Vec<LoopContext>,
    hidden: usize,
    in_function: bool,
}

impl<'a> Compiler<'a> {
    fn new(
        name: impl Into<String>,
        params: Vec<String>,
        source_name: &'a str,
        in_function: bool,
    ) -> Self {
        Self {
            source_name,
            function: VmFunction {
                name: name.into(),
                params,
                chunk: Chunk::default(),
                functions: Vec::new(),
            },
            scope_depth: 0,
            loops: Vec::new(),
            hidden: 0,
            in_function,
        }
    }

    fn compile_program(program: &[Stmt], source_name: &str) -> OrinResult<VmFunction> {
        let mut compiler = Compiler::new("<script>", Vec::new(), source_name, false);
        compiler.compile_stmts(program, true)?;
        compiler.emit(Instruction::Return, last_span(program));
        Ok(compiler.function)
    }

    fn compile_function(decl: &FunctionDecl, source_name: &str) -> OrinResult<VmFunction> {
        let name = decl
            .name
            .clone()
            .unwrap_or_else(|| "<anonymous>".to_string());
        let mut compiler = Compiler::new(name, decl.params.clone(), source_name, true);
        compiler.compile_stmts(&decl.body, true)?;
        compiler.emit(Instruction::Return, decl.span);
        Ok(compiler.function)
    }

    fn emit(&mut self, instruction: Instruction, span: Span) -> usize {
        self.function.chunk.emit(instruction, span)
    }

    fn position(&self) -> usize {
        self.function.chunk.code.len()
    }

    fn error(&self, span: Span, message: impl Into<String>) -> OrinError {
        OrinError::at(ErrorKind::Compile, message, span).with_source(self.source_name.to_string())
    }

    fn compile_stmts(&mut self, stmts: &[Stmt], want_last: bool) -> OrinResult<()> {
        if stmts.is_empty() {
            if want_last {
                self.emit(Instruction::Nil, Span::default());
            }
            return Ok(());
        }
        for (index, stmt) in stmts.iter().enumerate() {
            let want = want_last && index + 1 == stmts.len();
            self.compile_stmt(stmt, want)?;
        }
        Ok(())
    }

    fn compile_stmt(&mut self, stmt: &Stmt, want: bool) -> OrinResult<()> {
        match &stmt.kind {
            StmtKind::VarDecl { name, value } => {
                self.compile_expr(value)?;
                let name_index = self.function.chunk.add_name(name);
                self.emit(Instruction::DefineName(name_index), stmt.span);
                self.emit_nil_if(want, stmt.span);
            }
            StmtKind::Assign { target, value } => {
                match &target.kind {
                    ExprKind::Variable(name) => {
                        self.compile_expr(value)?;
                        let name_index = self.function.chunk.add_name(name);
                        self.emit(Instruction::SetName(name_index), stmt.span);
                    }
                    ExprKind::Index { object, index } => {
                        self.compile_expr(object)?;
                        self.compile_expr(index)?;
                        self.compile_expr(value)?;
                        self.emit(Instruction::SetIndex, stmt.span);
                    }
                    ExprKind::Field { object, name } => {
                        self.compile_expr(object)?;
                        self.compile_expr(value)?;
                        let name_index = self.function.chunk.add_name(name);
                        self.emit(Instruction::SetField(name_index), stmt.span);
                    }
                    _ => {
                        return Err(self.error(
                            target.span,
                            "only a name, an index, or a field can be assigned to",
                        ))
                    }
                }
                self.emit_nil_if(want, stmt.span);
            }
            StmtKind::Print(values) => {
                for value in values {
                    self.compile_expr(value)?;
                }
                if values.len() > u16::MAX as usize {
                    return Err(self.error(stmt.span, "too many values in one `print`"));
                }
                self.emit(Instruction::Print(values.len() as u16), stmt.span);
                self.emit_nil_if(want, stmt.span);
            }
            StmtKind::If {
                branches,
                otherwise,
            } => {
                self.compile_if(branches, otherwise.as_deref(), stmt.span)?;
                self.emit_nil_if(want, stmt.span);
            }
            StmtKind::While { condition, body } => {
                self.compile_while(condition, body, stmt.span)?;
                self.emit_nil_if(want, stmt.span);
            }
            StmtKind::ForIn {
                name,
                iterable,
                body,
            } => {
                self.compile_for(name, iterable, body, stmt.span)?;
                self.emit_nil_if(want, stmt.span);
            }
            StmtKind::FnDecl(decl) => {
                let nested = Compiler::compile_function(decl, self.source_name)?;
                let function_index = self.add_function(nested);
                self.emit(Instruction::MakeClosure(function_index), stmt.span);
                let name = decl
                    .name
                    .clone()
                    .ok_or_else(|| self.error(stmt.span, "a function declaration needs a name"))?;
                let name_index = self.function.chunk.add_name(&name);
                self.emit(Instruction::DefineName(name_index), stmt.span);
                self.emit_nil_if(want, stmt.span);
            }
            StmtKind::Return(value) => {
                if !self.in_function {
                    return Err(
                        self.error(stmt.span, "`return` can only be used inside a function")
                    );
                }
                match value {
                    Some(value) => self.compile_expr(value)?,
                    None => {
                        self.emit(Instruction::Nil, stmt.span);
                    }
                }
                self.emit(Instruction::Return, stmt.span);
            }
            StmtKind::Break => {
                let (pops, _) = self.loop_pops(true, stmt.span)?;
                if pops > 0 {
                    self.emit(Instruction::PopScopes(pops as u16), stmt.span);
                }
                let jump = self.emit(Instruction::Jump(0), stmt.span);
                self.loops.last_mut().unwrap().break_jumps.push(jump);
            }
            StmtKind::Continue => {
                let (pops, _) = self.loop_pops(false, stmt.span)?;
                if pops > 0 {
                    self.emit(Instruction::PopScopes(pops as u16), stmt.span);
                }
                let jump = self.emit(Instruction::Jump(0), stmt.span);
                self.loops.last_mut().unwrap().continue_jumps.push(jump);
            }
            StmtKind::Use { path, alias } => {
                let path_index = self.function.chunk.add_constant(Value::string(path));
                self.emit(Instruction::Import(path_index), stmt.span);
                let alias_index = self.function.chunk.add_name(alias);
                self.emit(Instruction::DefineName(alias_index), stmt.span);
                self.emit_nil_if(want, stmt.span);
            }
            StmtKind::Block(body) => {
                self.compile_block(body, stmt.span)?;
                self.emit_nil_if(want, stmt.span);
            }
            StmtKind::Expr(expr) => {
                self.compile_expr(expr)?;
                if !want {
                    self.emit(Instruction::Pop, expr.span);
                }
            }
        }
        Ok(())
    }

    fn emit_nil_if(&mut self, want: bool, span: Span) {
        if want {
            self.emit(Instruction::Nil, span);
        }
    }

    fn loop_pops(&self, is_break: bool, span: Span) -> OrinResult<(usize, u16)> {
        let Some(context) = self.loops.last() else {
            return Err(self.error(
                span,
                if is_break {
                    "`break` can only be used inside a loop"
                } else {
                    "`continue` can only be used inside a loop"
                },
            ));
        };
        let pops = self.scope_depth.saturating_sub(context.scope_depth);
        let extra = if is_break {
            context.break_extra as usize
        } else {
            0
        };
        let total = pops + extra;
        if total > u16::MAX as usize {
            return Err(self.error(span, "too many nested scopes in one jump"));
        }
        Ok((total, context.break_extra))
    }

    fn compile_if(
        &mut self,
        branches: &[(Expr, Vec<Stmt>)],
        otherwise: Option<&[Stmt]>,
        span: Span,
    ) -> OrinResult<()> {
        let mut end_jumps = Vec::new();
        for (condition, body) in branches {
            self.compile_expr(condition)?;
            let next = self.emit(Instruction::JumpIfFalse(0), span);
            self.compile_block(body, span)?;
            end_jumps.push(self.emit(Instruction::Jump(0), span));
            let target = self.position();
            self.function.chunk.patch_jump(next, target);
        }
        if let Some(body) = otherwise {
            self.compile_block(body, span)?;
        }
        let end = self.position();
        for jump in end_jumps {
            self.function.chunk.patch_jump(jump, end);
        }
        Ok(())
    }

    fn compile_while(&mut self, condition: &Expr, body: &[Stmt], span: Span) -> OrinResult<()> {
        let start = self.position();
        self.compile_expr(condition)?;
        let exit = self.emit(Instruction::JumpIfFalse(0), span);
        self.loops.push(LoopContext {
            break_jumps: Vec::new(),
            continue_jumps: Vec::new(),
            scope_depth: self.scope_depth,
            break_extra: 0,
        });
        self.compile_block(body, span)?;
        let context = self.loops.pop().unwrap();
        self.emit(Instruction::Jump(start as u32), span);
        let end = self.position();
        self.function.chunk.patch_jump(exit, end);
        for jump in context.break_jumps {
            self.function.chunk.patch_jump(jump, end);
        }
        for jump in context.continue_jumps {
            self.function.chunk.patch_jump(jump, start);
        }
        Ok(())
    }

    fn compile_for(
        &mut self,
        name: &str,
        iterable: &Expr,
        body: &[Stmt],
        span: Span,
    ) -> OrinResult<()> {
        self.emit(Instruction::PushScope, span);
        self.scope_depth += 1;
        let loop_scope = self.scope_depth;

        let counter = self.hidden;
        self.hidden += 1;
        let iter_name = format!("__orin_iter_{counter}");
        let index_name = format!("__orin_index_{counter}");

        self.compile_expr(iterable)?;
        self.emit(Instruction::IterInit, span);
        let iter_index = self.function.chunk.add_name(&iter_name);
        self.emit(Instruction::DefineName(iter_index), span);

        let zero = self.function.chunk.add_constant(Value::Number(0.0));
        self.emit(Instruction::Constant(zero), span);
        let index_index = self.function.chunk.add_name(&index_name);
        self.emit(Instruction::DefineName(index_index), span);

        let start = self.position();
        let idx = self.function.chunk.add_name(&index_name);
        self.emit(Instruction::GetName(idx), span);
        let iter = self.function.chunk.add_name(&iter_name);
        self.emit(Instruction::GetName(iter), span);
        self.emit(Instruction::IterLen, span);
        self.emit(Instruction::Less, span);
        let exit = self.emit(Instruction::JumpIfFalse(0), span);

        let iter = self.function.chunk.add_name(&iter_name);
        self.emit(Instruction::GetName(iter), span);
        let idx = self.function.chunk.add_name(&index_name);
        self.emit(Instruction::GetName(idx), span);
        self.emit(Instruction::IterGet, span);
        // Each iteration gets its own scope for the loop variable, so a
        // closure created in the body captures that iteration's binding.
        self.emit(Instruction::PushScope, span);
        self.scope_depth += 1;
        let loop_name_index = self.function.chunk.add_name(name);
        self.emit(Instruction::DefineName(loop_name_index), span);

        self.loops.push(LoopContext {
            break_jumps: Vec::new(),
            continue_jumps: Vec::new(),
            scope_depth: loop_scope,
            break_extra: 1,
        });
        self.compile_block(body, span)?;
        self.emit(Instruction::PopScope, span);
        self.scope_depth -= 1;
        let context = self.loops.pop().unwrap();

        let increment = self.position();
        let idx = self.function.chunk.add_name(&index_name);
        self.emit(Instruction::GetName(idx), span);
        let one = self.function.chunk.add_constant(Value::Number(1.0));
        self.emit(Instruction::Constant(one), span);
        self.emit(Instruction::Add, span);
        let idx = self.function.chunk.add_name(&index_name);
        self.emit(Instruction::SetName(idx), span);
        self.emit(Instruction::Jump(start as u32), span);

        let cleanup = self.position();
        self.emit(Instruction::PopScope, span);
        self.scope_depth -= 1;
        let end = self.position();

        self.function.chunk.patch_jump(exit, cleanup);
        for jump in context.break_jumps {
            self.function.chunk.patch_jump(jump, end);
        }
        for jump in context.continue_jumps {
            self.function.chunk.patch_jump(jump, increment);
        }
        Ok(())
    }

    fn compile_block(&mut self, body: &[Stmt], span: Span) -> OrinResult<()> {
        self.emit(Instruction::PushScope, span);
        self.scope_depth += 1;
        self.compile_stmts(body, false)?;
        self.emit(Instruction::PopScope, span);
        self.scope_depth -= 1;
        Ok(())
    }

    fn compile_expr(&mut self, expr: &Expr) -> OrinResult<()> {
        match &expr.kind {
            ExprKind::Number(value) => {
                let index = self.function.chunk.add_constant(Value::Number(*value));
                self.emit(Instruction::Constant(index), expr.span);
            }
            ExprKind::Str(value) => {
                let index = self
                    .function
                    .chunk
                    .add_constant(Value::string(value.clone()));
                self.emit(Instruction::Constant(index), expr.span);
            }
            ExprKind::Bool(value) => {
                self.emit(
                    if *value {
                        Instruction::True
                    } else {
                        Instruction::False
                    },
                    expr.span,
                );
            }
            ExprKind::Nil => {
                self.emit(Instruction::Nil, expr.span);
            }
            ExprKind::Variable(name) => {
                let index = self.function.chunk.add_name(name);
                self.emit(Instruction::GetName(index), expr.span);
            }
            ExprKind::Unary { op, expr: inner } => {
                self.compile_expr(inner)?;
                self.emit(
                    match op {
                        UnaryOp::Negate => Instruction::Negate,
                        UnaryOp::Not => Instruction::Not,
                    },
                    expr.span,
                );
            }
            ExprKind::Binary { op, left, right } => {
                self.compile_expr(left)?;
                self.compile_expr(right)?;
                self.emit(binary_instruction(*op), expr.span);
            }
            ExprKind::Logical { op, left, right } => match op {
                LogicalOp::And => {
                    self.compile_expr(left)?;
                    let false_jump = self.emit(Instruction::JumpIfFalse(0), expr.span);
                    self.compile_expr(right)?;
                    self.emit(Instruction::Truthy, expr.span);
                    let end_jump = self.emit(Instruction::Jump(0), expr.span);
                    let false_target = self.position();
                    self.function.chunk.patch_jump(false_jump, false_target);
                    self.emit(Instruction::False, expr.span);
                    let end = self.position();
                    self.function.chunk.patch_jump(end_jump, end);
                }
                LogicalOp::Or => {
                    self.compile_expr(left)?;
                    let true_jump = self.emit(Instruction::JumpIfTrue(0), expr.span);
                    self.compile_expr(right)?;
                    self.emit(Instruction::Truthy, expr.span);
                    let end_jump = self.emit(Instruction::Jump(0), expr.span);
                    let true_target = self.position();
                    self.function.chunk.patch_jump(true_jump, true_target);
                    self.emit(Instruction::True, expr.span);
                    let end = self.position();
                    self.function.chunk.patch_jump(end_jump, end);
                }
            },
            ExprKind::Call { callee, args } => {
                self.compile_expr(callee)?;
                for arg in args {
                    self.compile_expr(arg)?;
                }
                if args.len() > u16::MAX as usize {
                    return Err(self.error(expr.span, "too many arguments in one call"));
                }
                self.emit(Instruction::Call(args.len() as u16), expr.span);
            }
            ExprKind::Index { object, index } => {
                self.compile_expr(object)?;
                self.compile_expr(index)?;
                self.emit(Instruction::GetIndex, expr.span);
            }
            ExprKind::Field { object, name } => {
                self.compile_expr(object)?;
                let name_index = self.function.chunk.add_name(name);
                self.emit(Instruction::GetField(name_index), expr.span);
            }
            ExprKind::List(items) => {
                for item in items {
                    self.compile_expr(item)?;
                }
                if items.len() > u16::MAX as usize {
                    return Err(self.error(expr.span, "too many items in one list"));
                }
                self.emit(Instruction::BuildList(items.len() as u16), expr.span);
            }
            ExprKind::Map(entries) => {
                for (key, value) in entries {
                    let key_index = self.function.chunk.add_constant(Value::string(key.clone()));
                    self.emit(Instruction::Constant(key_index), expr.span);
                    self.compile_expr(value)?;
                }
                if entries.len() > u16::MAX as usize {
                    return Err(self.error(expr.span, "too many entries in one map"));
                }
                self.emit(Instruction::BuildMap(entries.len() as u16), expr.span);
            }
            ExprKind::Function(decl) => {
                let nested = Compiler::compile_function(decl, self.source_name)?;
                let function_index = self.add_function(nested);
                if let Some(name) = &decl.name {
                    let name_index = self.function.chunk.add_name(name);
                    self.emit(
                        Instruction::MakeNamedClosure(function_index, name_index),
                        expr.span,
                    );
                } else {
                    self.emit(Instruction::MakeClosure(function_index), expr.span);
                }
            }
        }
        Ok(())
    }

    fn add_function(&mut self, function: VmFunction) -> u32 {
        let index = self.function.functions.len() as u32;
        self.function.functions.push(Rc::new(function));
        index
    }
}

fn binary_instruction(op: BinaryOp) -> Instruction {
    match op {
        BinaryOp::Add => Instruction::Add,
        BinaryOp::Sub => Instruction::Sub,
        BinaryOp::Mul => Instruction::Mul,
        BinaryOp::Div => Instruction::Div,
        BinaryOp::Remainder => Instruction::Remainder,
        BinaryOp::Equal => Instruction::Equal,
        BinaryOp::NotEqual => Instruction::NotEqual,
        BinaryOp::Less => Instruction::Less,
        BinaryOp::LessEqual => Instruction::LessEqual,
        BinaryOp::Greater => Instruction::Greater,
        BinaryOp::GreaterEqual => Instruction::GreaterEqual,
    }
}

fn last_span(program: &[Stmt]) -> Span {
    program.last().map(|stmt| stmt.span).unwrap_or_default()
}

// ----------------------------------------------------------------------
// The VM
// ----------------------------------------------------------------------

struct Frame {
    closure: Rc<VmClosure>,
    ip: usize,
    env: EnvRef,
    call_span: Option<Span>,
}

pub struct Vm {
    interpreter: Interpreter,
    stack: Vec<Value>,
    frames: Vec<Frame>,
}

impl Vm {
    pub fn new(interpreter: Interpreter) -> Self {
        Self {
            interpreter,
            stack: Vec::new(),
            frames: Vec::new(),
        }
    }

    pub fn interpreter(&self) -> &Interpreter {
        &self.interpreter
    }

    pub fn interpreter_mut(&mut self) -> &mut Interpreter {
        &mut self.interpreter
    }

    pub fn into_interpreter(self) -> Interpreter {
        self.interpreter
    }

    pub fn take_output(&mut self) -> String {
        self.interpreter.take_output()
    }

    pub fn render_error(&self, error: &OrinError) -> String {
        self.interpreter.render_error(error)
    }

    pub fn eval(&mut self, source: &str, source_name: &str) -> OrinResult<Value> {
        self.interpreter.begin_source(source, source_name);
        self.stack.clear();
        self.frames.clear();

        let program = crate::parse(source, source_name)?;
        let function = Compiler::compile_program(&program, source_name)?;
        let globals = self.interpreter.globals();
        let closure = Rc::new(VmClosure {
            function: Rc::new(function),
            env: globals.clone(),
        });
        self.frames.push(Frame {
            closure,
            ip: 0,
            env: globals,
            call_span: None,
        });
        self.run()
    }

    fn run(&mut self) -> OrinResult<Value> {
        match self.run_loop() {
            Ok(value) => Ok(value),
            Err(mut error) => {
                self.decorate_error(&mut error);
                Err(error)
            }
        }
    }

    fn decorate_error(&self, error: &mut OrinError) {
        let source_name = error.source_name.clone();
        for frame in self
            .frames
            .iter()
            .rev()
            .take(self.frames.len().saturating_sub(1))
        {
            error.trace.push(TraceFrame {
                function: frame.closure.function.display_name().to_string(),
                span: frame.call_span,
                source_name: source_name.clone(),
            });
        }
    }

    fn run_loop(&mut self) -> OrinResult<Value> {
        loop {
            if self.frames.is_empty() {
                return Ok(Value::Nil);
            }
            let frame_index = self.frames.len() - 1;
            let function = self.frames[frame_index].closure.function.clone();
            let ip = self.frames[frame_index].ip;
            if ip >= function.chunk.code.len() {
                return Err(self.error(
                    function.chunk.spans.last().copied().unwrap_or_default(),
                    "instruction pointer ran past the end of the function",
                ));
            }
            let instruction = function.chunk.code[ip];
            let span = function.chunk.spans[ip];
            self.interpreter.tick(&span)?;
            self.frames[frame_index].ip += 1;

            match instruction {
                Instruction::Constant(index) => {
                    let value = function
                        .chunk
                        .constants
                        .get(index as usize)
                        .cloned()
                        .ok_or_else(|| self.error(span, "bad constant index"))?;
                    self.stack.push(value);
                }
                Instruction::Nil => self.stack.push(Value::Nil),
                Instruction::True => self.stack.push(Value::Bool(true)),
                Instruction::False => self.stack.push(Value::Bool(false)),
                Instruction::GetName(index) => {
                    let name = function.chunk.constant_string(index)?;
                    let env = self.frames[frame_index].env.clone();
                    let value = env
                        .borrow()
                        .get(&name)
                        .ok_or_else(|| self.name_error(span, format!("undefined name `{name}`")))?;
                    self.stack.push(value);
                }
                Instruction::SetName(index) => {
                    let name = function.chunk.constant_string(index)?;
                    let value = self.pop(span)?;
                    let env = self.frames[frame_index].env.clone();
                    if !env.borrow_mut().assign(&name, value) {
                        return Err(self.name_error(
                            span,
                            format!("cannot assign to undefined name `{name}`"),
                        ));
                    }
                }
                Instruction::DefineName(index) => {
                    let name = function.chunk.constant_string(index)?;
                    let value = self.pop(span)?;
                    self.frames[frame_index]
                        .env
                        .borrow_mut()
                        .define(name, value);
                }
                Instruction::PushScope => {
                    let current = self.frames[frame_index].env.clone();
                    self.frames[frame_index].env = Environment::child(&current);
                }
                Instruction::PopScope => {
                    let current = self.frames[frame_index].env.clone();
                    let parent = current
                        .borrow()
                        .parent()
                        .ok_or_else(|| self.error(span, "internal error: no scope to pop"))?;
                    self.frames[frame_index].env = parent;
                }
                Instruction::PopScopes(count) => {
                    for _ in 0..count {
                        let current = self.frames[frame_index].env.clone();
                        let parent = current
                            .borrow()
                            .parent()
                            .ok_or_else(|| self.error(span, "internal error: no scope to pop"))?;
                        self.frames[frame_index].env = parent;
                    }
                }
                Instruction::Jump(target) => {
                    self.frames[frame_index].ip = target as usize;
                }
                Instruction::JumpIfFalse(target) => {
                    let value = self.pop(span)?;
                    if !value.is_truthy() {
                        self.frames[frame_index].ip = target as usize;
                    }
                }
                Instruction::JumpIfTrue(target) => {
                    let value = self.pop(span)?;
                    if value.is_truthy() {
                        self.frames[frame_index].ip = target as usize;
                    }
                }
                Instruction::Pop => {
                    self.pop(span)?;
                }
                Instruction::Truthy => {
                    let value = self.pop(span)?;
                    self.stack.push(Value::Bool(value.is_truthy()));
                }
                Instruction::Add
                | Instruction::Sub
                | Instruction::Mul
                | Instruction::Div
                | Instruction::Remainder
                | Instruction::Equal
                | Instruction::NotEqual
                | Instruction::Less
                | Instruction::LessEqual
                | Instruction::Greater
                | Instruction::GreaterEqual => {
                    let right = self.pop(span)?;
                    let left = self.pop(span)?;
                    let value =
                        self.interpreter
                            .eval_binary(binary_op(instruction), left, right, span)?;
                    self.stack.push(value);
                }
                Instruction::Not => {
                    let value = self.pop(span)?;
                    self.stack.push(Value::Bool(!value.is_truthy()));
                }
                Instruction::Negate => {
                    let value = self.pop(span)?;
                    match value.as_number() {
                        Some(number) => self.stack.push(Value::Number(-number)),
                        None => {
                            return Err(self.type_error(
                                span,
                                format!("cannot negate a {}", value.type_name()),
                            ))
                        }
                    }
                }
                Instruction::Print(count) => {
                    let values = self.pop_values(count as usize, span)?;
                    let mut text = values
                        .iter()
                        .map(Value::display)
                        .collect::<Vec<_>>()
                        .join(" ");
                    text.push('\n');
                    self.interpreter.write_output(&text);
                }
                Instruction::Call(argument_count) => {
                    let arguments = self.pop_values(argument_count as usize, span)?;
                    let callee = self.pop(span)?;
                    self.call_value(callee, arguments, span)?;
                }
                Instruction::Return => {
                    let value = self.stack.pop().unwrap_or(Value::Nil);
                    self.frames.pop();
                    if self.frames.is_empty() {
                        return Ok(value);
                    }
                    self.stack.push(value);
                }
                Instruction::BuildList(count) => {
                    let values = self.pop_values(count as usize, span)?;
                    self.stack.push(Value::list(values));
                }
                Instruction::BuildMap(count) => {
                    let values = self.pop_values((count as usize) * 2, span)?;
                    let mut entries = Vec::with_capacity(count as usize);
                    let mut values = values.into_iter();
                    while let (Some(key), Some(value)) = (values.next(), values.next()) {
                        let key = match key {
                            Value::Str(text) => text.to_string(),
                            other => {
                                return Err(self.type_error(
                                    span,
                                    format!(
                                        "a map key must be a string, got a {}",
                                        other.type_name()
                                    ),
                                ))
                            }
                        };
                        entries.push((key, value));
                    }
                    self.stack.push(Value::map(entries));
                }
                Instruction::GetIndex => {
                    let index = self.pop(span)?;
                    let object = self.pop(span)?;
                    let value = self.interpreter.get_index(object, index, span)?;
                    self.stack.push(value);
                }
                Instruction::SetIndex => {
                    let value = self.pop(span)?;
                    let index = self.pop(span)?;
                    let object = self.pop(span)?;
                    self.interpreter.set_index(object, index, value, span)?;
                }
                Instruction::GetField(index) => {
                    let name = function.chunk.constant_string(index)?;
                    let object = self.pop(span)?;
                    match object {
                        Value::Map(map) => match map.borrow().get_cloned(&name) {
                            Some(value) => self.stack.push(value),
                            None => {
                                return Err(
                                    self.runtime_error(span, format!("map has no field `{name}`"))
                                )
                            }
                        },
                        other => {
                            return Err(self.type_error(
                                span,
                                format!("only a map has fields; got a {}", other.type_name()),
                            ))
                        }
                    }
                }
                Instruction::SetField(index) => {
                    let name = function.chunk.constant_string(index)?;
                    let value = self.pop(span)?;
                    let object = self.pop(span)?;
                    match object {
                        Value::Map(map) => {
                            map.borrow_mut().set(name, value);
                        }
                        other => {
                            return Err(self.type_error(
                                span,
                                format!("only a map has fields; got a {}", other.type_name()),
                            ))
                        }
                    }
                }
                Instruction::MakeClosure(index) => {
                    let function = self.frames[frame_index]
                        .closure
                        .function
                        .functions
                        .get(index as usize)
                        .cloned()
                        .ok_or_else(|| self.error(span, "bad function index"))?;
                    let env = self.frames[frame_index].env.clone();
                    self.stack
                        .push(Value::Closure(Rc::new(VmClosure { function, env })));
                }
                Instruction::MakeNamedClosure(index, name_index) => {
                    let function = self.frames[frame_index]
                        .closure
                        .function
                        .functions
                        .get(index as usize)
                        .cloned()
                        .ok_or_else(|| self.error(span, "bad function index"))?;
                    let name = function.chunk.constant_string(name_index)?;
                    let parent = self.frames[frame_index].env.clone();
                    let env = Environment::child(&parent);
                    let closure = Rc::new(VmClosure {
                        function,
                        env: env.clone(),
                    });
                    env.borrow_mut()
                        .define(name, Value::Closure(closure.clone()));
                    self.stack.push(Value::Closure(closure));
                }
                Instruction::Import(index) => {
                    let path = function.chunk.constant_string(index)?;
                    let module = self.interpreter.load_module(&path, span)?;
                    self.stack.push(module);
                }
                Instruction::IterInit => {
                    let value = self.pop(span)?;
                    let items = match value {
                        Value::List(items) => items.borrow().clone(),
                        Value::Str(text) => text
                            .chars()
                            .map(|ch| Value::string(ch.to_string()))
                            .collect(),
                        Value::Map(map) => {
                            map.borrow().keys().into_iter().map(Value::string).collect()
                        }
                        other => {
                            return Err(self.type_error(
                                span,
                                format!("cannot iterate over a {}", other.type_name()),
                            ))
                        }
                    };
                    self.stack.push(Value::list(items));
                }
                Instruction::IterLen => {
                    let value = self.pop(span)?;
                    match value {
                        Value::List(items) => {
                            self.stack.push(Value::Number(items.borrow().len() as f64))
                        }
                        other => {
                            return Err(self.error(
                                span,
                                format!("internal error: IterLen on a {}", other.type_name()),
                            ))
                        }
                    }
                }
                Instruction::IterGet => {
                    let index = self.pop(span)?;
                    let value = self.pop(span)?;
                    let Value::List(items) = value else {
                        return Err(self.error(span, "internal error: IterGet on a non-list"));
                    };
                    let Some(number) = index.as_number() else {
                        return Err(self.type_error(span, "iteration index is not a number"));
                    };
                    let items = items.borrow();
                    let position = number as usize;
                    let Some(item) = items.get(position) else {
                        return Err(
                            self.error(span, "internal error: iteration index out of range")
                        );
                    };
                    self.stack.push(item.clone());
                }
            }
        }
    }

    fn call_value(&mut self, callee: Value, arguments: Vec<Value>, span: Span) -> OrinResult<()> {
        match callee {
            Value::Closure(closure) => {
                if arguments.len() != closure.function.arity() {
                    return Err(self.runtime_error(
                        span,
                        format!(
                            "function `{}` expects {} argument(s), got {}",
                            closure.function.display_name(),
                            closure.function.arity(),
                            arguments.len()
                        ),
                    ));
                }
                if self.frames.len().saturating_sub(1) >= self.interpreter.max_call_depth() {
                    return Err(self.limit_error(
                        span,
                        format!(
                            "call depth limit exceeded ({} nested calls)",
                            self.interpreter.max_call_depth()
                        ),
                    ));
                }
                let env = Environment::child(&closure.env);
                for (name, value) in closure.function.params.iter().zip(arguments) {
                    env.borrow_mut().define(name.clone(), value);
                }
                self.frames.push(Frame {
                    closure,
                    ip: 0,
                    env,
                    call_span: Some(span),
                });
                Ok(())
            }
            other => {
                let value = self.interpreter.call_value(other, arguments, span)?;
                self.stack.push(value);
                Ok(())
            }
        }
    }

    fn pop(&mut self, span: Span) -> OrinResult<Value> {
        self.stack
            .pop()
            .ok_or_else(|| self.error(span, "internal error: value stack underflow"))
    }

    fn pop_values(&mut self, count: usize, span: Span) -> OrinResult<Vec<Value>> {
        if self.stack.len() < count {
            return Err(self.error(span, "internal error: value stack underflow"));
        }
        Ok(self.stack.split_off(self.stack.len() - count))
    }

    fn error(&self, span: Span, message: impl Into<String>) -> OrinError {
        OrinError::at(ErrorKind::Runtime, message, span)
            .with_source(self.interpreter.current_source_name().to_string())
    }

    fn runtime_error(&self, span: Span, message: impl Into<String>) -> OrinError {
        self.error(span, message)
    }

    fn type_error(&self, span: Span, message: impl Into<String>) -> OrinError {
        OrinError::at(ErrorKind::Type, message, span)
            .with_source(self.interpreter.current_source_name().to_string())
    }

    fn name_error(&self, span: Span, message: impl Into<String>) -> OrinError {
        OrinError::at(ErrorKind::Name, message, span)
            .with_source(self.interpreter.current_source_name().to_string())
    }

    fn limit_error(&self, span: Span, message: impl Into<String>) -> OrinError {
        OrinError::at(ErrorKind::Limit, message, span)
            .with_source(self.interpreter.current_source_name().to_string())
    }
}

fn binary_op(instruction: Instruction) -> BinaryOp {
    match instruction {
        Instruction::Add => BinaryOp::Add,
        Instruction::Sub => BinaryOp::Sub,
        Instruction::Mul => BinaryOp::Mul,
        Instruction::Div => BinaryOp::Div,
        Instruction::Remainder => BinaryOp::Remainder,
        Instruction::Equal => BinaryOp::Equal,
        Instruction::NotEqual => BinaryOp::NotEqual,
        Instruction::Less => BinaryOp::Less,
        Instruction::LessEqual => BinaryOp::LessEqual,
        Instruction::Greater => BinaryOp::Greater,
        Instruction::GreaterEqual => BinaryOp::GreaterEqual,
        _ => unreachable!("not a binary instruction"),
    }
}

// ----------------------------------------------------------------------
// Disassembler
// ----------------------------------------------------------------------

pub fn disassemble(source: &str, source_name: &str) -> OrinResult<String> {
    let program = crate::parse(source, source_name)?;
    let function = Compiler::compile_program(&program, source_name)?;
    let mut output = String::new();
    write_function(&function, 0, &mut output);
    Ok(output)
}

fn write_function(function: &VmFunction, depth: usize, out: &mut String) {
    let indent = "  ".repeat(depth);
    out.push_str(&format!(
        "{indent}== fn {} ({} parameter(s)) ==\n",
        function.display_name(),
        function.arity()
    ));
    for (index, instruction) in function.chunk.code.iter().enumerate() {
        let span = function.chunk.spans[index];
        out.push_str(&format!(
            "{indent}{index:04}  {:<30} ; {}:{}\n",
            instruction_text(instruction, &function.chunk),
            span.line,
            span.column
        ));
    }
    for nested in &function.functions {
        out.push('\n');
        write_function(nested, depth + 1, out);
    }
}

fn instruction_text(instruction: &Instruction, chunk: &Chunk) -> String {
    let name = |index: u32| {
        chunk
            .constants
            .get(index as usize)
            .map(Value::display)
            .unwrap_or_else(|| format!("<bad constant {index}>"))
    };
    match instruction {
        Instruction::Constant(index) => format!("Constant {index} ({})", name(*index)),
        Instruction::GetName(index) => format!("GetName {index} ({})", name(*index)),
        Instruction::SetName(index) => format!("SetName {index} ({})", name(*index)),
        Instruction::DefineName(index) => format!("DefineName {index} ({})", name(*index)),
        Instruction::Jump(target) => format!("Jump {target}"),
        Instruction::JumpIfFalse(target) => format!("JumpIfFalse {target}"),
        Instruction::JumpIfTrue(target) => format!("JumpIfTrue {target}"),
        Instruction::PopScopes(count) => format!("PopScopes {count}"),
        Instruction::Print(count) => format!("Print {count}"),
        Instruction::Call(count) => format!("Call {count}"),
        Instruction::BuildList(count) => format!("BuildList {count}"),
        Instruction::BuildMap(count) => format!("BuildMap {count}"),
        Instruction::GetField(index) => format!("GetField {index} ({})", name(*index)),
        Instruction::SetField(index) => format!("SetField {index} ({})", name(*index)),
        Instruction::MakeClosure(index) => format!("MakeClosure {index}"),
        Instruction::MakeNamedClosure(index, name_index) => {
            format!("MakeNamedClosure {index} ({})", name(*name_index))
        }
        Instruction::Import(index) => format!("Import {index} ({})", name(*index)),
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interpreter::Output;

    fn run_vm(source: &str) -> Result<(String, Value), OrinError> {
        let interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        let mut vm = Vm::new(interpreter);
        let value = vm.eval(source, "test.orin")?;
        Ok((vm.take_output(), value))
    }

    fn run_tree(source: &str) -> Result<(String, Value), OrinError> {
        let mut interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        let value = interpreter.eval(source, "test.orin")?;
        Ok((interpreter.take_output(), value))
    }

    fn compare(source: &str) {
        let tree = run_tree(source).unwrap();
        let vm = run_vm(source).unwrap();
        assert_eq!(tree.0, vm.0, "output mismatch for:\n{source}");
        assert_eq!(tree.1, vm.1, "result mismatch for:\n{source}");
    }

    #[test]
    fn conformance_arithmetic_and_variables() {
        compare("var x = 1 + 2 * 3; print x; x => x + 1; x;");
    }

    #[test]
    fn conformance_conditionals_and_loops() {
        compare(
            r#"
            var total = 0;
            var i = 0;
            while i < 5 {
                i => i + 1;
                if i == 2 { continue; }
                if i == 4 { break; }
                total => total + i;
            }
            print total;
        "#,
        );
    }

    #[test]
    fn conformance_functions_and_closures() {
        compare(
            r#"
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
        "#,
        );
    }

    #[test]
    fn conformance_recursion() {
        compare(
            r#"
            fn fib(n) {
                if n < 2 { return n; }
                return fib(n - 1) + fib(n - 2);
            }
            print fib(10);
        "#,
        );
    }

    #[test]
    fn conformance_collections_and_for() {
        compare(
            r#"
            var items = [1, 2, 3];
            var total = 0;
            for n in items { total => total + n; }
            print total;
            for ch in "abc" { print ch; }
            var m = {a: 1, b: 2};
            for key in m { print key, m[key]; }
        "#,
        );
    }

    #[test]
    fn conformance_loop_closures_capture_each_iteration() {
        compare(
            r#"
            var fns = [];
            for i in [1, 2, 3] {
                push(fns, fn() { return i; });
            }
            print fns[0](), fns[1](), fns[2]();
        "#,
        );
    }

    #[test]
    fn conformance_nested_loops_and_break() {
        compare(
            r#"
            var total = 0;
            for i in [1, 2, 3] {
                for j in [1, 2, 3] {
                    if j == 2 { break; }
                    total => total + i;
                }
            }
            print total;
        "#,
        );
    }

    #[test]
    fn conformance_return_inside_loop() {
        compare(
            r#"
            fn find(items, target) {
                for item in items {
                    if item == target { return item; }
                }
                return nil;
            }
            print find([1, 2, 3], 2);
            print find([1, 2, 3], 9);
        "#,
        );
    }

    #[test]
    fn conformance_short_circuit() {
        compare("print false and (1 / 0 == 0); print true or (1 / 0 == 0);");
    }

    #[test]
    fn vm_reports_division_by_zero() {
        let err = run_vm("print 1 / 0;").unwrap_err();
        assert_eq!(err.kind, ErrorKind::Runtime);
        assert!(err.message.contains("division by zero"));
    }

    #[test]
    fn vm_errors_carry_a_call_stack() {
        let err = run_vm("fn a() { return b(); } fn b() { return 1 / 0; } a();").unwrap_err();
        let names: Vec<&str> = err
            .trace
            .iter()
            .map(|frame| frame.function.as_str())
            .collect();
        assert_eq!(names, vec!["b", "a"]);
    }

    #[test]
    fn vm_respects_the_step_limit() {
        let interpreter = Interpreter::with_output(Output::Buffer(String::new()));
        let mut vm = Vm::new(interpreter);
        vm.interpreter_mut().set_max_steps(50);
        let err = vm
            .eval("while true { var x = 1; }", "test.orin")
            .unwrap_err();
        assert_eq!(err.kind, ErrorKind::Limit);
    }

    #[test]
    fn disassembly_mentions_key_instructions() {
        let text = disassemble("var x = 1; print x;", "test.orin").unwrap();
        assert!(text.contains("DefineName"));
        assert!(text.contains("Print"));
        assert!(text.contains("Return"));
    }
}
