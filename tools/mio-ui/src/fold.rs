//! Compile-time folding pass for semantically transparent empty containers.
//!
//! Removes redundant intermediate `NodeKind::Container` nodes from a [`UiSpec`]
//! when they have no layout, visibility, transform, identity, event, clip,
//! focus-scope, or semantic effect. Kept containers record an explicit
//! [`KeepReason`] so build reports can explain every preserved wrapper.

use mio_embedded::{NodeKind, SizeConstraint, UiNode, UiSpec, VisibilityMask};
use std::collections::BTreeSet;

/// Metadata about container nodes that cannot be inferred from [`UiSpec`] alone.
#[derive(Debug, Clone, Default)]
pub struct FoldOptions {
    /// Node IDs that act as focus scopes (never folded).
    pub focus_scope_ids: BTreeSet<String>,
    /// Node IDs that establish a clipping region (never folded, and their
    /// direct children are also preserved when the parent clips).
    pub clip_ids: BTreeSet<String>,
    /// Node IDs whose identity must be preserved (e.g. referenced by code).
    pub protected_ids: BTreeSet<String>,
    /// Node IDs with a visual transform.
    pub transform_ids: BTreeSet<String>,
    /// Node IDs that receive or intercept events.
    pub event_ids: BTreeSet<String>,
    /// Node IDs that carry accessibility or semantic roles.
    pub semantic_ids: BTreeSet<String>,
}

/// Explicit reason why a container node was preserved during folding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepReason {
    /// Root node (index 0) must remain a container.
    Root,
    /// Container defines layout properties or differs from parent axis.
    HasLayout,
    /// Container restricts visibility to a subset of display tiers.
    HasVisibilityFilter,
    /// Container identity is referenced / protected.
    HasIdentity,
    /// Container carries a transform.
    HasTransform,
    /// Container handles or intercepts events.
    HasEvent,
    /// Container clips its subtree or sits directly under a clipping parent.
    HasClip,
    /// Container defines a focus scope.
    HasFocusScope,
    /// Container carries semantic / accessibility meaning.
    HasSemantics,
    /// Effective parent is not a container.
    ParentNotContainer,
}

impl KeepReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::HasLayout => "layout",
            Self::HasVisibilityFilter => "visibility_filter",
            Self::HasIdentity => "identity",
            Self::HasTransform => "transform",
            Self::HasEvent => "event",
            Self::HasClip => "clip",
            Self::HasFocusScope => "focus_scope",
            Self::HasSemantics => "semantics",
            Self::ParentNotContainer => "parent_not_container",
        }
    }
}

/// Per-container decision produced by [`fold_empty_containers`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldDecision {
    pub node_index: usize,
    pub node_id: String,
    pub folded: bool,
    pub reason: Option<KeepReason>,
}

/// Summary report of a folding pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoldReport {
    pub original_nodes: usize,
    pub folded_nodes: usize,
    pub saved_nodes: usize,
    pub saved_bytes: usize,
    pub decisions: Vec<FoldDecision>,
}

impl FoldReport {
    /// Formats a human-readable summary including saved counts and kept reasons.
    pub fn format_summary(&self) -> String {
        let mut out = format!(
            "folded {} / {} nodes (saved {} nodes, {} bytes)",
            self.folded_nodes, self.original_nodes, self.saved_nodes, self.saved_bytes
        );
        for d in &self.decisions {
            if let Some(reason) = d.reason {
                out.push_str(&format!("\n  keep [{}] {}: {}", d.node_index, d.node_id, reason.as_str()));
            }
        }
        out
    }
}

