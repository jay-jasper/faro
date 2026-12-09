use faro_audit::{audit_single_source, audit_workspace, AuditReport};
use faro_check::SourceFile;

#[derive(Debug, Clone, PartialEq, Eq)]
enum JsonVal {
    Null,
    Bool(bool),
    Number(String),
    Str(String),
    Array(Vec<JsonVal>),
    Object(Vec<(String, JsonVal)>),
}

impl JsonVal {
    fn get(&self, key: &str) -> Option<&JsonVal> {
        match self {
            JsonVal::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            JsonVal::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            JsonVal::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[JsonVal]> {
        match self {
            JsonVal::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\n' | b'\r' | b'\t') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_root(&mut self) -> Result<JsonVal, String> {
        self.skip_ws();
        let val = self.parse_value()?;
        self.skip_ws();
        if self.pos != self.bytes.len() {
            return Err(format!(
                "trailing bytes at offset {}: {:?}",
                self.pos,
                &self.bytes[self.pos..]
            ));
        }
        Ok(val)
    }

    fn parse_value(&mut self) -> Result<JsonVal, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(JsonVal::Str),
            Some(b't') => self.expect_literal(b"true", JsonVal::Bool(true)),
            Some(b'f') => self.expect_literal(b"false", JsonVal::Bool(false)),
            Some(b'n') => self.expect_literal(b"null", JsonVal::Null),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            Some(other) => Err(format!("unexpected byte {other:?} at {}", self.pos)),
            None => Err("unexpected EOF".into()),
        }
    }

    fn expect_literal(&mut self, lit: &[u8], val: JsonVal) -> Result<JsonVal, String> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(format!("expected literal at {}", self.pos))
        }
    }

    fn parse_object(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected object key string at {}", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' at {}", self.pos));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Object(entries));
                }
                other => {
                    return Err(format!(
                        "expected ',' or '}}' at {}, got {other:?}",
                        self.pos
                    ))
                }
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Array(items));
                }
                other => {
                    return Err(format!(
                        "expected ',' or ']' at {}, got {other:?}",
                        self.pos
                    ))
                }
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.pos += 1; // '"'
        let mut out = String::new();
        while let Some(&b) = self.bytes.get(self.pos) {
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b < 0x20 {
                return Err(format!("unescaped control byte {b:#x} at {}", self.pos));
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| "unterminated escape".to_string())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hex = self
                            .bytes
                            .get(self.pos..self.pos + 4)
                            .ok_or_else(|| "short \\u escape".to_string())?;
                        let hex_str = std::str::from_utf8(hex).map_err(|e| e.to_string())?;
                        let code = u32::from_str_radix(hex_str, 16)
                            .map_err(|e| format!("bad \\u escape {hex_str}: {e}"))?;
                        self.pos += 4;
                        if let Some(ch) = char::from_u32(code) {
                            out.push(ch);
                        } else {
                            out.push('\u{FFFD}');
                        }
                    }
                    other => return Err(format!("invalid escape \\{other} at {}", self.pos)),
                }
            } else {
                let s = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|e| format!("invalid utf8: {e}"))?;
                let ch = s
                    .chars()
                    .next()
                    .ok_or_else(|| "unexpected EOF".to_string())?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("unterminated JSON string".into())
    }

    fn parse_number(&mut self) -> Result<JsonVal, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid number at {}", self.pos)),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("invalid fraction at {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("invalid exponent at {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos]).map_err(|e| e.to_string())?;
        Ok(JsonVal::Number(slice.to_string()))
    }
}

fn parse_json_strict(input: &str) -> JsonVal {
    JsonParser::new(input)
        .parse_root()
        .unwrap_or_else(|e| panic!("invalid JSON: {e}\nJSON was:\n{input}"))
}

fn assert_no_body_tokens(text: &str, body_tokens: &[&str]) {
    for tok in body_tokens {
        assert!(
            !text.contains(tok),
            "implementation body token {tok:?} leaked into audit text:\n{text}"
        );
    }
}

