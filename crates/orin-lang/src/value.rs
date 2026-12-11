//! Runtime values and environments.
//!
//! The AST is *syntax*: what the program says. A `Value` is *data*: what the
//! program has at run time. Keeping them separate is what lets the same
//! function body run many times with different values.

use crate::ast::{FunctionDecl, Stmt};
use crate::environment::Environment;
use crate::error::{OrinError, OrinResult};
use crate::interpreter::Interpreter;
use crate::vm::VmClosure;
use std::cell::RefCell;
use std::fmt;
use std::rc::Rc;
// ----------------------------------------------------------------------
// Arity: how many arguments a function accepts
// ----------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arity {
    Exact(usize),
    AtLeast(usize),
    Any,
}

impl Arity {
    pub fn accepts(self, count: usize) -> bool {
        match self {
            Arity::Exact(n) => count == n,
            Arity::AtLeast(n) => count >= n,
            Arity::Any => true,
        }
    }

    pub fn describe(self) -> String {
        match self {
            Arity::Exact(n) => format!("{n} argument(s)"),
            Arity::AtLeast(n) => format!("at least {n} argument(s)"),
            Arity::Any => "any number of arguments".to_string(),
        }
    }
}

// ----------------------------------------------------------------------
// Native (host) functions
// ----------------------------------------------------------------------

pub type NativeCallback = dyn Fn(&mut Interpreter, &[Value]) -> OrinResult<Value>;

pub struct NativeFunction {
    pub name: String,
    pub arity: Arity,
    pub callback: Rc<NativeCallback>,
}

impl NativeFunction {
    pub fn new<F>(name: impl Into<String>, arity: Arity, callback: F) -> Self
    where
        F: Fn(&mut Interpreter, &[Value]) -> OrinResult<Value> + 'static,
    {
        Self {
            name: name.into(),
            arity,
            callback: Rc::new(callback),
        }
    }
}

impl fmt::Debug for NativeFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<native {}>", self.name)
    }
}

// ----------------------------------------------------------------------
// User-defined tasks
// ----------------------------------------------------------------------

pub struct Function {
    pub decl: Rc<FunctionDecl>,
    /// The environment where the function was written. This is what makes
    /// closures work: the function remembers names, not just its parameters.
    pub closure: Rc<RefCell<Environment>>,
    /// Kept for error messages after the function escapes its source file.
    pub source_name: String,
}

impl fmt::Debug for Function {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<fn {}>", self.display_name())
    }
}

impl Function {
    pub fn display_name(&self) -> String {
        self.decl
            .name
            .clone()
            .unwrap_or_else(|| "<anonymous>".to_string())
    }
}

// ----------------------------------------------------------------------
// Maps
// ----------------------------------------------------------------------

/// A small insertion-ordered map.
///
/// The standard library has `BTreeMap` (sorted) and `HashMap` (unordered).
/// Neither keeps insertion order, and order matters when printing a map.
/// A vector of pairs is the simplest thing that works; lookups are linear.
/// For a teaching language that is a good trade. The book explains when to
/// replace it with a hash map plus an order list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapData {
    entries: Vec<(String, Value)>,
}

impl MapData {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_entries(entries: Vec<(String, Value)>) -> Self {
        let mut map = Self::new();
        for (key, value) in entries {
            map.set(key, value);
        }
        map
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(existing, _)| existing == key)
            .map(|(_, value)| value)
    }

    pub fn get_cloned(&self, key: &str) -> Option<Value> {
        self.get(key).cloned()
    }

    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Insert or replace. Replacement keeps the original position.
    pub fn set(&mut self, key: impl Into<String>, value: Value) {
        let key = key.into();
        if let Some((_, existing)) = self
            .entries
            .iter_mut()
            .find(|(existing, _)| existing == &key)
        {
            *existing = value;
        } else {
            self.entries.push((key, value));
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let index = self
            .entries
            .iter()
            .position(|(existing, _)| existing == key)?;
        Some(self.entries.remove(index).1)
    }

    pub fn keys(&self) -> Vec<String> {
        self.entries.iter().map(|(key, _)| key.clone()).collect()
    }

    pub fn values(&self) -> Vec<Value> {
        self.entries
            .iter()
            .map(|(_, value)| value.clone())
            .collect()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&String, &Value)> {
        self.entries.iter().map(|(key, value)| (key, value))
    }

    pub fn entries(&self) -> &[(String, Value)] {
        &self.entries
    }
}

// ----------------------------------------------------------------------
// Values
// ----------------------------------------------------------------------

#[derive(Clone)]
pub enum Value {
    Nil,
    Bool(bool),
    Number(f64),
    Str(Rc<str>),
    List(Rc<RefCell<Vec<Value>>>),
    Map(Rc<RefCell<MapData>>),
    Function(Rc<Function>),
    /// A function compiled to bytecode (checkpoint 8).
    Closure(Rc<VmClosure>),
    Native(Rc<NativeFunction>),
}

impl Value {
    pub fn string(text: impl Into<String>) -> Self {
        Value::Str(Rc::from(text.into()))
    }

    pub fn list(items: Vec<Value>) -> Self {
        Value::List(Rc::new(RefCell::new(items)))
    }