/// Folds semantically transparent `NodeKind::Container` nodes in `spec`.
///
/// In a valid [`UiSpec`], every parent index is strictly smaller than its
/// children's indices, so a single forward scan resolves effective parents
/// cleanly even for nested transparent wrappers.
pub fn fold_empty_containers(spec: &UiSpec, options: &FoldOptions) -> (UiSpec, FoldReport) {
    let nodes = spec.nodes();
    let mut folded = vec![false; nodes.len()];
    let mut effective_parent: Vec<Option<usize>> = vec![None; nodes.len()];
    let mut decisions = Vec::new();

    for (idx, node) in nodes.iter().enumerate() {
        let parent_idx = node.parent.map(|p| p as usize);
        let eff_parent = parent_idx.map(|p| {
            if folded[p] {
                effective_parent[p].unwrap_or(0)
            } else {
                p
            }
        });
        effective_parent[idx] = eff_parent;

        let NodeKind::Container { layout } = node.kind else {
            continue;
        };

        let id = node.id.as_str();
        let reason = if idx == 0 {
            Some(KeepReason::Root)
        } else if options.focus_scope_ids.contains(id) {
            Some(KeepReason::HasFocusScope)
        } else if options.clip_ids.contains(id)
            || parent_idx.is_some_and(|p| options.clip_ids.contains(nodes[p].id.as_str()))
        {
            Some(KeepReason::HasClip)
        } else if options.protected_ids.contains(id) {
            Some(KeepReason::HasIdentity)
        } else if options.transform_ids.contains(id) {
            Some(KeepReason::HasTransform)
        } else if options.event_ids.contains(id) {
            Some(KeepReason::HasEvent)
        } else if options.semantic_ids.contains(id) {
            Some(KeepReason::HasSemantics)
        } else if node.visibility != VisibilityMask::ALL {
            Some(KeepReason::HasVisibilityFilter)
        } else if let Some(ep) = eff_parent {
            match nodes[ep].kind {
                NodeKind::Container {
                    layout: parent_layout,
                } => {
                    let is_neutral = layout.pad.is_none()
                        && layout.gap.is_none()
                        && !layout.bordered
                        && layout.width == SizeConstraint::Auto
                        && layout.height == SizeConstraint::Auto
                        && layout.axis == parent_layout.axis;
                    if is_neutral {
                        None
                    } else {
                        Some(KeepReason::HasLayout)
                    }
                }
                _ => Some(KeepReason::ParentNotContainer),
            }
        } else {
            Some(KeepReason::Root)
        };

        let is_folded = reason.is_none();
        folded[idx] = is_folded;
        decisions.push(FoldDecision {
            node_index: idx,
            node_id: id.to_owned(),
            folded: is_folded,
            reason,
        });
    }

    let mut out = UiSpec::new(spec.title.as_str());
    out.version = spec.version;
    out.theme = spec.theme;
    out.accent_override = spec.accent_override;
    out.bar_fg_override = spec.bar_fg_override;

    let mut index_map: Vec<Option<u8>> = vec![None; nodes.len()];
    let mut saved_nodes = 0usize;

    for (idx, node) in nodes.iter().enumerate() {
        if folded[idx] {
            saved_nodes += 1;
            continue;
        }
        let new_parent = effective_parent[idx].and_then(|ep| index_map[ep]);
        let new_idx = out.nodes().len() as u8;
        let rebuilt = UiNode::new(node.id.as_str(), new_parent, node.kind)
            .with_visibility(node.visibility);
        let _ = out.push_node(rebuilt);
        index_map[idx] = Some(new_idx);
    }

    let report = FoldReport {
        original_nodes: nodes.len(),
        folded_nodes: out.nodes().len(),
        saved_nodes,
        saved_bytes: saved_nodes * core::mem::size_of::<UiNode>(),
        decisions,
    };

    (out, report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_spec(dsl: &str) -> UiSpec {
        UiSpec::parse_dsl(dsl).expect("valid DSL")
    }

    #[test]
    fn folds_empty_and_nested_transparent_wrappers() {
        let spec = sample_spec(
            "\
version = 1
title = Fold Test
theme = dark

[node root]
kind = container
axis = col
pad = 4

[node empty_wrap]
parent = root
kind = container
axis = col

[node outer_wrap]
parent = root
kind = container
axis = col

[node inner_wrap]
parent = outer_wrap
kind = container
axis = col

[node label_a]
parent = inner_wrap
kind = label
text = Hello
",
        );

        let (folded, report) = fold_empty_containers(&spec, &FoldOptions::default());
        assert_eq!(report.original_nodes, 5);
        assert_eq!(report.folded_nodes, 2);
        assert_eq!(report.saved_nodes, 3);
        assert_eq!(report.saved_bytes, 3 * core::mem::size_of::<UiNode>());
        assert_eq!(folded.nodes().len(), 2);
        assert_eq!(folded.nodes()[0].id.as_str(), "root");
        assert_eq!(folded.nodes()[1].id.as_str(), "label_a");
        assert_eq!(folded.nodes()[1].parent, Some(0));
    }

    #[test]
    fn preserves_layout_focus_scope_and_clipped_parent_children() {
        let spec = sample_spec(
            "\
version = 1
title = Guard Test

[node root]
kind = container
axis = col

[node padded]
parent = root
kind = container
axis = col
pad = 6

[node focus_box]
parent = root
kind = container
axis = col

[node clip_parent]
parent = root
kind = container
axis = col

[node clip_child]
parent = clip_parent
kind = container
axis = col

[node leaf]
parent = clip_child
kind = label
text = Inside
",
        );

        let mut opts = FoldOptions::default();
        opts.focus_scope_ids.insert("focus_box".to_owned());
        opts.clip_ids.insert("clip_parent".to_owned());

        let (folded, report) = fold_empty_containers(&spec, &opts);
        assert_eq!(report.saved_nodes, 0);
        assert_eq!(folded.nodes().len(), spec.nodes().len());

        let reason_of = |id: &str| {
            report
                .decisions
                .iter()
                .find(|d| d.node_id == id)
                .and_then(|d| d.reason)
        };
        assert_eq!(reason_of("root"), Some(KeepReason::Root));
        assert_eq!(reason_of("padded"), Some(KeepReason::HasLayout));
        assert_eq!(reason_of("focus_box"), Some(KeepReason::HasFocusScope));
        assert_eq!(reason_of("clip_parent"), Some(KeepReason::HasClip));
        assert_eq!(reason_of("clip_child"), Some(KeepReason::HasClip));
    }

    #[test]
    fn preserves_visibility_identity_transform_event_and_semantics() {
        let mut spec = sample_spec(
            "\
version = 1
title = Meta Guards

[node root]
kind = container
axis = col

[node vis]
parent = root
kind = container
axis = col

[node ident]
parent = root
kind = container
axis = col

[node xform]
parent = root
kind = container
axis = col

[node ev]
parent = root
kind = container
axis = col

[node sem]
parent = root
kind = container
axis = col
",
        );
        spec.replace_node(
            "vis",
            spec.nodes()[1].kind,
            Some(VisibilityMask(VisibilityMask::COMPACT_BIT)),
        )
        .expect("replace vis node");

        let mut opts = FoldOptions::default();
        opts.protected_ids.insert("ident".to_owned());
        opts.transform_ids.insert("xform".to_owned());
        opts.event_ids.insert("ev".to_owned());
        opts.semantic_ids.insert("sem".to_owned());

        let (_folded, report) = fold_empty_containers(&spec, &opts);
        assert_eq!(report.saved_nodes, 0);
        let summary = report.format_summary();
        assert!(summary.contains("visibility_filter"));
        assert!(summary.contains("identity"));
        assert!(summary.contains("transform"));
        assert!(summary.contains("event"));
        assert!(summary.contains("semantics"));
    }
}
