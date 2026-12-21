pub mod symbols;

pub use faro_mcp::json::{parse_json, Json};
pub type JsonValue = Json;

use faro_check::check_single_source;
use faro_diag::{Diagnostic, Severity, Span};
use faro_fmt::{format_source, FormatOptions};
use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, Write};

const SERVER_NAME: &str = "faro-lsp";
const SERVER_VERSION: &str = "0.1.0";

const MAX_CONTENT_LENGTH: usize = 16 * 1024 * 1024;
const MAX_HEADER_LINE_BYTES: usize = 64 * 1024;
const MAX_HEADERS_PER_FRAME: usize = 128;

const ERR_PARSE: i64 = -32700;
const ERR_INVALID_REQUEST: i64 = -32600;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_INVALID_PARAMS: i64 = -32602;

/// Zero-based LSP line and UTF-16 character position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

/// Half-open LSP range in a text document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

/// Convert a UTF-8 byte offset in `source` to a 0-based `(line, character)` LSP position
/// using UTF-16 code units for `character`.
pub fn offset_to_position(source: &str, byte_offset: usize) -> Position {
    let target = byte_offset.min(source.len());
    let mut line = 0u32;
    let mut character = 0u32;
    for (idx, ch) in source.char_indices() {
        if idx >= target {
            break;
        }
        if ch == '\n' {
            line += 1;
            character = 0;
        } else {
            character += ch.len_utf16() as u32;
        }
    }
    Position { line, character }
}

/// Convert a 0-based `(line, character)` LSP position (UTF-16 code units) to a UTF-8 byte offset.
pub fn position_to_offset(source: &str, pos: Position) -> usize {
    let mut cur_line = 0u32;
    let mut cur_char = 0u32;
    for (idx, ch) in source.char_indices() {
        if cur_line == pos.line && cur_char >= pos.character {
            return idx;
        }
        if ch == '\n' {
            if cur_line == pos.line {
                return idx;
            }
            cur_line += 1;
            cur_char = 0;
        } else if cur_line == pos.line {
            let units = ch.len_utf16() as u32;
            if cur_char + units > pos.character {
                return idx;
            }
            cur_char += units;
        }
    }
    source.len()
}

/// Convert a byte-offset `Span` in `source` into an LSP `Range`.
pub fn span_to_range(source: &str, span: &Span) -> Range {
    Range {
        start: offset_to_position(source, span.start),
        end: offset_to_position(source, span.end),
    }
}

impl Position {
    pub fn to_json(self) -> Json {
        Json::obj([
            ("line", Json::Int(i64::from(self.line))),
            ("character", Json::Int(i64::from(self.character))),
        ])
    }

    pub fn from_json(val: &Json) -> Option<Self> {
        let line = val.get("line").and_then(Json::as_u64)?;
        let character = val.get("character").and_then(Json::as_u64)?;
        Some(Position {
            line: u32::try_from(line).ok()?,
            character: u32::try_from(character).ok()?,
        })
    }
}

impl Range {
    pub fn to_json(self) -> Json {
        Json::obj([("start", self.start.to_json()), ("end", self.end.to_json())])
    }

    pub fn from_json(val: &Json) -> Option<Self> {
        let start = Position::from_json(val.get("start")?)?;
        let end = Position::from_json(val.get("end")?)?;
        Some(Range { start, end })
    }
}

/// Stateful in-memory Faro Language Server Protocol handler.
#[derive(Debug, Default)]
pub struct LspServer {
    documents: HashMap<String, String>,
    diagnostics: HashMap<String, Vec<Diagnostic>>,
    shutdown_requested: bool,
    should_exit: bool,
}

