use anyhow::{Result, bail};
#[cfg(test)]
use mio_embedded::MAX_UI_NODES;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ParamType {
    String,
    Int,
    Bool,
    StateRef,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct ParamSpec {
    pub name: String,
    #[serde(rename = "type")]
    pub param_type: ParamType,
    #[serde(default = "default_true")]
    pub required: bool,
    #[serde(default)]
    pub default: Option<ParamValue>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ParamValue {
    Bool(bool),
    Int(i64),
    String(String),
}

impl ParamValue {
    fn type_name(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::String(_) => "string",
        }
    }

    fn matches(&self, expected: ParamType) -> bool {
        match (self, expected) {
            (Self::String(_), ParamType::String) => true,
            (Self::Int(_), ParamType::Int) => true,
            (Self::Bool(_), ParamType::Bool) => true,
            (Self::String(s), ParamType::StateRef) => {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
            }
            _ => false,
        }
    }

    fn as_template_str(&self) -> String {
        match self {
            Self::Bool(b) => b.to_string(),
            Self::Int(n) => n.to_string(),
            Self::String(s) => s.clone(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TemplateNode {
    Widget {
        key: String,
        kind: String,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        bind: Option<String>,
    },
    Instance {
        key: String,
        component: String,
        #[serde(default)]
        args: BTreeMap<String, ParamValue>,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ComponentSpec {
    pub name: String,
    #[serde(default)]
    pub params: Vec<ParamSpec>,
    pub nodes: Vec<TemplateNode>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct UiDocument {
    #[serde(default)]
    pub components: Vec<ComponentSpec>,
    pub root: Vec<TemplateNode>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExpandedNode {
    pub id: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExpandResult {
    pub estimated_nodes: usize,
    pub max_nodes: usize,
    pub nodes: Vec<ExpandedNode>,
}

pub fn expand_document(doc: &UiDocument, max_nodes: usize) -> Result<ExpandResult> {
    let mut registry: BTreeMap<&str, &ComponentSpec> = BTreeMap::new();
    for comp in &doc.components {
        if registry.insert(comp.name.as_str(), comp).is_some() {
            bail!("duplicate component definition `{}`", comp.name);
        }
        validate_local_keys(&comp.name, &comp.nodes)?;
        validate_param_specs(&comp.name, &comp.params)?;
    }
    validate_local_keys("<root>", &doc.root)?;

    let mut stack = Vec::new();
    let estimated_nodes = estimate_nodes(&doc.root, &registry, &mut stack)?;
    if estimated_nodes > max_nodes {
        bail!(
            "expanded UI exceeds MAX_UI_NODES ({estimated_nodes} > {max_nodes})"
        );
    }

    let mut out = Vec::with_capacity(estimated_nodes);
    let empty_env = BTreeMap::new();
    expand_slice(&doc.root, &registry, "", &empty_env, &mut out)?;
    Ok(ExpandResult {
        estimated_nodes,
        max_nodes,
        nodes: out,
    })
}

#[cfg(test)]
pub fn expand_document_default(doc: &UiDocument) -> Result<ExpandResult> {
    expand_document(doc, MAX_UI_NODES)
}

fn validate_local_keys(scope: &str, nodes: &[TemplateNode]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for node in nodes {
        let key = match node {
            TemplateNode::Widget { key, .. } | TemplateNode::Instance { key, .. } => key.as_str(),
        };
        if key.is_empty() {
            bail!("empty local key in `{scope}`");
        }
        if !seen.insert(key) {
            bail!("duplicate local key `{key}` in `{scope}`");
        }
    }
    Ok(())
}

fn validate_param_specs(comp_name: &str, params: &[ParamSpec]) -> Result<()> {
    let mut seen = BTreeSet::new();
    for param in params {
        if !seen.insert(param.name.as_str()) {
            bail!("duplicate parameter `{}` in component `{comp_name}`", param.name);
        }
        if let Some(default) = &param.default
            && !default.matches(param.param_type)
        {
            bail!(
                "default value for parameter `{}` in component `{comp_name}` does not match type `{:?}`",
                param.name,
                param.param_type
            );
        }
    }
    Ok(())
}

fn estimate_nodes<'a>(
    nodes: &'a [TemplateNode],
    registry: &BTreeMap<&'a str, &'a ComponentSpec>,
    stack: &mut Vec<&'a str>,
) -> Result<usize> {
    let mut total = 0usize;
    for node in nodes {
        match node {
            TemplateNode::Widget { .. } => total = total.saturating_add(1),
            TemplateNode::Instance {
                component, args, ..
            } => {
                let comp = registry
                    .get(component.as_str())
                    .copied()
                    .ok_or_else(|| anyhow::anyhow!("unknown component `{component}`"))?;
                if stack.contains(&comp.name.as_str()) {
                    let mut chain: Vec<&str> = stack.clone();
                    chain.push(comp.name.as_str());
                    bail!("recursive component instantiation detected: {}", chain.join(" -> "));
                }
                let _ = resolve_args(comp, args)?;
                stack.push(comp.name.as_str());
                let nested = estimate_nodes(&comp.nodes, registry, stack)?;
                stack.pop();
                total = total.saturating_add(nested);
            }
        }
    }
    Ok(total)
}

fn resolve_args(
    comp: &ComponentSpec,
    args: &BTreeMap<String, ParamValue>,
) -> Result<BTreeMap<String, ParamValue>> {
    let mut resolved = BTreeMap::new();
    for param in &comp.params {
        if let Some(val) = args.get(&param.name) {
            if !val.matches(param.param_type) {
                bail!(
                    "component `{}` parameter `{}` expects `{:?}`, got `{}`",
                    comp.name,
                    param.name,
                    param.param_type,
                    val.type_name()
                );
            }
            resolved.insert(param.name.clone(), val.clone());
        } else if let Some(default) = &param.default {
            resolved.insert(param.name.clone(), default.clone());
        } else if param.required {
            bail!(
                "component `{}` is missing required parameter `{}`",
                comp.name,
                param.name
            );
        }
    }
    for arg_name in args.keys() {
        if !comp.params.iter().any(|p| &p.name == arg_name) {
            bail!("component `{}` received unknown parameter `{arg_name}`", comp.name);
        }
    }
    Ok(resolved)
}

fn expand_slice<'a>(
    nodes: &'a [TemplateNode],
    registry: &BTreeMap<&'a str, &'a ComponentSpec>,
    prefix: &str,
    env: &BTreeMap<String, ParamValue>,
    out: &mut Vec<ExpandedNode>,
) -> Result<()> {
    for node in nodes {
        match node {
            TemplateNode::Widget {
                key,
                kind,
                text,
                bind,
            } => {
                let id = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                out.push(ExpandedNode {
                    id,
                    kind: kind.clone(),
                    text: text.as_deref().map(|t| substitute(t, env)),
                    bind: bind.as_deref().map(|b| substitute(b, env)),
                });
            }
            TemplateNode::Instance {
                key,
                component,
                args,
            } => {
                let comp = registry[component.as_str()];
                let resolved = resolve_args(comp, args)?;
                let next_prefix = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{prefix}.{key}")
                };
                expand_slice(&comp.nodes, registry, &next_prefix, &resolved, out)?;
            }
        }
    }
    Ok(())
}

fn substitute(template: &str, env: &BTreeMap<String, ParamValue>) -> String {
    let mut out = template.to_string();
    for (name, val) in env {
        let placeholder = format!("{{{{{name}}}}}");
        if out.contains(&placeholder) {
            out = out.replace(&placeholder, &val.as_template_str());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device_card_component() -> ComponentSpec {
        ComponentSpec {
            name: "DeviceCard".into(),
            params: vec![
                ParamSpec {
                    name: "title".into(),
                    param_type: ParamType::String,
                    required: true,
                    default: None,
                },
                ParamSpec {
                    name: "state".into(),
                    param_type: ParamType::StateRef,
                    required: true,
                    default: None,
                },
            ],
            nodes: vec![
                TemplateNode::Widget {
                    key: "label".into(),
                    kind: "Text".into(),
                    text: Some("{{title}}".into()),
                    bind: None,
                },
                TemplateNode::Widget {
                    key: "value".into(),
                    kind: "Label".into(),
                    text: None,
                    bind: Some("{{state}}".into()),
                },
            ],
        }
    }

    #[test]
    fn expands_two_instances_with_independent_state_bindings() {
        let doc = UiDocument {
            components: vec![device_card_component()],
            root: vec![
                TemplateNode::Instance {
                    key: "living".into(),
                    component: "DeviceCard".into(),
                    args: BTreeMap::from([
                        ("title".into(), ParamValue::String("Living".into())),
                        ("state".into(), ParamValue::String("temp.living".into())),
                    ]),
                },
                TemplateNode::Instance {
                    key: "bedroom".into(),
                    component: "DeviceCard".into(),
                    args: BTreeMap::from([
                        ("title".into(), ParamValue::String("Bedroom".into())),
                        ("state".into(), ParamValue::String("temp.bedroom".into())),
                    ]),
                },
            ],
        };

        let result = expand_document_default(&doc).expect("expand ok");
        assert_eq!(result.estimated_nodes, 4);
        assert_eq!(result.nodes.len(), 4);
        assert_eq!(result.nodes[0].id, "living.label");
        assert_eq!(result.nodes[0].text.as_deref(), Some("Living"));
        assert_eq!(result.nodes[1].id, "living.value");
        assert_eq!(result.nodes[1].bind.as_deref(), Some("temp.living"));
        assert_eq!(result.nodes[2].id, "bedroom.label");
        assert_eq!(result.nodes[2].text.as_deref(), Some("Bedroom"));
        assert_eq!(result.nodes[3].id, "bedroom.value");
        assert_eq!(result.nodes[3].bind.as_deref(), Some("temp.bedroom"));
    }

    #[test]
    fn rejects_missing_required_parameter() {
        let doc = UiDocument {
            components: vec![device_card_component()],
            root: vec![TemplateNode::Instance {
                key: "living".into(),
                component: "DeviceCard".into(),
                args: BTreeMap::from([("title".into(), ParamValue::String("Living".into()))]),
            }],
        };

        let err = expand_document_default(&doc).expect_err("should fail");
        assert!(err.to_string().contains("missing required parameter `state`"));
    }

    #[test]
    fn rejects_parameter_type_mismatch() {
        let doc = UiDocument {
            components: vec![device_card_component()],
            root: vec![TemplateNode::Instance {
                key: "living".into(),
                component: "DeviceCard".into(),
                args: BTreeMap::from([
                    ("title".into(), ParamValue::Int(42)),
                    ("state".into(), ParamValue::String("temp.living".into())),
                ]),
            }],
        };

        let err = expand_document_default(&doc).expect_err("should fail");
        assert!(err.to_string().contains("expects `String`, got `int`"));
    }

    #[test]
    fn rejects_recursive_instantiation() {
        let doc = UiDocument {
            components: vec![ComponentSpec {
                name: "SelfLoop".into(),
                params: vec![],
                nodes: vec![TemplateNode::Instance {
                    key: "inner".into(),
                    component: "SelfLoop".into(),
                    args: BTreeMap::new(),
                }],
            }],
            root: vec![TemplateNode::Instance {
                key: "root_loop".into(),
                component: "SelfLoop".into(),
                args: BTreeMap::new(),
            }],
        };

        let err = expand_document_default(&doc).expect_err("should fail");
        assert!(err.to_string().contains("recursive component instantiation"));
    }

    #[test]
    fn rejects_duplicate_local_key() {
        let mut comp = device_card_component();
        comp.nodes.push(TemplateNode::Widget {
            key: "label".into(),
            kind: "Text".into(),
            text: Some("Dup".into()),
            bind: None,
        });
        let doc = UiDocument {
            components: vec![comp],
            root: vec![],
        };

        let err = expand_document_default(&doc).expect_err("should fail");
        assert!(err.to_string().contains("duplicate local key `label`"));
    }

    #[test]
    fn rejects_when_estimated_nodes_exceed_max_ui_nodes() {
        let root = (0..(MAX_UI_NODES / 2 + 1))
            .map(|i| TemplateNode::Instance {
                key: format!("card_{i}"),
                component: "DeviceCard".into(),
                args: BTreeMap::from([
                    ("title".into(), ParamValue::String(format!("Card {i}"))),
                    ("state".into(), ParamValue::String(format!("temp.c{i}"))),
                ]),
            })
            .collect();
        let doc = UiDocument {
            components: vec![device_card_component()],
            root,
        };

        let err = expand_document_default(&doc).expect_err("should fail");
        assert!(err.to_string().contains("exceeds MAX_UI_NODES"));
    }
}
