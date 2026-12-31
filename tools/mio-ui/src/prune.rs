use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// Minimal declarative UI specification for responsive branch pruning analysis.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UiSpec {
    pub name: String,
    #[serde(default)]
    pub nodes: Vec<UiNode>,
}

/// A single UI node in the responsive tree.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UiNode {
    pub id: String,
    /// Display profiles this node is visible on (empty means all profiles / generic).
    #[serde(default)]
    pub profiles: Vec<String>,
    /// Icons referenced by this node.
    #[serde(default)]
    pub icons: Vec<String>,
    /// Optional action identifier triggered by this node.
    #[serde(default)]
    pub action: Option<String>,
    /// Child nodes nested under this node.
    #[serde(default)]
    pub children: Vec<UiNode>,
}

/// Result of analyzing and optionally pruning a `UiSpec` for a locked display profile.
#[derive(Debug, Clone, Serialize)]
pub struct PruneReport {
    pub schema_version: u32,
    pub command: &'static str,
    pub spec: String,
    pub mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub retained_nodes: usize,
    pub pruned_nodes: usize,
    pub retained_icons: Vec<String>,
    pub pruned_icons: Vec<String>,
    pub retained_actions: Vec<String>,
    pub nodes: Vec<UiNode>,
}

fn collect_refs(nodes: &[UiNode], icons: &mut BTreeSet<String>, actions: &mut BTreeSet<String>) -> usize {
    let mut count = 0usize;
    for node in nodes {
        count += 1;
        for icon in &node.icons {
            icons.insert(icon.clone());
        }
        if let Some(action) = &node.action {
            actions.insert(action.clone());
        }
        count += collect_refs(&node.children, icons, actions);
    }
    count
}

fn filter_nodes(nodes: &[UiNode], profile: &str) -> Vec<UiNode> {
    let mut out = Vec::new();
    for node in nodes {
        let visible = node.profiles.is_empty() || node.profiles.iter().any(|p| p == profile);
        if !visible {
            continue;
        }
        let mut kept = node.clone();
        kept.children = filter_nodes(&node.children, profile);
        out.push(kept);
    }
    out
}

/// Analyze a `UiSpec` and prune unreachable branches when `locked_profile` is `Some`.
///
/// When `locked_profile` is `None`, the spec is kept in generic mode (all nodes and
/// resources retained for rotation or dynamic profile switching).
pub fn prune_spec(spec: &UiSpec, locked_profile: Option<&str>) -> PruneReport {
    let mut all_icons = BTreeSet::new();
    let mut all_actions = BTreeSet::new();
    let total_nodes = collect_refs(&spec.nodes, &mut all_icons, &mut all_actions);

    let (mode, profile, nodes, retained_nodes, retained_icons, retained_actions) =
        match locked_profile {
            None => (
                "generic",
                None,
                spec.nodes.clone(),
                total_nodes,
                all_icons.clone(),
                all_actions,
            ),
            Some(target) => {
                let kept = filter_nodes(&spec.nodes, target);
                let mut icons = BTreeSet::new();
                let mut actions = BTreeSet::new();
                let count = collect_refs(&kept, &mut icons, &mut actions);
                ("locked", Some(target.to_owned()), kept, count, icons, actions)
            }
        };

    let pruned_icons: Vec<String> = all_icons.difference(&retained_icons).cloned().collect();

    PruneReport {
        schema_version: 1,
        command: "prune",
        spec: spec.name.clone(),
        mode,
        profile,
        retained_nodes,
        pruned_nodes: total_nodes.saturating_sub(retained_nodes),
        retained_icons: retained_icons.into_iter().collect(),
        pruned_icons,
        retained_actions: retained_actions.into_iter().collect(),
        nodes,
    }
}

/// Load a `UiSpec` from a TOML file.
pub fn load_spec(path: &Path) -> Result<UiSpec> {
    let raw = fs::read_to_string(path)
        .with_context(|| format!("无法读取规格文件 {}", path.display()))?;
    toml::from_str(&raw).with_context(|| format!("规格文件 {} 格式无效", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_spec() -> UiSpec {
        toml::from_str(
            r#"
name = "panel"

[[nodes]]
id = "header"
icons = ["Battery"]
action = "show_status"

[[nodes]]
id = "oled_bar"
profiles = ["oled"]
icons = ["Bluetooth", "Battery"]
action = "oled_menu"

[[nodes]]
id = "desktop_panel"
profiles = ["desktop"]
icons = ["Settings", "Battery"]
action = "open_settings"

  [[nodes.children]]
  id = "desktop_only_child"
  icons = ["Sliders"]
  action = "adjust_theme"
"#,
        )
        .unwrap()
    }

    #[test]
    fn generic_mode_retains_all_nodes_and_icons() {
        let spec = sample_spec();
        let report = prune_spec(&spec, None);
        assert_eq!(report.mode, "generic");
        assert_eq!(report.profile, None);
        assert_eq!(report.retained_nodes, 4);
        assert_eq!(report.pruned_nodes, 0);
        assert!(report.pruned_icons.is_empty());
        assert_eq!(
            report.retained_icons,
            vec!["Battery", "Bluetooth", "Settings", "Sliders"]
        );
    }

    #[test]
    fn locked_oled_prunes_desktop_branch_and_exclusive_icons_keeps_shared() {
        let spec = sample_spec();
        let report = prune_spec(&spec, Some("oled"));
        assert_eq!(report.mode, "locked");
        assert_eq!(report.profile.as_deref(), Some("oled"));
        assert_eq!(report.retained_nodes, 2);
        assert_eq!(report.pruned_nodes, 2);
        assert_eq!(report.retained_icons, vec!["Battery", "Bluetooth"]);
        assert_eq!(report.pruned_icons, vec!["Settings", "Sliders"]);
        assert_eq!(report.retained_actions, vec!["oled_menu", "show_status"]);
    }

    #[test]
    fn locked_rgb565_prunes_both_specialized_branches() {
        let spec = sample_spec();
        let report = prune_spec(&spec, Some("rgb565"));
        assert_eq!(report.retained_nodes, 1);
        assert_eq!(report.pruned_nodes, 3);
        assert_eq!(report.retained_icons, vec!["Battery"]);
        assert_eq!(report.pruned_icons, vec!["Bluetooth", "Settings", "Sliders"]);
        assert_eq!(report.retained_actions, vec!["show_status"]);
    }
}