impl LspServer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn should_exit(&self) -> bool {
        self.should_exit
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown_requested
    }

    pub fn documents(&self) -> &HashMap<String, String> {
        &self.documents
    }

    pub fn diagnostics(&self) -> &HashMap<String, Vec<Diagnostic>> {
        &self.diagnostics
    }

    /// Process a single JSON-RPC 2.0 request or notification and return zero or more
    /// JSON-RPC responses/notifications to emit.
    pub fn handle_message(&mut self, msg: &JsonValue) -> Vec<JsonValue> {
        if msg.as_obj().is_none() {
            return vec![error_response(
                Json::Null,
                ERR_INVALID_REQUEST,
                "Invalid Request: message must be a JSON object",
            )];
        }

        let id_opt = msg.get("id").cloned();
        if let Some(ref id) = id_opt {
            if !matches!(
                id,
                Json::Str(_) | Json::Int(_) | Json::Float(_) | Json::Null
            ) {
                return vec![error_response(
                    Json::Null,
                    ERR_INVALID_REQUEST,
                    "Invalid Request: `id` must be a string, number, or null",
                )];
            }
        }
        let err_id = id_opt.clone().unwrap_or(Json::Null);

        if msg.get("jsonrpc").and_then(Json::as_str) != Some("2.0") {
            return vec![error_response(
                err_id,
                ERR_INVALID_REQUEST,
                "Invalid Request: missing or unsupported `jsonrpc` version (expected \"2.0\")",
            )];
        }

        let Some(method) = msg.get("method").and_then(Json::as_str) else {
            return vec![error_response(
                err_id,
                ERR_INVALID_REQUEST,
                "Invalid Request: missing string `method`",
            )];
        };

        if method == "exit" {
            self.should_exit = true;
            return Vec::new();
        }

        if self.shutdown_requested {
            return match id_opt {
                Some(id) => vec![error_response(
                    id,
                    ERR_INVALID_REQUEST,
                    "Invalid Request: server is shutting down",
                )],
                None => Vec::new(),
            };
        }

        let params = msg.get("params");

        match method {
            "initialize" => {
                let Some(id) = id_opt else {
                    return Vec::new();
                };
                vec![result_response(id, initialize_result())]
            }
            "initialized" | "notifications/initialized" => Vec::new(),
            "shutdown" => {
                self.shutdown_requested = true;
                match id_opt {
                    Some(id) => vec![result_response(id, Json::Null)],
                    None => Vec::new(),
                }
            }
            "textDocument/didOpen" => self.handle_did_open(params),
            "textDocument/didChange" => self.handle_did_change(params),
            "textDocument/didSave" => self.handle_did_save(params),
            "textDocument/didClose" => self.handle_did_close(params),
            "textDocument/hover" => {
                let Some(id) = id_opt else {
                    return Vec::new();
                };
                vec![self.handle_hover(id, params)]
            }
            "textDocument/definition" => {
                let Some(id) = id_opt else {
                    return Vec::new();
                };
                vec![self.handle_definition(id, params)]
            }
            "textDocument/formatting" => {
                let Some(id) = id_opt else {
                    return Vec::new();
                };
                vec![self.handle_formatting(id, params)]
            }
            "textDocument/codeAction" => {
                let Some(id) = id_opt else {
                    return Vec::new();
                };
                vec![self.handle_code_action(id, params)]
            }
            other => match id_opt {
                Some(id) => vec![error_response(
                    id,
                    ERR_METHOD_NOT_FOUND,
                    &format!("Method not found: {other}"),
                )],
                None => Vec::new(),
            },
        }
    }

    fn check_and_publish(&mut self, uri: &str) -> Vec<JsonValue> {
        let Some(text) = self.documents.get(uri).cloned() else {
            return Vec::new();
        };
        let result = check_single_source(uri, &text);
        self.diagnostics
            .insert(uri.to_string(), result.diagnostics.clone());
        vec![publish_diagnostics_notification(
            uri,
            &text,
            &result.diagnostics,
        )]
    }

    fn handle_did_open(&mut self, params: Option<&Json>) -> Vec<JsonValue> {
        let Some(td) = params.and_then(|p| p.get("textDocument")) else {
            return Vec::new();
        };
        let Some(uri) = td.get("uri").and_then(Json::as_str) else {
            return Vec::new();
        };
        let Some(text) = td.get("text").and_then(Json::as_str) else {
            return Vec::new();
        };
        self.documents.insert(uri.to_string(), text.to_string());
        self.check_and_publish(uri)
    }

    fn handle_did_change(&mut self, params: Option<&Json>) -> Vec<JsonValue> {
        let Some(p) = params else {
            return Vec::new();
        };
        let Some(uri) = p
            .get("textDocument")
            .and_then(|td| td.get("uri"))
            .and_then(Json::as_str)
        else {
            return Vec::new();
        };
        let Some(changes) = p.get("contentChanges").and_then(Json::as_array) else {
            return Vec::new();
        };

        let mut text = self.documents.get(uri).cloned().unwrap_or_default();
        for change in changes {
            let Some(new_text) = change.get("text").and_then(Json::as_str) else {
                continue;
            };
            if let Some(range_val) = change.get("range") {
                if let Some(range) = Range::from_json(range_val) {
                    let start = position_to_offset(&text, range.start);
                    let end = position_to_offset(&text, range.end).max(start);
                    text.replace_range(start..end, new_text);
                    continue;
                }
            }
            text = new_text.to_string();
        }
        self.documents.insert(uri.to_string(), text);
        self.check_and_publish(uri)
    }

    fn handle_did_save(&mut self, params: Option<&Json>) -> Vec<JsonValue> {
        let Some(p) = params else {
            return Vec::new();
        };
        let Some(uri) = p
            .get("textDocument")
            .and_then(|td| td.get("uri"))
            .and_then(Json::as_str)
        else {
            return Vec::new();
        };
        if let Some(text) = p.get("text").and_then(Json::as_str) {
            self.documents.insert(uri.to_string(), text.to_string());
        }
        self.check_and_publish(uri)
    }

    fn handle_did_close(&mut self, params: Option<&Json>) -> Vec<JsonValue> {
        let Some(uri) = params
            .and_then(|p| p.get("textDocument"))
            .and_then(|td| td.get("uri"))
            .and_then(Json::as_str)
        else {
            return Vec::new();
        };
        self.documents.remove(uri);
        self.diagnostics.remove(uri);
        vec![publish_diagnostics_notification(uri, "", &[])]
    }

    fn handle_hover(&self, id: Json, params: Option<&Json>) -> Json {
        let Some((uri, pos)) = extract_text_doc_position(params) else {
            return error_response(
                id,
                ERR_INVALID_PARAMS,
                "Invalid params: expected `textDocument.uri` and `position`",
            );
        };
        let Some(source) = self.documents.get(uri) else {
            return result_response(id, Json::Null);
        };
        let offset = position_to_offset(source, pos);
        let Some(markdown) = symbols::hover_markdown(uri, source, offset) else {
            return result_response(id, Json::Null);
        };
        result_response(
            id,
            Json::obj([(
                "contents",
                Json::obj([
                    ("kind", Json::Str("markdown".to_string())),
                    ("value", Json::Str(markdown)),
                ]),
            )]),
        )
    }

    fn handle_definition(&self, id: Json, params: Option<&Json>) -> Json {
        let Some((uri, pos)) = extract_text_doc_position(params) else {
            return error_response(
                id,
                ERR_INVALID_PARAMS,
                "Invalid params: expected `textDocument.uri` and `position`",
            );
        };
        let Some(source) = self.documents.get(uri) else {
            return result_response(id, Json::Null);
        };
        let offset = position_to_offset(source, pos);
        let Some(decl_span) = symbols::find_definition_span(uri, source, offset) else {
            return result_response(id, Json::Null);
        };
        let target_uri = if decl_span.file.is_empty() {
            uri.to_string()
        } else {
            decl_span.file.clone()
        };
        let target_source = self
            .documents
            .get(&target_uri)
            .map(String::as_str)
            .unwrap_or(source.as_str());
        result_response(
            id,
            Json::obj([
                ("uri", Json::Str(target_uri)),
                ("range", span_to_range(target_source, &decl_span).to_json()),
            ]),
        )
    }

    fn handle_formatting(&self, id: Json, params: Option<&Json>) -> Json {
        let Some(uri) = params
            .and_then(|p| p.get("textDocument"))
            .and_then(|td| td.get("uri"))
            .and_then(Json::as_str)
        else {
            return error_response(
                id,
                ERR_INVALID_PARAMS,
                "Invalid params: expected `textDocument.uri`",
            );
        };
        let Some(source) = self.documents.get(uri) else {
            return result_response(id, Json::Array(Vec::new()));
        };
        let Ok(formatted) = format_source(uri, source, &FormatOptions::default()) else {
            return result_response(id, Json::Array(Vec::new()));
        };
        if !formatted.changed {
            return result_response(id, Json::Array(Vec::new()));
        }
        let full_range = Range {
            start: Position {
                line: 0,
                character: 0,
            },
            end: offset_to_position(source, source.len()),
        };
        result_response(
            id,
            Json::Array(vec![Json::obj([
                ("range", full_range.to_json()),
                ("newText", Json::Str(formatted.formatted)),
            ])]),
        )
    }

    fn handle_code_action(&self, id: Json, params: Option<&Json>) -> Json {
        let Some(p) = params else {
            return error_response(
                id,
                ERR_INVALID_PARAMS,
                "Invalid params: missing `params` object",
            );
        };
        let Some(uri) = p
            .get("textDocument")
            .and_then(|td| td.get("uri"))
            .and_then(Json::as_str)
        else {
            return error_response(
                id,
                ERR_INVALID_PARAMS,
                "Invalid params: expected `textDocument.uri`",
            );
        };
        let Some(req_range) = p.get("range").and_then(Range::from_json) else {
            return error_response(id, ERR_INVALID_PARAMS, "Invalid params: expected `range`");
        };

        if let Some(only) = p
            .get("context")
            .and_then(|c| c.get("only"))
            .and_then(Json::as_array)
        {
            let wants_quickfix = only.iter().any(|item| {
                item.as_str()
                    .is_some_and(|kind| kind == "quickfix" || kind.starts_with("quickfix."))
            });
            if !wants_quickfix {
                return result_response(id, Json::Array(Vec::new()));
            }
        }

        let Some(source) = self.documents.get(uri) else {
            return result_response(id, Json::Array(Vec::new()));
        };
        let Some(diags) = self.diagnostics.get(uri) else {
            return result_response(id, Json::Array(Vec::new()));
        };

        let req_start = position_to_offset(source, req_range.start);
        let req_end = position_to_offset(source, req_range.end).max(req_start);

        let mut actions = Vec::new();
        for diag in diags {
            let overlaps = diag.span.start <= req_end && req_start <= diag.span.end;
            if !overlaps {
                continue;
            }
            for patch in &diag.verified_patches {
                if patch.edits.is_empty() {
                    continue;
                }
                let mut changes: BTreeMap<String, Vec<Json>> = BTreeMap::new();
                for edit in &patch.edits {
                    let edit_uri = if edit.file.is_empty() {
                        uri.to_string()
                    } else {
                        edit.file.clone()
                    };
                    let edit_source = self
                        .documents
                        .get(&edit_uri)
                        .map(String::as_str)
                        .unwrap_or(source.as_str());
                    let edit_range = Range {
                        start: offset_to_position(edit_source, edit.start),
                        end: offset_to_position(edit_source, edit.end),
                    };
                    changes.entry(edit_uri).or_default().push(Json::obj([
                        ("range", edit_range.to_json()),
                        ("newText", Json::Str(edit.replacement.clone())),
                    ]));
                }
                let changes_obj = Json::obj(
                    changes
                        .into_iter()
                        .map(|(file_uri, edits)| (file_uri, Json::Array(edits))),
                );
                actions.push(Json::obj([
                    ("title", Json::Str(patch.title.clone())),
                    ("kind", Json::Str("quickfix".to_string())),
                    ("isPreferred", Json::Bool(patch.verified)),
                    (
                        "diagnostics",
                        Json::Array(vec![diagnostic_to_lsp(source, diag)]),
                    ),
                    ("edit", Json::obj([("changes", changes_obj)])),
                ]));
            }
        }

        result_response(id, Json::Array(actions))
    }
}

