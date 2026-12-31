//! Compile-time UTF-8 byte-length diagnostics for fixed-capacity declarative UI fields.
//!
//! Host-side counterpart to `mio_embedded::declarative::NodeKind` (`FixedText<N>` fields).
//! Checks declared text literals before codegen or runtime append so truncation risk is
//! reported with node id, field name, required UTF-8 byte length, and field capacity.

use serde::Serialize;

/// Fixed-capacity UTF-8 byte limits mirroring `mio_embedded::declarative::NodeKind`.
pub fn field_capacity(node_kind: &str, field: &str) -> Option<usize> {
    match (node_kind, field) {
        ("heading", "text") => Some(48),
        ("label", "text") => Some(48),
        ("badge", "text") => Some(24),
        ("button", "label") => Some(24),
        ("toggle", "label") => Some(24),
        ("alert", "title") => Some(32),
        ("alert", "message") => Some(48),
        (_, "id") => Some(24),
        ("spec", "title") => Some(48),
        _ => None,
    }
}

/// Unescapes standard DSL/Rust string escapes (`\n`, `\r`, `\t`, `\\`, `\"`, `\'`, `\u{...}`)
/// so byte length is measured on the actual UTF-8 text stored in `FixedText<N>`.
pub fn unescape_dsl_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('\'') => out.push('\''),
            Some('u') if chars.peek() == Some(&'{') => {
                let _ = chars.next();
                let mut hex = String::new();
                for hc in chars.by_ref() {
                    if hc == '}' {
                        break;
                    }
                    hex.push(hc);
                }
                if let Ok(code) = u32::from_str_radix(hex.trim(), 16)
                    && let Some(uc) = char::from_u32(code)
                {
                    out.push(uc);
                }
            }
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

/// Input declaration for a single fixed-capacity text field on a declarative node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DslFieldInput<'a> {
    pub node_id: &'a str,
    pub node_kind: &'a str,
    pub field: &'a str,
    pub raw_text: &'a str,
}

/// Diagnostic emitted when a declared field exceeds its `FixedText<N>` capacity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DslLengthDiagnostic {
    pub node_id: String,
    pub node_kind: String,
    pub field: String,
    pub required_bytes: usize,
    pub capacity: usize,
}

impl DslLengthDiagnostic {
    pub fn format_message(&self) -> String {
        format!(
            "node `{}` ({}.{}): required {} UTF-8 bytes exceeds FixedText<{}> capacity",
            self.node_id, self.node_kind, self.field, self.required_bytes, self.capacity
        )
    }
}

/// Result of checking a batch of declarative fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DslCheckResult {
    pub status: &'static str,
    pub strict: bool,
    pub diagnostics: Vec<DslLengthDiagnostic>,
    /// Unescaped field values emitted for downstream generation.
    /// In strict mode, this is empty whenever any diagnostic is reported so no partial text leaks.
    pub emitted_fields: Vec<(String, String, String)>,
}

