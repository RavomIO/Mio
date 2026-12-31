//! Static declarative UI compiler (`mio-ui compile-ui`).
//!
//! Parses and validates a `UiSpec` DSL file at build time and emits `#![no_std]`,
//! zero-heap Rust constants and a builder function so firmware can drop runtime
//! DSL parsing (`parse_dsl`) in release builds.

use anyhow::{Result, bail};
use mio_embedded::{
    ButtonVariant, Color, LayoutAxis, LayoutConstraint, NodeKind, SizeConstraint, SpecError,
    ThemeToken, Tone, UiNode, UiSpec,
};
use std::fmt::Write as _;

/// Generates `#![no_std]`, zero-heap Rust code for a validated [`UiSpec`].
pub fn compile_dsl_to_rust(dsl: &str, name: &str) -> Result<String> {
    validate_ident(name)?;
    let spec = UiSpec::parse_dsl(dsl).map_err(|err| anyhow::anyhow!("{}", format_spec_error(err)))?;
    Ok(emit_rust(&spec, name))
}

fn validate_ident(name: &str) -> Result<()> {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        bail!("symbol name must not be empty");
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        bail!("invalid Rust identifier `{name}`: must start with ASCII letter or `_`");
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        bail!("invalid Rust identifier `{name}`: only ASCII letters, digits, and `_` are allowed");
    }
    Ok(())
}

/// Formats a [`SpecError`] with clear build-time location information.
pub fn format_spec_error(err: SpecError) -> String {
    match err {
        SpecError::EmptySpec => "UI spec is empty (at least one node is required)".to_owned(),
        SpecError::TooManyNodes => format!(
            "UI spec exceeds MAX_UI_NODES ({})",
            mio_embedded::MAX_UI_NODES
        ),
        SpecError::UnsupportedVersion(v) => format!("unsupported UI spec schema version: {v}"),
        SpecError::InvalidRoot => "root node (index 0) must be a container with no parent".to_owned(),
        SpecError::InvalidParent(idx) => {
            format!("node index {idx} references an invalid parent (must precede child node)")
        }
        SpecError::NonContainerParent(idx) => {
            format!("parent node index {idx} is not a container")
        }
        SpecError::DuplicateId => "UI spec contains duplicate node id".to_owned(),
        SpecError::InvalidPercent(p) => format!("invalid progress percent {p} (expected 0..=100)"),
        SpecError::InvalidClamp => "invalid clamp(min, max) constraint (expected min <= max)".to_owned(),
        SpecError::InvalidSpacer => "invalid spacer size (expected non-negative value)".to_owned(),
        SpecError::NotFound => "referenced node id not found".to_owned(),
        SpecError::BufferTooSmall => "buffer too small for UI spec output".to_owned(),
        SpecError::Parse { line, kind } => {
            format!("DSL parse error at line {line}: {kind:?}")
        }
    }
}

fn fmt_color(c: Color) -> String {
    format!("Color::rgb({}, {}, {})", c.r, c.g, c.b)
}

fn fmt_opt_color(c: Option<Color>) -> String {
    match c {
        Some(c) => format!("Some({})", fmt_color(c)),
        None => "None".to_owned(),
    }
}

fn fmt_theme(t: ThemeToken) -> &'static str {
    match t {
        ThemeToken::Dark => "ThemeToken::Dark",
        ThemeToken::Mono => "ThemeToken::Mono",
        ThemeToken::MonoLight => "ThemeToken::MonoLight",
        ThemeToken::Auto => "ThemeToken::Auto",
    }
}

fn fmt_axis(a: LayoutAxis) -> &'static str {
    match a {
        LayoutAxis::Col => "LayoutAxis::Col",
        LayoutAxis::Row => "LayoutAxis::Row",
        LayoutAxis::Responsive => "LayoutAxis::Responsive",
        LayoutAxis::Adaptive => "LayoutAxis::Adaptive",
    }
}

fn fmt_size(s: SizeConstraint) -> String {
    match s {
        SizeConstraint::Auto => "SizeConstraint::Auto".to_owned(),
        SizeConstraint::Fill => "SizeConstraint::Fill".to_owned(),
        SizeConstraint::Fixed(v) => format!("SizeConstraint::Fixed({v})"),
        SizeConstraint::Percent(p) => format!("SizeConstraint::Percent({p})"),
        SizeConstraint::Clamp { min, max } => format!("SizeConstraint::Clamp {{ min: {min}, max: {max} }}"),
    }
}

