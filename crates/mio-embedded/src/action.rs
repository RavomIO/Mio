//! Fixed-capacity semantic action routing scoped to the active UI context.
//!
//! Inspired by Flutter's `Actions`: once input arbitration has resolved a single
//! [`ActionIntent`], [`ActionScope`] maps that intent to the innermost active
//! handler and exposes [`ActionScope::can_execute`] so UI styling and execution
//! share a single source of truth.

/// Semantic action intent resolved after input arbitration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ActionIntent {
    /// Primary confirmation intent (e.g. Enter / OK / tap primary).
    Confirm,
    /// Cancel / dismiss / back intent.
    Cancel,
    /// Delete / remove intent.
    Delete,
    /// Move focus or selection forward.
    Next,
    /// Move focus or selection backward.
    Prev,
    /// Application-defined semantic intent.
    Custom(u16),
}

/// Opaque identifier for a concrete business handler or target.
pub type ActionTarget = u16;

/// Mapping from a semantic [`ActionIntent`] to a concrete target and enabled state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ActionBinding {
    pub intent: ActionIntent,
    pub target: ActionTarget,
    pub enabled: bool,
}

impl ActionBinding {
    /// Creates an enabled binding.
    #[inline]
    pub const fn new(intent: ActionIntent, target: ActionTarget) -> Self {
        Self {
            intent,
            target,
            enabled: true,
        }
    }

    /// Creates a disabled binding that shadows outer scopes for `intent`.
    #[inline]
    pub const fn disabled(intent: ActionIntent, target: ActionTarget) -> Self {
        Self {
            intent,
            target,
            enabled: false,
        }
    }

    /// Returns a copy of this binding with its `enabled` flag updated.
    #[inline]
    pub const fn with_enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

/// Errors returned when pushing a scope or adding a binding exceeds capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ActionError {
    /// The scope stack is full.
    ScopeFull,
    /// The binding storage is full.
    BindingFull,
}

/// Zero-heap, fixed-capacity stack of semantic action bindings.
///
/// Innermost scopes shadow outer bindings for the same [`ActionIntent`].
/// Popping a scope discards its bindings and restores any shadowed outer ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActionScope<const N: usize> {
    entries: [ActionBinding; N],
    frame_starts: [usize; N],
    entry_len: usize,
    frame_len: usize,
}

impl<const N: usize> Default for ActionScope<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ActionScope<N> {
    /// Creates an empty action scope.
    #[inline]
    pub const fn new() -> Self {
        Self {
            entries: [ActionBinding::disabled(ActionIntent::Confirm, 0); N],
            frame_starts: [0; N],
            entry_len: 0,
            frame_len: 0,
        }
    }

    /// Opens a new nested scope frame.
    #[inline]
    pub fn push_scope(&mut self) -> Result<(), ActionError> {
        if self.frame_len >= N {
            return Err(ActionError::ScopeFull);
        }
        self.frame_starts[self.frame_len] = self.entry_len;
        self.frame_len += 1;
        Ok(())
    }

    /// Closes the innermost scope frame, removing all bindings added within it.
    ///
    /// Returns `false` if there is no pushed scope frame to pop.
    #[inline]
    pub fn pop_scope(&mut self) -> bool {
        if self.frame_len == 0 {
            return false;
        }
        self.frame_len -= 1;
        self.entry_len = self.frame_starts[self.frame_len];
        true
    }

    /// Returns the number of pushed nested scope frames.
    #[inline]
    pub const fn scope_depth(&self) -> usize {
        self.frame_len
    }

    /// Returns the total number of active bindings across all scopes.
    #[inline]
    pub const fn len(&self) -> usize {
        self.entry_len
    }