/// Serve Faro LSP requests and notifications over `reader` and `writer` using
/// standard `Content-Length: N\r\n\r\n` framing.
pub fn run_stdio<R: BufRead, W: Write>(mut reader: R, mut writer: W) -> io::Result<()> {
    let mut server = LspServer::new();
    let mut line_buf = Vec::new();

    while !server.should_exit() {
        let Some(content_len) = read_content_length_frame(&mut reader, &mut line_buf)? else {
            return Ok(());
        };
        let mut body = vec![0u8; content_len];
        reader.read_exact(&mut body)?;

        let parsed = match std::str::from_utf8(&body) {
            Ok(text) => parse_json(text),
            Err(err) => Err(format!("invalid UTF-8 payload: {err}")),
        };
        match parsed {
            Ok(msg) => {
                for outgoing in server.handle_message(&msg) {
                    write_framed_json(&mut writer, &outgoing)?;
                }
            }
            Err(err) => {
                let resp = error_response(Json::Null, ERR_PARSE, &format!("Parse error: {err}"));
                write_framed_json(&mut writer, &resp)?;
            }
        }
    }

    Ok(())
}

fn initialize_result() -> Json {
    Json::obj([
        (
            "capabilities",
            Json::obj([
                ("textDocumentSync", Json::Int(1)),
                ("hoverProvider", Json::Bool(true)),
                ("definitionProvider", Json::Bool(true)),
                ("documentFormattingProvider", Json::Bool(true)),
                ("codeActionProvider", Json::Bool(true)),
            ]),
        ),
        (
            "serverInfo",
            Json::obj([
                ("name", Json::Str(SERVER_NAME.to_string())),
                ("version", Json::Str(SERVER_VERSION.to_string())),
            ]),
        ),
    ])
}