fn fmt_tone(t: Tone) -> &'static str {
    match t {
        Tone::Neutral => "Tone::Neutral",
        Tone::Info => "Tone::Info",
        Tone::Success => "Tone::Success",
        Tone::Warning => "Tone::Warning",
        Tone::Danger => "Tone::Danger",
    }
}

fn fmt_button_variant(v: ButtonVariant) -> &'static str {
    match v {
        ButtonVariant::Primary => "ButtonVariant::Primary",
        ButtonVariant::Secondary => "ButtonVariant::Secondary",
        ButtonVariant::Outline => "ButtonVariant::Outline",
        ButtonVariant::Ghost => "ButtonVariant::Ghost",
        ButtonVariant::Danger => "ButtonVariant::Danger",
    }
}

fn fmt_fixed_text_expr<const N: usize>(text: &mio_embedded::FixedText<N>) -> String {
    format!(
        "{{ let mut t = FixedText::<{N}>::new(); t.push_str({:?}); t }}",
        text.as_str()
    )
}

fn fmt_layout(l: &LayoutConstraint) -> String {
    let pad = match l.pad {
        Some(v) => format!("Some({v})"),
        None => "None".to_owned(),
    };
    let gap = match l.gap {
        Some(v) => format!("Some({v})"),
        None => "None".to_owned(),
    };
    format!(
        "LayoutConstraint {{ axis: {}, width: {}, height: {}, pad: {pad}, gap: {gap}, bordered: {} }}",
        fmt_axis(l.axis),
        fmt_size(l.width),
        fmt_size(l.height),
        l.bordered,
    )
}

fn fmt_node_kind(kind: &NodeKind) -> String {
    match kind {
        NodeKind::Container { layout } => {
            format!("NodeKind::Container {{ layout: {} }}", fmt_layout(layout))
        }
        NodeKind::Heading { text } => {
            format!("NodeKind::Heading {{ text: {} }}", fmt_fixed_text_expr(text))
        }
        NodeKind::Label { text } => {
            format!("NodeKind::Label {{ text: {} }}", fmt_fixed_text_expr(text))
        }
        NodeKind::Badge { text, tone } => format!(
            "NodeKind::Badge {{ text: {}, tone: {} }}",
            fmt_fixed_text_expr(text),
            fmt_tone(*tone)
        ),
        NodeKind::ProgressBar { percent, framed } => {
            format!("NodeKind::ProgressBar {{ percent: {percent}, framed: {framed} }}")
        }
        NodeKind::Button { label, variant } => format!(
            "NodeKind::Button {{ label: {}, variant: {} }}",
            fmt_fixed_text_expr(label),
            fmt_button_variant(*variant)
        ),
        NodeKind::Toggle { label, checked } => format!(
            "NodeKind::Toggle {{ label: {}, checked: {checked} }}",
            fmt_fixed_text_expr(label)
        ),
        NodeKind::Divider => "NodeKind::Divider".to_owned(),
        NodeKind::Spacer { size } => format!("NodeKind::Spacer {{ size: {size} }}"),
        NodeKind::Alert {
            tone,
            title,
            message,
        } => format!(
            "NodeKind::Alert {{ tone: {}, title: {}, message: {} }}",
            fmt_tone(*tone),
            fmt_fixed_text_expr(title),
            fmt_fixed_text_expr(message)
        ),
    }
}