fn assert_valid_json_and_deterministic(report: &AuditReport) -> JsonVal {
    let j1 = report.to_json();
    let j2 = report.to_json();
    assert_eq!(j1, j2, "to_json must be deterministic");
    parse_json_strict(&j1)
}

#[test]
fn audits_01_ledger_contract_text_and_json() {
    let src = include_str!("../../../spec/examples/valid/01_ledger_contract.faro");
    let report = audit_single_source("01_ledger_contract.faro", src);
    assert!(report.ok, "diagnostics: {:?}", report.diagnostics);

    let text = report.to_text(false);
    assert!(text.contains("=== module: 01_ledger_contract.faro ==="));
    assert!(text.contains("struct Account"));
    assert!(text.contains("[trivial · sendable]"));
    assert!(text.contains("(cross-module read-only)"));
    assert!(text.contains("enum LedgerErr"));
    assert!(text.contains("Insufficient"));
    assert!(text.contains("Frozen"));
    assert!(text.contains("pub fn debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr"));
    assert!(text.contains("uses [Clock]"));
    assert!(text.contains("alloc: no"));
    assert!(text.contains("suspends: no"));
    assert!(text.contains("unsafe: none"));
    assert!(text.contains("LedgerErr.Frozen | LedgerErr.Insufficient"));
    assert!(text.contains("contract"));
    assert!(text.contains("require amount > 0"));
    assert!(text.contains("ensure"));
    assert!(text.contains("result == old(acc.balance) - amount"));
    assert!(text.contains("onfail"));
    assert!(text.contains("acc.updated_at == old(acc.updated_at)"));
    assert_no_body_tokens(
        &text,
        &[
            "Clock.now()",
            "if acc.frozen",
            "if acc.balance < amount",
            "acc.updated_at = Clock.now()",
        ],
    );

    let json = assert_valid_json_and_deterministic(&report);
    assert_eq!(json.get("ok").and_then(JsonVal::as_bool), Some(true));
    let modules = json.get("modules").and_then(JsonVal::as_array).unwrap();
    assert_eq!(modules.len(), 1);
    let m0 = &modules[0];
    assert_eq!(
        m0.get("module").and_then(JsonVal::as_str),
        Some("01_ledger_contract.faro")
    );
    let pub_fns = m0.get("pub_fns").and_then(JsonVal::as_array).unwrap();
    assert_eq!(pub_fns.len(), 1);
    let errs = pub_fns[0]
        .get("inferred_errors")
        .and_then(JsonVal::as_array)
        .unwrap();
    let err_strs: Vec<&str> = errs.iter().filter_map(JsonVal::as_str).collect();
    assert_eq!(err_strs, vec!["LedgerErr.Frozen", "LedgerErr.Insufficient"]);
}

#[test]
fn audits_02_view_lexer_text_and_json() {
    let src = include_str!("../../../spec/examples/valid/02_view_lexer.faro");
    let report = audit_single_source("02_view_lexer.faro", src);
    assert!(report.ok, "diagnostics: {:?}", report.diagnostics);

    let collapsed = report.to_text(false);
    assert!(collapsed.contains("=== module: 02_view_lexer.faro ==="));
    assert!(collapsed.contains("view struct Lexer"));
    assert!(collapsed.contains("view struct Word"));
    assert!(collapsed.contains("view struct Lexer   [view · sendable]"));
    assert!(collapsed.contains("view struct Word   [view · sendable]"));
    assert!(collapsed.contains("pub fn Lexer.new(src: str) -> Lexer"));
    assert!(collapsed.contains("pub fn Lexer.next(inout self) -> Option<Word>"));
    assert!(collapsed.contains("alloc: no"));
    assert!(collapsed.contains("private fns: 1 (use --show-private to expand)"));
    assert!(!collapsed.contains("first_and_last"));
    assert_no_body_tokens(&collapsed, &["self.src.byte_at", "0x20", "self.src.slice"]);

    let expanded = report.to_text(true);
    assert!(expanded.contains("first_and_last"));
    assert!(!expanded.contains("--show-private"));
    assert_no_body_tokens(&expanded, &["self.src.byte_at", "0x20", "self.src.slice"]);

    let json = assert_valid_json_and_deterministic(&report);
    let m0 = &json.get("modules").and_then(JsonVal::as_array).unwrap()[0];
    let priv_fns = m0.get("private_fns").and_then(JsonVal::as_array).unwrap();
    assert_eq!(priv_fns.len(), 1);
    assert_eq!(
        priv_fns[0].get("name").and_then(JsonVal::as_str),
        Some("first_and_last")
    );
}

