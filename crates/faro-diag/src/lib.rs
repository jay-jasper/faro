use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub file: String,
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(file: impl Into<String>, start: usize, end: usize) -> Self {
        Self {
            file: file.into(),
            start,
            end,
        }
    }

    pub fn merge(&self, other: &Span) -> Span {
        Span {
            file: self.file.clone(),
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchEdit {
    pub file: String,
    pub start: usize,
    pub end: usize,
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedPatch {
    pub title: String,
    pub verified: bool,
    pub blocked_by: Option<String>,
    pub edits: Vec<PatchEdit>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonValue {
    Str(String),
    Int(i64),
    Bool(bool),
    List(Vec<JsonValue>),
    Null,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    pub span: Span,
    pub message: String,
    pub context: BTreeMap<String, JsonValue>,
    pub verified_patches: Vec<VerifiedPatch>,
}

impl Diagnostic {
    pub fn error(code: impl Into<String>, span: Span, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            severity: Severity::Error,
            span,
            message: message.into(),
            context: BTreeMap::new(),
            verified_patches: Vec::new(),
        }
    }

    pub fn with_context(mut self, key: impl Into<String>, value: JsonValue) -> Self {
        self.context.insert(key.into(), value);
        self
    }

    pub fn with_patch(mut self, patch: VerifiedPatch) -> Self {
        self.verified_patches.push(patch);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckReport {
    pub ok: bool,
    pub elapsed_ms: u64,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn write_json_value(out: &mut String, value: &JsonValue) {
    match value {
        JsonValue::Str(s) => out.push_str(&escape_json_str(s)),
        JsonValue::Int(n) => {
            let _ = write!(out, "{n}");
        }
        JsonValue::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        JsonValue::Null => out.push_str("null"),
        JsonValue::List(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_json_value(out, item);
            }
            out.push(']');
        }
    }
}

fn write_patch_edit(out: &mut String, edit: &PatchEdit) {
    let _ = write!(
        out,
        r#"{{"file":{},"start":{},"end":{},"replacement":{}}}"#,
        escape_json_str(&edit.file),
        edit.start,
        edit.end,
        escape_json_str(&edit.replacement)
    );
}

fn write_verified_patch(out: &mut String, patch: &VerifiedPatch) {
    let _ = write!(
        out,
        r#"{{"title":{},"verified":{}"#,
        escape_json_str(&patch.title),
        if patch.verified { "true" } else { "false" }
    );
    if let Some(ref reason) = patch.blocked_by {
        let _ = write!(out, r#","blocked_by":{}"#, escape_json_str(reason));
    }
    out.push_str(r#","edits":["#);
    for (idx, edit) in patch.edits.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        write_patch_edit(out, edit);
    }
    out.push_str("]}");
}

pub fn write_diagnostic(out: &mut String, diag: &Diagnostic) {
    let _ = write!(
        out,
        r#"{{"code":{},"severity":{},"span":{{"file":{},"start":{},"end":{}}},"message":{},"context":{{"#,
        escape_json_str(&diag.code),
        escape_json_str(diag.severity.as_str()),
        escape_json_str(&diag.span.file),
        diag.span.start,
        diag.span.end,
        escape_json_str(&diag.message)
    );
    for (idx, (k, v)) in diag.context.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(&escape_json_str(k));
        out.push(':');
        write_json_value(out, v);
    }
    out.push_str(r#"},"verified_patches":["#);
    for (idx, patch) in diag.verified_patches.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        write_verified_patch(out, patch);
    }
    out.push_str("]}");
}

impl CheckReport {
    pub fn to_json(&self) -> String {
        let mut out = String::new();
        let _ = write!(
            out,
            r#"{{"ok":{},"elapsed_ms":{},"diagnostics":["#,
            if self.ok { "true" } else { "false" },
            self.elapsed_ms
        );
        for (idx, diag) in self.diagnostics.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            write_diagnostic(&mut out, diag);
        }
        out.push_str("]}");
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_empty_ok_report() {
        let report = CheckReport {
            ok: true,
            elapsed_ms: 4,
            diagnostics: vec![],
        };
        assert_eq!(
            report.to_json(),
            r#"{"ok":true,"elapsed_ms":4,"diagnostics":[]}"#
        );
    }

    #[test]
    fn serializes_diagnostic_matching_spec_10_3_schema() {
        let mut ctx = BTreeMap::new();
        ctx.insert("fn".into(), JsonValue::Str("console_log".into()));
        ctx.insert(
            "declared_caps".into(),
            JsonValue::List(vec![JsonValue::Str("Uart".into())]),
        );

        let diag = Diagnostic {
            code: "E_CAP_MISSING".into(),
            severity: Severity::Error,
            span: Span::new("kernel/console.faro", 214, 251),
            message: "Call requires \"Alloc\"\nline2".into(),
            context: ctx,
            verified_patches: vec![
                VerifiedPatch {
                    title: "Fix A".into(),
                    verified: true,
                    blocked_by: None,
                    edits: vec![PatchEdit {
                        file: "kernel/console.faro".into(),
                        start: 214,
                        end: 251,
                        replacement: "ok()".into(),
                    }],
                },
                VerifiedPatch {
                    title: "Fix B".into(),
                    verified: false,
                    blocked_by: Some("E_CAP_MISSING at main.faro".into()),
                    edits: vec![],
                },
            ],
        };
        let report = CheckReport {
            ok: false,
            elapsed_ms: 12,
            diagnostics: vec![diag],
        };
        let json = report.to_json();
        assert!(json.contains(r#""ok":false"#));
        assert!(json.contains(r#""elapsed_ms":12"#));
        assert!(json.contains(r#""code":"E_CAP_MISSING""#));
        assert!(json.contains(r#""severity":"error""#));
        assert!(json.contains(r#""span":{"file":"kernel/console.faro","start":214,"end":251}"#));
        assert!(json.contains(r#""message":"Call requires \"Alloc\"\nline2""#));
        assert!(json.contains(r#""declared_caps":["Uart"]"#));
        assert!(json.contains(r#""verified":true,"edits":[{"#));
        assert!(!json.contains(r#""blocked_by":null"#));
        assert!(json.contains(r#""verified":false,"blocked_by":"E_CAP_MISSING at main.faro""#));
    }

    #[test]
    fn escapes_control_characters_and_backslashes() {
        assert_eq!(escape_json_str("a\\b\t\r\x07"), r#""a\\b\t\r\u0007""#);
    }

    #[test]
    fn span_merge_combines_bounds() {
        let a = Span::new("a.faro", 10, 15);
        let b = Span::new("a.faro", 20, 30);
        assert_eq!(a.merge(&b), Span::new("a.faro", 10, 30));
    }
}