fn emit_rust(spec: &UiSpec, name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    let lower = name.to_ascii_lowercase();
    let nodes = spec.nodes();

    let mut out = String::new();
    let _ = writeln!(out, "// @generated by `mio-ui compile-ui`. Do not edit by hand.");
    let _ = writeln!(
        out,
        "// Static `#![no_std]`, zero-heap declarative UI tables (no runtime `parse_dsl`)."
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "use mio_embedded::ui::{{ButtonVariant, Tone}};");
    let _ = writeln!(
        out,
        "use mio_embedded::{{Color, FixedText, LayoutAxis, LayoutConstraint, NodeKind, SizeConstraint, ThemeToken, UiNode, UiSpec, VisibilityMask}};"
    );
    let _ = writeln!(out);
    let _ = writeln!(out, "pub const {upper}_VERSION: u16 = {};", spec.version);
    let _ = writeln!(
        out,
        "pub const {upper}_TITLE: &str = {:?};",
        spec.title.as_str()
    );
    let _ = writeln!(
        out,
        "pub const {upper}_THEME: ThemeToken = {};",
        fmt_theme(spec.theme)
    );
    let _ = writeln!(out, "pub const {upper}_NODE_COUNT: usize = {};", nodes.len());
    let _ = writeln!(out, "pub const {upper}_NODE_IDS: &[&str] = &[");
    for node in nodes {
        let _ = writeln!(out, "    {:?},", node.id.as_str());
    }
    let _ = writeln!(out, "];");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "/// Builds the pre-validated [`UiSpec`] directly without runtime DSL parsing."
    );
    let _ = writeln!(out, "pub fn build_{lower}() -> UiSpec {{");
    let _ = writeln!(out, "    let mut spec = UiSpec::new({upper}_TITLE);");
    let _ = writeln!(out, "    spec.version = {upper}_VERSION;");
    let _ = writeln!(out, "    spec.theme = {upper}_THEME;");
    if spec.accent_override.is_some() {
        let _ = writeln!(
            out,
            "    spec.accent_override = {};",
            fmt_opt_color(spec.accent_override)
        );
    }
    if spec.bar_fg_override.is_some() {
        let _ = writeln!(
            out,
            "    spec.bar_fg_override = {};",
            fmt_opt_color(spec.bar_fg_override)
        );
    }
    for (idx, node) in nodes.iter().enumerate() {
        emit_node(&mut out, idx, node);
    }
    let _ = writeln!(out, "    spec");
    let _ = writeln!(out, "}}");
    out
}

fn emit_node(out: &mut String, idx: usize, node: &UiNode) {
    let parent = match node.parent {
        Some(p) => format!("Some({p})"),
        None => "None".to_owned(),
    };
    let _ = writeln!(
        out,
        "    let _ = spec.push_node(UiNode::new({:?}, {parent}, {}).with_visibility(VisibilityMask(0b{:03b}))); // [{idx}]",
        node.id.as_str(),
        fmt_node_kind(&node.kind),
        node.visibility.0 & 0b111,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_DSL: &str = "\
version = 1
title = Device Status
theme = dark

[node root]
kind = container
axis = col
pad = 6
gap = 4

[node header]
parent = root
kind = heading
text = Mio Panel

[node status_badge]
parent = root
kind = badge
text = OK
tone = success

[node load_bar]
parent = root
kind = progress
percent = 65
framed = true
";

    #[test]
    fn compiles_valid_dsl_without_runtime_parser() {
        let code = compile_dsl_to_rust(SAMPLE_DSL, "DASHBOARD").expect("compile should succeed");
        assert!(code.contains("pub const DASHBOARD_VERSION: u16 = 1;"));
        assert!(code.contains("pub const DASHBOARD_TITLE: &str = \"Device Status\";"));
        assert!(code.contains("pub const DASHBOARD_THEME: ThemeToken = ThemeToken::Dark;"));
        assert!(code.contains("pub const DASHBOARD_NODE_COUNT: usize = 4;"));
        assert!(code.contains("pub fn build_dashboard() -> UiSpec"));
        assert!(!code.contains("parse_dsl("));
        assert!(code.contains("\"root\""));
        assert!(code.contains("\"header\""));
        assert!(code.contains("\"status_badge\""));
        assert!(code.contains("\"load_bar\""));
    }

    #[test]
    fn rejects_non_container_parent_at_build_time() {
        let bad = "\
version = 1
title = Bad

[node root]
kind = container

[node title]
parent = root
kind = heading
text = Hello

[node child]
parent = title
kind = label
text = Illegal
";
        let err = compile_dsl_to_rust(bad, "BAD").unwrap_err().to_string();
        assert!(
            err.contains("not a container") && err.contains("parent node index 1"),
            "unexpected error message: {err}"
        );
    }

    #[test]
    fn rejects_unknown_parent_with_line_number() {
        let bad = "\
version = 1
title = Bad

[node root]
kind = container

[node orphan]
parent = missing
kind = label
text = Oops
";
        let err = compile_dsl_to_rust(bad, "BAD").unwrap_err().to_string();
        assert!(
            err.contains("line ") && err.contains("UnknownParent"),
            "unexpected error message: {err}"
        );
    }

    #[test]
    fn rejects_invalid_symbol_name() {
        let err = compile_dsl_to_rust(SAMPLE_DSL, "123-bad")
            .unwrap_err()
            .to_string();
        assert!(err.contains("invalid Rust identifier"), "unexpected: {err}");
    }
}