    pub fn map(entries: Vec<(String, Value)>) -> Self {
        Value::Map(Rc::new(RefCell::new(MapData::from_entries(entries))))
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Nil => "nil",
            Value::Bool(_) => "bool",
            Value::Number(_) => "number",
            Value::Str(_) => "string",
            Value::List(_) => "list",
            Value::Map(_) => "map",
            Value::Function(_) | Value::Closure(_) => "function",
            Value::Native(_) => "native function",
        }
    }

    pub fn is_truthy(&self) -> bool {
        !matches!(self, Value::Nil | Value::Bool(false))
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_list(&self) -> Option<Rc<RefCell<Vec<Value>>>> {
        match self {
            Value::List(items) => Some(items.clone()),
            _ => None,
        }
    }

    pub fn as_map(&self) -> Option<Rc<RefCell<MapData>>> {
        match self {
            Value::Map(map) => Some(map.clone()),
            _ => None,
        }
    }

    /// Text shown by `print` at the top level. Strings are not quoted.
    pub fn display(&self) -> String {
        self.format(false, &mut Vec::new(), 0)
    }

    /// Text used inside a list or map. Strings are quoted.
    pub fn repr(&self) -> String {
        self.format(true, &mut Vec::new(), 0)
    }

    fn format(&self, quote_string: bool, seen: &mut Vec<usize>, depth: usize) -> String {
        if depth > 64 {
            return "...".to_string();
        }
        match self {
            Value::Nil => "nil".to_string(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => format_number(*n),
            Value::Str(s) => {
                if quote_string {
                    format!("{s:?}")
                } else {
                    s.to_string()
                }
            }
            Value::List(items) => {
                let pointer = Rc::as_ptr(items) as usize;
                if seen.contains(&pointer) {
                    return "[...]".to_string();
                }
                seen.push(pointer);
                let text = {
                    let items = items.borrow();
                    let parts: Vec<String> = items
                        .iter()
                        .map(|value| value.format(true, seen, depth + 1))
                        .collect();
                    format!("[{}]", parts.join(", "))
                };
                seen.pop();
                text
            }
            Value::Map(map) => {
                let pointer = Rc::as_ptr(map) as usize;
                if seen.contains(&pointer) {
                    return "{...}".to_string();
                }
                seen.push(pointer);
                let text = {
                    let map = map.borrow();
                    let parts: Vec<String> = map
                        .iter()
                        .map(|(key, value)| {
                            format!("{key:?}: {}", value.format(true, seen, depth + 1))
                        })
                        .collect();
                    format!("{{{}}}", parts.join(", "))
                };
                seen.pop();
                text
            }
            Value::Function(function) => format!("<fn {}>", function.display_name()),
            Value::Closure(closure) => {
                format!("<fn {}>", closure.function.display_name())
            }
            Value::Native(native) => format!("<native {}>", native.name),
        }
    }

    fn equals(&self, other: &Value, seen: &mut Vec<(usize, usize)>, depth: usize) -> bool {
        if depth > 100 {
            return false;
        }
        match (self, other) {
            (Value::Nil, Value::Nil) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Number(a), Value::Number(b)) => a == b,
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::List(a), Value::List(b)) => {
                if Rc::ptr_eq(a, b) {
                    return true;
                }
                let pair = (Rc::as_ptr(a) as usize, Rc::as_ptr(b) as usize);
                if seen.contains(&pair) {
                    return true;
                }
                seen.push(pair);
                let result = {
                    let a = a.borrow();
                    let b = b.borrow();
                    a.len() == b.len()
                        && a.iter()
                            .zip(b.iter())
                            .all(|(x, y)| x.equals(y, seen, depth + 1))
                };
                seen.pop();
                result
            }
            (Value::Map(a), Value::Map(b)) => {
                if Rc::ptr_eq(a, b) {
                    return true;
                }
                let pair = (Rc::as_ptr(a) as usize, Rc::as_ptr(b) as usize);
                if seen.contains(&pair) {
                    return true;
                }
                seen.push(pair);
                let result = {
                    let a = a.borrow();
                    let b = b.borrow();
                    a.len() == b.len()
                        && a.iter().all(|(key, value)| {
                            b.get(key)
                                .is_some_and(|other| value.equals(other, seen, depth + 1))
                        })
                };
                seen.pop();
                result
            }
            (Value::Function(a), Value::Function(b)) => Rc::ptr_eq(a, b),
            (Value::Closure(a), Value::Closure(b)) => Rc::ptr_eq(a, b),
            (Value::Native(a), Value::Native(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        self.equals(other, &mut Vec::new(), 0)
    }
}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.repr())
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display())
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Value::Number(value)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Value::Bool(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Value::string(value)
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Value::string(value)
    }
}

impl From<Vec<Value>> for Value {
    fn from(value: Vec<Value>) -> Self {
        Value::list(value)
    }
}

/// Print integers without a trailing `.0`, which is friendlier for beginners.
pub fn format_number(number: f64) -> String {
    if number.is_nan() {
        "nan".to_string()
    } else if number.is_infinite() {
        if number.is_sign_negative() {
            "-inf".to_string()
        } else {
            "inf".to_string()
        }
    } else if number == number.trunc() && number.abs() < 1e15 {
        format!("{number:.0}")
    } else {
        format!("{number}")
    }
}

/// Helper used by builtins that need a function's body later.
pub fn body_of(decl: &FunctionDecl) -> &[Stmt] {
    &decl.body
}

/// Convenience for tests and hosts: build a native value directly.
pub fn native_value<F>(name: impl Into<String>, arity: Arity, callback: F) -> Value
where
    F: Fn(&mut Interpreter, &[Value]) -> OrinResult<Value> + 'static,
{
    Value::Native(Rc::new(NativeFunction::new(name, arity, callback)))
}

/// A helper that turns a `Result` from a native into the right error kind.
pub fn native_error(message: impl Into<String>) -> OrinError {
    OrinError::new(crate::error::ErrorKind::Runtime, message)
}
