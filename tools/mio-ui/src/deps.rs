//! Build-time bounded dependency table for declarative UI properties.
//!
//! Validates self-references, indirect cycles, missing dependencies, and
//! duplicate declarations, then produces a deterministic topological
//! evaluation order where shared dependencies are evaluated exactly once.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fmt;

/// Scoped identifier for a declarative property: `<scope>::<node>.<prop>`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PropId {
    pub scope: String,
    pub node: String,
    pub prop: String,
}

impl PropId {
    pub fn new(scope: impl Into<String>, node: impl Into<String>, prop: impl Into<String>) -> Self {
        Self {
            scope: scope.into(),
            node: node.into(),
            prop: prop.into(),
        }
    }
}

impl fmt::Display for PropId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}::{}.{}", self.scope, self.node, self.prop)
    }
}

/// Diagnostic errors produced while building or resolving a [`DepTable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DepError {
    /// Table capacity exceeded `max_props`.
    LimitExceeded { max_props: usize },
    /// A property with the same `(scope, node, prop)` was declared twice.
    DuplicateProp { id: PropId },
    /// `from` depends on `missing`, which is not declared in the table.
    MissingDep {
        from: Box<PropId>,
        missing: Box<PropId>,
    },
    /// A dependency cycle was found; `chain` starts and ends with the repeated node.
    Cycle { chain: Vec<PropId> },
}