    /// Returns `true` when no bindings are registered.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.entry_len == 0
    }

    /// Removes all scopes and bindings.
    #[inline]
    pub fn clear(&mut self) {
        self.entry_len = 0;
        self.frame_len = 0;
    }

    /// Registers a binding in the current scope.
    ///
    /// If the same `intent` is bound again in the current or a nested scope,
    /// the later binding takes precedence until its scope is popped.
    #[inline]
    pub fn bind(&mut self, binding: ActionBinding) -> Result<(), ActionError> {
        if self.entry_len >= N {
            return Err(ActionError::BindingFull);
        }
        self.entries[self.entry_len] = binding;
        self.entry_len += 1;
        Ok(())
    }

    /// Resolves the innermost binding for `intent`, including disabled bindings.
    #[inline]
    pub fn resolve(&self, intent: ActionIntent) -> Option<ActionBinding> {
        let mut i = self.entry_len;
        while i > 0 {
            i -= 1;
            if self.entries[i].intent == intent {
                return Some(self.entries[i]);
            }
        }
        None
    }

    /// Returns `true` if `intent` resolves to an enabled binding.
    #[inline]
    pub fn can_execute(&self, intent: ActionIntent) -> bool {
        self.resolve(intent).is_some_and(|b| b.enabled)
    }

    /// Executes `intent` by returning its target if and only if it is enabled.
    #[inline]
    pub fn execute(&self, intent: ActionIntent) -> Option<ActionTarget> {
        self.resolve(intent)
            .and_then(|b| b.enabled.then_some(b.target))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TARGET_LIST_OPEN: ActionTarget = 1;
    const TARGET_EDITOR_COMMIT: ActionTarget = 2;
    const TARGET_MODAL_ACCEPT: ActionTarget = 3;

    #[test]
    fn confirm_routes_across_list_editor_and_modal_scopes() {
        let mut scope = ActionScope::<8>::new();
        assert!(!scope.can_execute(ActionIntent::Confirm));
        assert_eq!(scope.execute(ActionIntent::Confirm), None);

        // List (root) scope.
        scope
            .bind(ActionBinding::new(ActionIntent::Confirm, TARGET_LIST_OPEN))
            .unwrap();
        assert!(scope.can_execute(ActionIntent::Confirm));
        assert_eq!(
            scope.execute(ActionIntent::Confirm),
            Some(TARGET_LIST_OPEN)
        );

        // Editor scope overrides confirm.
        scope.push_scope().unwrap();
        scope
            .bind(ActionBinding::new(
                ActionIntent::Confirm,
                TARGET_EDITOR_COMMIT,
            ))
            .unwrap();
        assert_eq!(scope.scope_depth(), 1);
        assert_eq!(
            scope.execute(ActionIntent::Confirm),
            Some(TARGET_EDITOR_COMMIT)
        );

        // Modal scope overrides confirm again.
        scope.push_scope().unwrap();
        scope
            .bind(ActionBinding::new(
                ActionIntent::Confirm,
                TARGET_MODAL_ACCEPT,
            ))
            .unwrap();
        assert_eq!(scope.scope_depth(), 2);
        assert_eq!(
            scope.execute(ActionIntent::Confirm),
            Some(TARGET_MODAL_ACCEPT)
        );

        // Pop modal -> restores editor.
        assert!(scope.pop_scope());
        assert_eq!(
            scope.execute(ActionIntent::Confirm),
            Some(TARGET_EDITOR_COMMIT)
        );

        // Pop editor -> restores list.
        assert!(scope.pop_scope());
        assert_eq!(
            scope.execute(ActionIntent::Confirm),
            Some(TARGET_LIST_OPEN)
        );
        assert!(!scope.pop_scope());
    }

    #[test]
    fn disabled_inner_binding_blocks_outer_and_restores_on_pop() {
        let mut scope = ActionScope::<4>::new();
        scope
            .bind(ActionBinding::new(ActionIntent::Confirm, TARGET_LIST_OPEN))
            .unwrap();

        scope.push_scope().unwrap();
        scope
            .bind(ActionBinding::disabled(
                ActionIntent::Confirm,
                TARGET_EDITOR_COMMIT,
            ))
            .unwrap();

        // UI query and execution agree on disabled state.
        assert!(!scope.can_execute(ActionIntent::Confirm));
        assert_eq!(scope.execute(ActionIntent::Confirm), None);
        assert_eq!(
            scope.resolve(ActionIntent::Confirm),
            Some(ActionBinding::disabled(
                ActionIntent::Confirm,
                TARGET_EDITOR_COMMIT
            ))
        );

        // Removing inner scope restores outer enabled mapping.
        assert!(scope.pop_scope());
        assert!(scope.can_execute(ActionIntent::Confirm));
        assert_eq!(
            scope.execute(ActionIntent::Confirm),
            Some(TARGET_LIST_OPEN)
        );
    }

    #[test]
    fn capacity_errors_are_reported() {
        let mut scope = ActionScope::<2>::new();
        assert_eq!(scope.push_scope(), Ok(()));
        assert_eq!(scope.push_scope(), Ok(()));
        assert_eq!(scope.push_scope(), Err(ActionError::ScopeFull));

        assert_eq!(
            scope.bind(ActionBinding::new(ActionIntent::Confirm, 1)),
            Ok(())
        );
        assert_eq!(
            scope.bind(ActionBinding::new(ActionIntent::Cancel, 2)),
            Ok(())
        );
        assert_eq!(
            scope.bind(ActionBinding::new(ActionIntent::Delete, 3)),
            Err(ActionError::BindingFull)
        );

        scope.clear();
        assert!(scope.is_empty());
        assert_eq!(scope.scope_depth(), 0);
    }
}