#[test]
fn audits_05_systems_static_ffi_text_and_json() {
    let src = include_str!("../../../spec/examples/valid/05_systems_static_ffi.faro");
    let report = audit_single_source("05_systems_static_ffi.faro", src);
    assert!(report.ok, "diagnostics: {:?}", report.diagnostics);

    let text = report.to_text(false);
    assert!(text.contains("=== module: 05_systems_static_ffi.faro ==="));
    assert!(text.contains("unsafe inventory:"));
    assert!(text.contains("static_mut"));
    assert!(text.contains("BOOT_STACK"));
    assert!(text.contains("extern_decl"));
    assert!(text.contains("extern_call"));
    assert!(text.contains("memcmp"));
    assert!(text.contains("unsafe_block"));
    assert!(text.contains("hardware_asm"));
    assert_no_body_tokens(&text, &["TICKS.fetch_add", "Ordering.Relaxed"]);

    let json = assert_valid_json_and_deterministic(&report);
    let m0 = &json.get("modules").and_then(JsonVal::as_array).unwrap()[0];
    let unsafe_items = m0.get("unsafe_items").and_then(JsonVal::as_array).unwrap();
    let kinds: Vec<&str> = unsafe_items
        .iter()
        .filter_map(|u| u.get("kind").and_then(JsonVal::as_str))
        .collect();
    assert!(kinds.contains(&"static_mut"));
    assert!(kinds.contains(&"extern_decl"));
    assert!(kinds.contains(&"extern_call"));
    assert!(kinds.contains(&"unsafe_block"));
    assert!(kinds.contains(&"hardware_asm"));
}