fn extract_text_doc_position(params: Option<&Json>) -> Option<(&str, Position)> {
    let p = params?;
    let uri = p
        .get("textDocument")
        .and_then(|td| td.get("uri"))
        .and_then(Json::as_str)?;
    let pos = Position::from_json(p.get("position")?)?;
    Some((uri, pos))
}

fn diagnostic_to_lsp(source: &str, diag: &Diagnostic) -> Json {
    let severity = match diag.severity {
        Severity::Error => 1,
        Severity::Warning => 2,
    };
    Json::obj([
        ("range", span_to_range(source, &diag.span).to_json()),
        ("severity", Json::Int(severity)),
        ("code", Json::Str(diag.code.clone())),
        ("source", Json::Str("faro".to_string())),
        ("message", Json::Str(diag.message.clone())),
    ])
}

fn publish_diagnostics_notification(uri: &str, source: &str, diags: &[Diagnostic]) -> Json {
    let lsp_diags: Vec<Json> = diags.iter().map(|d| diagnostic_to_lsp(source, d)).collect();
    Json::obj([
        ("jsonrpc", Json::Str("2.0".to_string())),
        (
            "method",
            Json::Str("textDocument/publishDiagnostics".to_string()),
        ),
        (
            "params",
            Json::obj([
                ("uri", Json::Str(uri.to_string())),
                ("diagnostics", Json::Array(lsp_diags)),
            ]),
        ),
    ])
}