impl fmt::Display for DepError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DepError::LimitExceeded { max_props } => {
                write!(f, "dependency table limit exceeded (max {max_props} properties)")
            }
            DepError::DuplicateProp { id } => {
                write!(f, "duplicate property declaration: {id}")
            }
            DepError::MissingDep { from, missing } => {
                write!(f, "missing dependency: {from} references undefined {missing}")
            }
            DepError::Cycle { chain } => {
                write!(f, "property dependency cycle: ")?;
                for (idx, id) in chain.iter().enumerate() {
                    if idx > 0 {
                        write!(f, " -> ")?;
                    }
                    write!(f, "{id}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for DepError {}

/// Bounded dependency table for host-side property resolution.
#[derive(Debug, Clone)]
pub struct DepTable {
    max_props: usize,
    entries: BTreeMap<PropId, Vec<PropId>>,
}

impl DepTable {
    pub fn new(max_props: usize) -> Self {
        Self {
            max_props,
            entries: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, id: PropId, deps: Vec<PropId>) -> Result<(), DepError> {
        if self.entries.contains_key(&id) {
            return Err(DepError::DuplicateProp { id });
        }
        if self.entries.len() >= self.max_props {
            return Err(DepError::LimitExceeded {
                max_props: self.max_props,
            });
        }
        self.entries.insert(id, deps);
        Ok(())
    }

    /// Validates the graph and returns a deterministic evaluation order where
    /// every dependency appears before its dependents and each property appears once.
    pub fn resolve(&self) -> Result<Vec<PropId>, DepError> {
        // 1. Check all referenced dependencies exist (deterministic BTreeMap order).
        for (from, deps) in &self.entries {
            for dep in deps {
                if !self.entries.contains_key(dep) {
                    return Err(DepError::MissingDep {
                        from: Box::new(from.clone()),
                        missing: Box::new(dep.clone()),
                    });
                }
            }
        }

        // 2. Three-color DFS for cycle detection and stable post-order topo sort.
        // 0 = unvisited, 1 = visiting (on active stack), 2 = visited (emitted).
        let mut color: BTreeMap<&PropId, u8> = self.entries.keys().map(|k| (k, 0u8)).collect();
        let mut stack: Vec<&PropId> = Vec::new();
        let mut order: Vec<PropId> = Vec::with_capacity(self.entries.len());

        for id in self.entries.keys() {
            if color[id] == 0 {
                self.dfs(id, &mut color, &mut stack, &mut order)?;
            }
        }

        Ok(order)
    }

    fn dfs<'a>(
        &'a self,
        node: &'a PropId,
        color: &mut BTreeMap<&'a PropId, u8>,
        stack: &mut Vec<&'a PropId>,
        order: &mut Vec<PropId>,
    ) -> Result<(), DepError> {
        color.insert(node, 1);
        stack.push(node);

        if let Some(deps) = self.entries.get(node) {
            for dep in deps {
                match color.get(dep).copied().unwrap_or(0) {
                    1 => {
                        let start = stack.iter().position(|&item| item == dep).unwrap_or(0);
                        let mut chain: Vec<PropId> =
                            stack[start..].iter().map(|&item| item.clone()).collect();
                        chain.push(dep.clone());
                        return Err(DepError::Cycle { chain });
                    }
                    0 => self.dfs(dep, color, stack, order)?,
                    _ => {}
                }
            }
        }

        stack.pop();
        color.insert(node, 2);
        order.push(node.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnoses_self_reference() {
        let mut table = DepTable::new(16);
        let a = PropId::new("root", "card", "width");
        table.insert(a.clone(), vec![a.clone()]).unwrap();

        let err = table.resolve().unwrap_err();
        assert_eq!(err, DepError::Cycle { chain: vec![a.clone(), a] });
        assert_eq!(
            err.to_string(),
            "property dependency cycle: root::card.width -> root::card.width"
        );
    }

    #[test]
    fn diagnoses_indirect_cycle_a_to_b_to_a() {
        let mut table = DepTable::new(16);
        let a = PropId::new("root", "a", "x");
        let b = PropId::new("root", "b", "y");
        table.insert(a.clone(), vec![b.clone()]).unwrap();
        table.insert(b.clone(), vec![a.clone()]).unwrap();

        let err = table.resolve().unwrap_err();
        assert_eq!(
            err,
            DepError::Cycle {
                chain: vec![a.clone(), b, a]
            }
        );
        assert_eq!(
            err.to_string(),
            "property dependency cycle: root::a.x -> root::b.y -> root::a.x"
        );
    }

    #[test]
    fn diagnoses_missing_dependency() {
        let mut table = DepTable::new(16);
        let a = PropId::new("root", "a", "x");
        let missing = PropId::new("root", "ghost", "z");
        table.insert(a.clone(), vec![missing.clone()]).unwrap();

        let err = table.resolve().unwrap_err();
        assert_eq!(
            err,
            DepError::MissingDep {
                from: Box::new(a),
                missing: Box::new(missing),
            }
        );
        assert_eq!(
            err.to_string(),
            "missing dependency: root::a.x references undefined root::ghost.z"
        );
    }

    #[test]
    fn allows_same_name_in_different_scopes() {
        let mut table = DepTable::new(16);
        let left = PropId::new("left_panel", "card", "width");
        let right = PropId::new("right_panel", "card", "width");
        table.insert(left.clone(), vec![]).unwrap();
        table.insert(right.clone(), vec![left.clone()]).unwrap();

        let order = table.resolve().unwrap();
        assert_eq!(order, vec![left, right]);
    }

    #[test]
    fn diamond_dependency_evaluates_shared_node_once() {
        let mut table = DepTable::new(16);
        let a = PropId::new("root", "a", "base");
        let b = PropId::new("root", "b", "mid");
        let c = PropId::new("root", "c", "mid");
        let d = PropId::new("root", "d", "out");
        table.insert(d.clone(), vec![b.clone(), c.clone()]).unwrap();
        table.insert(b.clone(), vec![a.clone()]).unwrap();
        table.insert(c.clone(), vec![a.clone()]).unwrap();
        table.insert(a.clone(), vec![]).unwrap();

        let order = table.resolve().unwrap();
        assert_eq!(order.len(), 4);
        let pos = |p: &PropId| order.iter().position(|x| x == p).unwrap();
        assert_eq!(order.iter().filter(|&x| x == &a).count(), 1);
        assert!(pos(&a) < pos(&b));
        assert!(pos(&a) < pos(&c));
        assert!(pos(&b) < pos(&d));
        assert!(pos(&c) < pos(&d));
    }

    #[test]
    fn enforces_max_props_and_duplicate_checks() {
        let mut table = DepTable::new(1);
        let a = PropId::new("root", "a", "x");
        let b = PropId::new("root", "b", "y");
        table.insert(a.clone(), vec![]).unwrap();
        assert_eq!(
            table.insert(a.clone(), vec![]).unwrap_err(),
            DepError::DuplicateProp { id: a }
        );
        assert_eq!(
            table.insert(b, vec![]).unwrap_err(),
            DepError::LimitExceeded { max_props: 1 }
        );
    }
}
