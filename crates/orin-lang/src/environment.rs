//! Environments: the "where do names live?" part of the interpreter.
//!
//! An environment is a map from names to values plus an optional parent.
//! Lookup walks outward, which is exactly lexical scope:
//!
//! ```text
//! global  { x: 1 }
//!   block { y: 2 }      y -> 2, x -> 1
//!     function call { z: 3 }   z -> 3, y -> 2, x -> 1
//! ```
//!
//! `Rc<RefCell<...>>` is the key Rust ingredient. `Rc` lets several tasks
//! share the same environment; `RefCell` allows changing it through a shared
//! handle. The cost is that the borrow rules are checked at run time, so we
//! must keep borrows short.

use crate::value::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

pub type EnvRef = Rc<RefCell<Environment>>;

#[derive(Debug, Default)]
pub struct Environment {
    values: HashMap<String, Value>,
    parent: Option<EnvRef>,
}

impl Environment {
    pub fn new() -> EnvRef {
        Rc::new(RefCell::new(Environment::default()))
    }

    pub fn child(parent: &EnvRef) -> EnvRef {
        Rc::new(RefCell::new(Environment {
            values: HashMap::new(),
            parent: Some(parent.clone()),
        }))
    }

    pub fn define(&mut self, name: impl Into<String>, value: Value) {
        self.values.insert(name.into(), value);
    }

    /// Look a name up in this environment and then in its parents.
    pub fn get(&self, name: &str) -> Option<Value> {
        if let Some(value) = self.values.get(name) {
            return Some(value.clone());
        }
        match &self.parent {
            Some(parent) => parent.borrow().get(name),
            None => None,
        }
    }

    /// Assign to an existing binding, walking outward.
    /// Returns false if the name was never defined.
    pub fn assign(&mut self, name: &str, value: Value) -> bool {
        if let Some(slot) = self.values.get_mut(name) {
            *slot = value;
            return true;
        }
        match &self.parent {
            Some(parent) => parent.borrow_mut().assign(name, value),
            None => false,
        }
    }

    pub fn parent(&self) -> Option<EnvRef> {
        self.parent.clone()
    }

    pub fn contains_local(&self, name: &str) -> bool {
        self.values.contains_key(name)
    }

    pub fn local_names(&self) -> Vec<String> {
        self.values.keys().cloned().collect()
    }

    pub fn snapshot(&self) -> Vec<(String, Value)> {
        self.values
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }
}