#[test]
fn audits_06_kernel_uart_text_and_json() {
    let src = include_str!("../../../spec/examples/valid/06_kernel_uart.faro");
    let report = audit_single_source("06_kernel_uart.faro", src);
    assert!(report.ok, "diagnostics: {:?}", report.diagnostics);

    let collapsed = report.to_text(false);
    assert!(collapsed.contains("=== module: 06_kernel_uart.faro ==="));
    assert!(collapsed.contains("unique struct Ns16550"));
    assert!(collapsed.contains("alloc: no"));
    assert!(collapsed.contains("private fns: 1 (use --show-private to expand)"));
    assert!(collapsed.contains("cap bindings (with):"));
    assert!(collapsed.contains("kmain"));
    assert!(collapsed.contains("Uart"));
    assert!(collapsed.contains("inout Ns16550"));
    assert!(collapsed.contains("Hardware"));
    assert!(collapsed.contains("unsafe inventory:"));
    assert!(collapsed.contains("hardware_map"));
    assert!(collapsed.contains("0x1000_0000"));
    assert!(collapsed.contains("unsafe_block"));
    assert!(collapsed.contains("unique discard:"));
    assert!(collapsed.contains("Ns16550"));
    assert!(collapsed.contains("regs"));
    assert_no_body_tokens(&collapsed, &["\"hello, faro\\n\"", "0x20", "s.bytes()"]);

    let expanded = report.to_text(true);
    assert!(expanded.contains("console_print"));
    assert!(expanded.contains("uses [Uart]"));

    let json = assert_valid_json_and_deterministic(&report);
    let m0 = &json.get("modules").and_then(JsonVal::as_array).unwrap()[0];
    assert_eq!(
        m0.get("unique_discards")
            .and_then(JsonVal::as_array)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        m0.get("cap_bindings")
            .and_then(JsonVal::as_array)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn audits_08_ui_counter_view_text_and_json() {
    let src = include_str!("../../../spec/examples/valid/08_ui_counter_view.faro");
    let report = audit_single_source("08_ui_counter_view.faro", src);
    assert!(report.ok, "diagnostics: {:?}", report.diagnostics);

    let text = report.to_text(false);
    assert!(text.contains("=== module: 08_ui_counter_view.faro ==="));
    assert!(text.contains("pub fn counter_view(count: Signal<i32>) -> View"));
    assert!(text.contains("uses [Alloc, Ui]"));
    assert!(text.contains("alloc: yes"));
    assert_no_body_tokens(&text, &["ui.vstack", "\"Increment\"", "String.fmt"]);

    let json = assert_valid_json_and_deterministic(&report);
    let m0 = &json.get("modules").and_then(JsonVal::as_array).unwrap()[0];
    let fn0 = &m0.get("pub_fns").and_then(JsonVal::as_array).unwrap()[0];
    assert_eq!(fn0.get("alloc").and_then(JsonVal::as_bool), Some(true));
}

#[test]
fn audits_09_verify_find_text_and_json() {
    let src = include_str!("../../../spec/examples/valid/09_verify_find.faro");
    let report = audit_single_source("09_verify_find.faro", src);
    assert!(report.ok, "diagnostics: {:?}", report.diagnostics);

    let text = report.to_text(false);
    assert!(text.contains("=== module: 09_verify_find.faro ==="));
    assert!(text.contains("pub fn find(xs: Slice<u32>, key: u32) -> Option<usize>"));
    assert!(text.contains("contract"));
    assert!(text.contains("ensure match result"));
    assert!(text.contains("enabled (@verify)"));
    assert_no_body_tokens(&text, &["decreases xs.len() - i", "i = i + 1"]);

    let json = assert_valid_json_and_deterministic(&report);
    let m0 = &json.get("modules").and_then(JsonVal::as_array).unwrap()[0];
    let fn0 = &m0.get("pub_fns").and_then(JsonVal::as_array).unwrap()[0];
    let ver = fn0.get("verification").unwrap();
    assert_eq!(
        ver.get("tier3_status").and_then(JsonVal::as_str),
        Some("enabled (@verify)")
    );
}

#[test]
fn audits_multi_module_service_with_cap_binding_errors_and_private_helper() {
    let files = vec![
        SourceFile {
            name: "db.faro".into(),
            content: r#"pub enum DbErr { NotFound, Timeout }

pub cap Db {
    fn find(self, id: u64) -> u64 ! DbErr
}

pub struct PgDb {}

impl Db for PgDb uses [Net, Alloc] {
    fn find(self, id: u64) -> u64 ! DbErr {
        let _buf: Vec<u64> = Vec.new()
        if id == 0 { fail DbErr.NotFound }
        return id
    }
}
"#
            .into(),
        },
        SourceFile {
            name: "service.faro".into(),
            content: r#"pub enum ServiceErr { BadInput }

fn lookup_user(id: u64) -> u64 ! DbErr {
    return Db.find(id)?
}

/// Handles incoming lookup request.
pub fn handle(pg: PgDb, id: u64) -> u64 ! ServiceErr | DbErr uses [Net, Alloc] {
    if id == 999 {
        fail ServiceErr.BadInput
    }
    with { Db: pg } {
        return lookup_user(id)?
    }
}
"#
            .into(),
        },
    ];

    let report = audit_workspace(&files);
    assert!(report.ok, "diagnostics: {:?}", report.diagnostics);

    let collapsed = report.to_text(false);
    assert!(collapsed.contains("=== module: db.faro ==="));
    assert!(collapsed.contains("=== module: service.faro ==="));
    assert!(collapsed.contains("/// Handles incoming lookup request."));
    assert!(collapsed.contains("private fns: 1 (use --show-private to expand)"));
    assert!(!collapsed.contains("fn lookup_user"));
    assert!(collapsed.contains("cap bindings (with):"));
    assert!(collapsed.contains("in handle: Db -> PgDb"));
    assert!(collapsed.contains("digested: [Alloc, Net]"));
    assert!(collapsed.contains("DbErr.*"));
    assert!(collapsed.contains("ServiceErr.BadInput"));
    assert_no_body_tokens(&collapsed, &["id == 999", "Vec.new()"]);

    let expanded = report.to_text(true);
    assert!(expanded.contains("fn lookup_user"));
    assert!(expanded.contains("uses [Db]"));
    assert!(!expanded.contains("--show-private"));

    let json = assert_valid_json_and_deterministic(&report);
    let modules = json.get("modules").and_then(JsonVal::as_array).unwrap();
    assert_eq!(modules.len(), 2);
    let svc = &modules[1];
    assert_eq!(
        svc.get("module").and_then(JsonVal::as_str),
        Some("service.faro")
    );
    let handle_fn = &svc.get("pub_fns").and_then(JsonVal::as_array).unwrap()[0];
    let inferred: Vec<&str> = handle_fn
        .get("inferred_errors")
        .and_then(JsonVal::as_array)
        .unwrap()
        .iter()
        .filter_map(JsonVal::as_str)
        .collect();
    assert_eq!(inferred, vec!["DbErr.*", "ServiceErr.BadInput"]);
}

#[test]
fn renders_error_report_with_diagnostics_and_valid_json() {
    let report = audit_single_source("bad.faro", "pub fn f() -> u64 { return Clock.now() }\n");
    assert!(!report.ok);
    assert!(!report.diagnostics.is_empty());
    assert!(report.modules.is_empty());

    let text = report.to_text(false);
    assert!(text.contains("bad.faro"));
    assert!(text.contains(&report.diagnostics[0].code));

    let json = assert_valid_json_and_deterministic(&report);
    assert_eq!(json.get("ok").and_then(JsonVal::as_bool), Some(false));
    let diags = json.get("diagnostics").and_then(JsonVal::as_array).unwrap();
    assert!(!diags.is_empty());
    assert_eq!(
        json.get("modules")
            .and_then(JsonVal::as_array)
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn renders_invariants_type_aliases_non_sendable_custom_discard_and_json_escapes() {
    let src = r#"/// Alias with "quotes" and \backslash\.
pub type UserId = u64

pub struct Positive {
    pub val: u64,
    invariant val > 0
}

pub struct UiHolder {
    sig: Signal<i32>,
}

pub unique struct CustomHandle {
    fd: u64,
}

impl CustomHandle {
    pub fn discard(take self) uses [Ffi] {
        let _ = self.fd
    }
}
"#;
    let report = audit_single_source("extras.faro", src);
    assert!(report.ok, "diagnostics: {:?}", report.diagnostics);

    let text = report.to_text(false);
    assert!(text.contains(r#"/// Alias with "quotes" and \backslash\."#));
    assert!(text.contains("type UserId = u64   [trivial · sendable]"));
    assert!(text.contains("invariant val > 0"));
    assert!(text.contains("struct UiHolder   [trivial · !sendable]"));
    assert!(text.contains("CustomHandle: custom discard(take self)   caps: [Ffi]"));
    assert_no_body_tokens(&text, &["let _ = self.fd"]);

    let json = assert_valid_json_and_deterministic(&report);
    let m0 = &json.get("modules").and_then(JsonVal::as_array).unwrap()[0];
    let types = m0.get("types").and_then(JsonVal::as_array).unwrap();
    assert_eq!(
        types[0].get("doc").and_then(JsonVal::as_str),
        Some(r#"Alias with "quotes" and \backslash\."#)
    );
    assert_eq!(
        types[1]
            .get("invariants")
            .and_then(JsonVal::as_array)
            .unwrap()[0]
            .as_str(),
        Some("val > 0")
    );
    assert_eq!(
        types[2].get("sendable").and_then(JsonVal::as_bool),
        Some(false)
    );
    let discards = m0
        .get("unique_discards")
        .and_then(JsonVal::as_array)
        .unwrap();
    assert_eq!(
        discards[0].get("custom_discard").and_then(JsonVal::as_bool),
        Some(true)
    );
}

#[test]
fn audits_multiline_doc_invariant_impl_contract_inferred_none_and_populated_verification() {
    let mut report = audit_workspace(&[
        SourceFile {
            name: "clauses.faro".into(),
            content: r#"pub enum RangeErr { OutOfBounds }

/// Inclusive integer range.
///
/// Enforces ordered bounds.
pub struct Range {
    pub lo: u64,
    pub hi: u64,
    invariant (
        lo <= hi
        && hi <= 1000
    )
}

impl Range {
    /// Finds an element or returns None.
    ///
    /// Never actually fails despite declared error.
    @verify
    pub fn check_bounds(self, xs: Slice<u32>, key: u32) -> Option<usize> ! RangeErr
    contract {
        ensure match result {
            Some(i) => i < xs.len() && xs[i] == key,
            None    => forall(0..xs.len(), |j| xs[j] != key),
        }
    } {
        let mut i: usize = 0
        while i < xs.len() {
            if xs[i] == key { return Some(i) }
            i = i + 1
        }
        return None
    }
}
"#
            .into(),
        },
        SourceFile {
            name: "priv_only.faro".into(),
            content: r#"fn helper() -> u64 {
    return Clock.now()
}
"#
            .into(),
        },
    ]);
    assert!(report.ok, "diagnostics: {:?}", report.diagnostics);

    // Populate Tier 2 verification fields to exercise non-default rendering.
    report.modules[0].pub_fns[0].verification.tier2_passed = Some(true);
    report.modules[0].pub_fns[0].verification.kill_rate_pct = Some(88);

    let text = report.to_text(false);
    assert!(text.contains("/// Inclusive integer range.\n///\n/// Enforces ordered bounds.\n"));
    assert!(text.contains("/// Finds an element or returns None.\n///\n/// Never actually fails despite declared error.\n"));
    assert!(!text.contains("/// \n"));
    assert!(text.contains("  invariant (\n      lo <= hi\n      && hi <= 1000\n  )\n"));
    assert!(text.contains(
        "  contract\n    ensure match result {\n        Some(i) => i < xs.len() && xs[i] == key,\n        None    => forall(0..xs.len(), |j| xs[j] != key),\n    }\n"
    ));
    assert!(text.contains("  errors (inferred): none\n"));
    assert!(text
        .contains("  verification: Tier 2 passed · kill rate 88% · Tier 3: enabled (@verify)\n"));
    assert!(text.contains(
        "=== module: priv_only.faro ===\nprivate fns: 1 (use --show-private to expand)\n"
    ));
    assert!(!text.contains("=== module: priv_only.faro ===\n\n"));

    report.modules[0].pub_fns[0].verification.tier2_passed = Some(false);
    let text_failed = report.to_text(false);
    assert!(text_failed
        .contains("  verification: Tier 2 failed · kill rate 88% · Tier 3: enabled (@verify)\n"));

    let json = assert_valid_json_and_deterministic(&report);
    let m0 = &json.get("modules").and_then(JsonVal::as_array).unwrap()[0];
    let ver = m0.get("pub_fns").and_then(JsonVal::as_array).unwrap()[0]
        .get("verification")
        .unwrap();
    assert_eq!(
        ver.get("tier2_passed").and_then(JsonVal::as_bool),
        Some(false)
    );
}

#[test]
fn audits_generic_cap_polymorphic_fn_and_disambiguated_impl_traits_text_and_json() {
    let src = r#"pub enum ErrA { One, ExtraA }
pub enum ErrB { Two, ExtraB }

pub cap CapA {
    fn op(self) -> u64 ! ErrA uses [Async]
}

pub cap CapB {
    fn op(self) -> u64 ! ErrB
}

pub struct MultiImpl {}

impl CapA for MultiImpl uses [Net] {
    fn op(self) -> u64 ! ErrA uses [Async] {
        fail ErrA.One
    }
}

impl CapB for MultiImpl {
    fn op(self) -> u64 ! ErrB {
        fail ErrB.Two
    }
}

pub fn map<T, U, cap C>(xs: Slice<T>, f: fn(T) -> U uses [C]) -> Vec<U> uses [Alloc, C] {
    let mut out: Vec<U> = Vec.new()
    for x in xs {
        out.push(f(x))
    }
    return out
}

pub fn run_a(m: MultiImpl) -> u64 ! ErrA uses [Async, Net] {
    with { CapA: m } {
        return CapA.op().await?
    }
}
"#;
    let report = audit_single_source("poly.faro", src);
    assert!(report.ok, "diagnostics: {:?}", report.diagnostics);

    let text = report.to_text(false);
    assert!(
        text.contains("pub fn map<T, U, cap C>(xs: Slice<T>, f: fn(T) -> U uses [C]) -> Vec<U>"),
        "{text}"
    );
    assert!(
        text.contains("pub fn MultiImpl.op(self) -> u64 ! ErrA   [impl CapA]"),
        "{text}"
    );
    assert!(
        text.contains("pub fn MultiImpl.op(self) -> u64 ! ErrB   [impl CapB]"),
        "{text}"
    );
    assert!(text.contains("digested: [Net]"), "{text}");

    let raw_json = report.to_json();
    assert!(
        raw_json.contains(r#""generics":["T","U","cap C"]"#),
        "{raw_json}"
    );
    let json = assert_valid_json_and_deterministic(&report);
    let m0 = &json.get("modules").and_then(JsonVal::as_array).unwrap()[0];
    let pub_fns = m0.get("pub_fns").and_then(JsonVal::as_array).unwrap();

    let op_a = pub_fns
        .iter()
        .find(|f| {
            f.get("name").and_then(JsonVal::as_str) == Some("op")
                && f.get("impl_trait").and_then(JsonVal::as_str) == Some("CapA")
        })
        .expect("CapA impl op in JSON");
    let errs_a: Vec<&str> = op_a
        .get("inferred_errors")
        .and_then(JsonVal::as_array)
        .unwrap()
        .iter()
        .filter_map(JsonVal::as_str)
        .collect();
    assert_eq!(errs_a, vec!["ErrA.One"]);

    let op_b = pub_fns
        .iter()
        .find(|f| {
            f.get("name").and_then(JsonVal::as_str) == Some("op")
                && f.get("impl_trait").and_then(JsonVal::as_str) == Some("CapB")
        })
        .expect("CapB impl op in JSON");
    let errs_b: Vec<&str> = op_b
        .get("inferred_errors")
        .and_then(JsonVal::as_array)
        .unwrap()
        .iter()
        .filter_map(JsonVal::as_str)
        .collect();
    assert_eq!(errs_b, vec!["ErrB.Two"]);

    let map_fn = pub_fns
        .iter()
        .find(|f| f.get("name").and_then(JsonVal::as_str) == Some("map"))
        .expect("map in JSON");
    let generics: Vec<&str> = map_fn
        .get("generics")
        .and_then(JsonVal::as_array)
        .unwrap()
        .iter()
        .filter_map(JsonVal::as_str)
        .collect();
    assert_eq!(generics, vec!["T", "U", "cap C"]);
}