/// Checks UTF-8 byte lengths of unescaped DSL text against `NodeKind` `FixedText<N>` capacities.
pub fn check_fields(fields: &[DslFieldInput<'_>], strict: bool) -> DslCheckResult {
    let mut diagnostics = Vec::new();
    let mut emitted = Vec::with_capacity(fields.len());

    for item in fields {
        let Some(capacity) = field_capacity(item.node_kind, item.field) else {
            continue;
        };
        let text = unescape_dsl_text(item.raw_text);
        let required_bytes = text.len();
        if required_bytes > capacity {
            diagnostics.push(DslLengthDiagnostic {
                node_id: item.node_id.to_owned(),
                node_kind: item.node_kind.to_owned(),
                field: item.field.to_owned(),
                required_bytes,
                capacity,
            });
        } else {
            emitted.push((item.node_id.to_owned(), item.field.to_owned(), text));
        }
    }

    let has_errors = !diagnostics.is_empty();
    if strict && has_errors {
        emitted.clear();
    }

    DslCheckResult {
        status: if has_errors { "error" } else { "ok" },
        strict,
        diagnostics,
        emitted_fields: emitted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_24_and_48_boundaries() {
        let ok_24 = "a".repeat(24);
        let over_24 = "a".repeat(25);
        let ok_48 = "b".repeat(48);
        let over_48 = "b".repeat(49);

        let inputs = [
            DslFieldInput { node_id: "btn_ok", node_kind: "button", field: "label", raw_text: &ok_24 },
            DslFieldInput { node_id: "btn_ov", node_kind: "button", field: "label", raw_text: &over_24 },
            DslFieldInput { node_id: "lbl_ok", node_kind: "label", field: "text", raw_text: &ok_48 },
            DslFieldInput { node_id: "lbl_ov", node_kind: "label", field: "text", raw_text: &over_48 },
        ];

        let res = check_fields(&inputs, true);
        assert_eq!(res.status, "error");
        assert_eq!(res.diagnostics.len(), 2);
        assert!(res.emitted_fields.is_empty(), "strict mode must not emit partial output");

        let d0 = &res.diagnostics[0];
        assert_eq!(d0.node_id, "btn_ov");
        assert_eq!(d0.node_kind, "button");
        assert_eq!(d0.field, "label");
        assert_eq!(d0.required_bytes, 25);
        assert_eq!(d0.capacity, 24);
        assert!(d0.format_message().contains("btn_ov"));
        assert!(d0.format_message().contains("25"));
        assert!(d0.format_message().contains("24"));

        let d1 = &res.diagnostics[1];
        assert_eq!(d1.node_id, "lbl_ov");
        assert_eq!(d1.required_bytes, 49);
        assert_eq!(d1.capacity, 48);
    }

    #[test]
    fn mixed_cjk_and_ascii_utf8_bytes() {
        // 8 CJK chars (24 bytes) fits badge.text (24)
        let exact_cjk = "测试文字长度刚好";
        assert_eq!(exact_cjk.len(), 24);
        let ok = check_fields(
            &[DslFieldInput { node_id: "b1", node_kind: "badge", field: "text", raw_text: exact_cjk }],
            true,
        );
        assert_eq!(ok.status, "ok");
        assert_eq!(ok.emitted_fields.len(), 1);

        // 7 CJK chars (21 bytes) + 4 ASCII chars (4 bytes) = 25 bytes > 24
        let mixed_over = "测试文字长度刚abcd";
        assert_eq!(mixed_over.len(), 25);
        let err = check_fields(
            &[DslFieldInput { node_id: "b2", node_kind: "badge", field: "text", raw_text: mixed_over }],
            true,
        );
        assert_eq!(err.status, "error");
        assert_eq!(err.diagnostics[0].required_bytes, 25);
        assert_eq!(err.diagnostics[0].capacity, 24);
    }

    #[test]
    fn escaped_text_measured_after_unescaping() {
        // `\n` (2 raw chars) -> 1 UTF-8 byte; 24 raw `\n` sequences -> 24 bytes (fits button.label)
        let escaped_24 = "\\n".repeat(24);
        assert_eq!(unescape_dsl_text(&escaped_24).len(), 24);
        let ok = check_fields(
            &[DslFieldInput { node_id: "t1", node_kind: "toggle", field: "label", raw_text: &escaped_24 }],
            true,
        );
        assert_eq!(ok.status, "ok");

        // `\u{4E2D}` (8 raw chars) -> `中` (3 UTF-8 bytes); 9x -> 27 bytes > 24
        let escaped_cjk = "\\u{4E2D}".repeat(9);
        assert_eq!(unescape_dsl_text(&escaped_cjk).len(), 27);
        let err = check_fields(
            &[DslFieldInput { node_id: "t2", node_kind: "toggle", field: "label", raw_text: &escaped_cjk }],
            true,
        );
        assert_eq!(err.status, "error");
        assert_eq!(err.diagnostics[0].required_bytes, 27);
        assert_eq!(err.diagnostics[0].capacity, 24);
    }
}