fn result_response(id: Json, result: Json) -> Json {
    Json::obj([
        ("jsonrpc", Json::Str("2.0".to_string())),
        ("id", id),
        ("result", result),
    ])
}

fn error_response(id: Json, code: i64, message: &str) -> Json {
    Json::obj([
        ("jsonrpc", Json::Str("2.0".to_string())),
        ("id", id),
        (
            "error",
            Json::obj([
                ("code", Json::Int(code)),
                ("message", Json::Str(message.to_string())),
            ]),
        ),
    ])
}

fn write_framed_json<W: Write>(writer: &mut W, msg: &Json) -> io::Result<()> {
    let body = msg.to_json_string();
    write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
    writer.flush()
}

fn read_content_length_frame<R: BufRead>(
    reader: &mut R,
    line_buf: &mut Vec<u8>,
) -> io::Result<Option<usize>> {
    loop {
        let n = read_line_bounded(reader, line_buf, MAX_HEADER_LINE_BYTES)?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = trim_ascii_ws(line_buf);
        if trimmed.is_empty() {
            continue;
        }
        break;
    }

    let mut content_len: Option<usize> = None;
    let mut header_count = 0usize;

    loop {
        let trimmed = trim_ascii_ws(line_buf);
        if trimmed.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > MAX_HEADERS_PER_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("header count exceeds maximum {MAX_HEADERS_PER_FRAME}"),
            ));
        }
        let Some((name, val)) = parse_header_line(trimmed) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "malformed LSP header line",
            ));
        };
        if name.eq_ignore_ascii_case(b"content-length") {
            let parsed = parse_content_length(val)?;
            match content_len {
                None => content_len = Some(parsed),
                Some(prev) if prev != parsed => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "conflicting duplicate Content-Length headers",
                    ));
                }
                Some(_) => {}
            }
        }

        let n = read_line_bounded(reader, line_buf, MAX_HEADER_LINE_BYTES)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "unexpected EOF while reading LSP headers",
            ));
        }
    }

    content_len
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing Content-Length header"))
        .map(Some)
}

fn read_line_bounded<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> io::Result<usize> {
    buf.clear();
    let mut total = 0usize;
    loop {
        let available = match reader.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
            let take = newline_pos + 1;
            let new_total = total.saturating_add(take);
            if new_total > max_bytes {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("header line exceeds maximum {max_bytes} bytes"),
                ));
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            return Ok(new_total);
        }
        let take = available.len();
        let new_total = total.saturating_add(take);
        if new_total > max_bytes {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("header line exceeds maximum {max_bytes} bytes"),
            ));
        }
        buf.extend_from_slice(available);
        reader.consume(take);
        total = new_total;
    }
}

fn parse_header_line(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let colon_idx = line.iter().position(|&b| b == b':')?;
    let name = trim_ascii_ws(&line[..colon_idx]);
    if name.is_empty()
        || !name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return None;
    }
    let value = trim_ascii_ws(&line[colon_idx + 1..]);
    Some((name, value))
}

fn parse_content_length(raw: &[u8]) -> io::Result<usize> {
    let text = std::str::from_utf8(raw).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Content-Length header is not valid UTF-8",
        )
    })?;
    let trimmed = text.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid Content-Length value: `{trimmed}`"),
        ));
    }
    let len = trimmed.parse::<usize>().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid Content-Length value: `{trimmed}`"),
        )
    })?;
    if len > MAX_CONTENT_LENGTH {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Content-Length {len} exceeds maximum {MAX_CONTENT_LENGTH} bytes"),
        ));
    }
    Ok(len)
}

fn trim_ascii_ws(mut bytes: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = bytes.split_first() {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = bytes.split_last() {
        if last.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}
