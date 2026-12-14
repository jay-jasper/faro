use crate::json::{parse_json, Json};
use crate::tools::{self, McpWorkspace, ToolError};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const MAX_CONTENT_LENGTH: usize = 16 * 1024 * 1024;
const MAX_HEADER_LINE_BYTES: usize = 64 * 1024;
const MAX_HEADERS_PER_FRAME: usize = 128;
const PROTOCOL_VERSION: &str = "2025-03-26";
const SERVER_NAME: &str = "faro-mcp";
const SERVER_VERSION: &str = "0.1.0";

const ERR_PARSE: i64 = -32700;
const ERR_INVALID_REQUEST: i64 = -32600;
const ERR_METHOD_NOT_FOUND: i64 = -32601;
const ERR_INVALID_PARAMS: i64 = -32602;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    ContentLength,
    Newline,
}

enum HeaderResult {
    Length(usize),
    MissingLength,
    ConflictingLength,
}

/// Serve Faro MCP JSON-RPC 2.0 requests over `reader` and `writer` for the workspace at `root`.
///
/// Automatically detects `Content-Length: N\r\n\r\n` framing versus newline-delimited JSON-RPC
/// per message and responds in matching framing.
pub fn serve_stdio<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    root: PathBuf,
) -> io::Result<()> {
    let ws = McpWorkspace::new(root);
    let mut line_buf = Vec::new();

    loop {
        let read_bytes = read_line_bounded(&mut reader, &mut line_buf, MAX_CONTENT_LENGTH)?;
        if read_bytes == 0 {
            return Ok(());
        }

        let trimmed = trim_ascii_ws(&line_buf);
        if trimmed.is_empty() {
            continue;
        }

        if let Some((first_name, first_val)) = detect_header_line(trimmed) {
            if line_buf.len() > MAX_HEADER_LINE_BYTES {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("header line exceeds maximum {MAX_HEADER_LINE_BYTES} bytes"),
                ));
            }
            let first_name = first_name.to_vec();
            let first_val = first_val.to_vec();
            match read_header_block(&mut reader, &first_name, &first_val, &mut line_buf)? {
                HeaderResult::Length(content_len) => {
                    let mut body = vec![0u8; content_len];
                    reader.read_exact(&mut body)?;
                    dispatch_raw_payload(&ws, &body, Framing::ContentLength, &mut writer)?;
                }
                HeaderResult::MissingLength => {
                    let resp = error_response(
                        Json::Null,
                        ERR_PARSE,
                        "Parse error: missing Content-Length header",
                    );
                    write_response(&mut writer, Framing::ContentLength, &resp)?;
                }
                HeaderResult::ConflictingLength => {
                    let resp = error_response(
                        Json::Null,
                        ERR_PARSE,
                        "Parse error: conflicting duplicate Content-Length headers",
                    );
                    write_response(&mut writer, Framing::ContentLength, &resp)?;
                    // Framing boundary is ambiguous after conflicting lengths; stop reading stream.
                    return Ok(());
                }
            }
        } else {
            dispatch_raw_payload(&ws, trimmed, Framing::Newline, &mut writer)?;
        }
    }
}

fn dispatch_raw_payload<W: Write>(
    ws: &McpWorkspace,
    bytes: &[u8],
    framing: Framing,
    writer: &mut W,
) -> io::Result<()> {
    let parsed = match std::str::from_utf8(bytes) {
        Ok(text) => parse_json(text),
        Err(err) => Err(format!("invalid UTF-8 payload: {err}")),
    };

    match parsed {
        Ok(msg) => {
            if let Some(response) = handle_message(ws, &msg) {
                write_response(writer, framing, &response)?;
            }
        }
        Err(err) => {
            let resp = error_response(Json::Null, ERR_PARSE, &format!("Parse error: {err}"));
            write_response(writer, framing, &resp)?;
        }
    }
    Ok(())
}

fn detect_header_line(trimmed: &[u8]) -> Option<(&[u8], &[u8])> {
    if matches!(trimmed.first(), Some(b'{' | b'[' | b'"')) {
        return None;
    }
    parse_header_line(trimmed)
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
                    format!("line exceeds maximum {max_bytes} bytes"),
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
                format!("line exceeds maximum {max_bytes} bytes"),
            ));
        }
        buf.extend_from_slice(available);
        reader.consume(take);
        total = new_total;
    }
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

fn read_header_block<R: BufRead>(
    reader: &mut R,
    first_name: &[u8],
    first_val: &[u8],
    buf: &mut Vec<u8>,
) -> io::Result<HeaderResult> {
    let mut content_len: Option<usize> = None;
    let mut conflict = false;
    let mut header_count: usize = 1;

    let mut record_header = |name: &[u8], val: &[u8]| -> io::Result<()> {
        if name.eq_ignore_ascii_case(b"content-length") {
            let parsed = parse_content_length(val)?;
            match content_len {
                None => content_len = Some(parsed),
                Some(prev) if prev != parsed => conflict = true,
                Some(_) => {}
            }
        }
        Ok(())
    };

    record_header(first_name, first_val)?;

    loop {
        let n = read_line_bounded(reader, buf, MAX_HEADER_LINE_BYTES)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "unexpected EOF while reading message headers",
            ));
        }
        let trimmed = trim_ascii_ws(buf);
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
        if let Some((name, val)) = parse_header_line(trimmed) {
            record_header(name, val)?;
        }
    }

    if conflict {
        Ok(HeaderResult::ConflictingLength)
    } else if let Some(len) = content_len {
        Ok(HeaderResult::Length(len))
    } else {
        Ok(HeaderResult::MissingLength)
    }
}

fn write_response<W: Write>(writer: &mut W, framing: Framing, resp: &Json) -> io::Result<()> {
    let body = resp.to_json_string();
    match framing {
        Framing::ContentLength => {
            write!(writer, "Content-Length: {}\r\n\r\n{}", body.len(), body)?;
        }
        Framing::Newline => {
            writeln!(writer, "{body}")?;
        }
    }
    writer.flush()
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

/// Dispatch a single parsed JSON-RPC 2.0 request or notification.
///
/// Returns `None` for notifications (messages without an `"id"` field).
pub fn handle_message(ws: &McpWorkspace, msg: &Json) -> Option<Json> {
    if msg.as_obj().is_none() {
        return Some(error_response(
            Json::Null,
            ERR_INVALID_REQUEST,
            "Invalid Request: message must be a JSON object",
        ));
    }

    let id_opt = msg.get("id").cloned();
    if let Some(ref id) = id_opt {
        if !matches!(
            id,
            Json::Str(_) | Json::Int(_) | Json::Float(_) | Json::Null
        ) {
            return Some(error_response(
                Json::Null,
                ERR_INVALID_REQUEST,
                "Invalid Request: `id` must be a string, number, or null",
            ));
        }
    }

    let err_id = id_opt.clone().unwrap_or(Json::Null);

    if msg.get("jsonrpc").and_then(Json::as_str) != Some("2.0") {
        return Some(error_response(
            err_id,
            ERR_INVALID_REQUEST,
            "Invalid Request: missing or unsupported `jsonrpc` version (expected \"2.0\")",
        ));
    }

    let Some(method) = msg.get("method").and_then(Json::as_str) else {
        return Some(error_response(
            err_id,
            ERR_INVALID_REQUEST,
            "Invalid Request: missing string `method`",
        ));
    };

    // Notifications omit `"id"` and must never emit a response.
    let id = id_opt?;

    match method {
        "initialize" => Some(
            validate_optional_params_object(&id, msg.get("params"))
                .unwrap_or_else(|| result_response(id, initialize_result())),
        ),
        "ping" => Some(
            validate_optional_params_object(&id, msg.get("params"))
                .unwrap_or_else(|| result_response(id, Json::obj([] as [(&str, Json); 0]))),
        ),
        "tools/list" => Some(
            validate_optional_params_object(&id, msg.get("params"))
                .unwrap_or_else(|| result_response(id, Json::obj([("tools", tool_definitions())]))),
        ),
        "tools/call" => Some(handle_tools_call(ws, id, msg.get("params"))),
        other => Some(error_response(
            id,
            ERR_METHOD_NOT_FOUND,
            &format!("Method not found: {other}"),
        )),
    }
}

fn validate_optional_params_object(id: &Json, params: Option<&Json>) -> Option<Json> {
    match params {
        None | Some(Json::Null) => None,
        Some(v) if v.as_obj().is_some() => None,
        Some(_) => Some(error_response(
            id.clone(),
            ERR_INVALID_PARAMS,
            "Invalid params: `params` must be a JSON object",
        )),
    }
}

fn initialize_result() -> Json {
    Json::obj([
        ("protocolVersion", Json::Str(PROTOCOL_VERSION.to_string())),
        (
            "capabilities",
            Json::obj([("tools", Json::obj([] as [(&str, Json); 0]))]),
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

fn handle_tools_call(ws: &McpWorkspace, id: Json, params: Option<&Json>) -> Json {
    let Some(params_val) = params else {
        return error_response(
            id,
            ERR_INVALID_PARAMS,
            "Invalid params: missing `params` object",
        );
    };
    if params_val.as_obj().is_none() {
        return error_response(
            id,
            ERR_INVALID_PARAMS,
            "Invalid params: `params` must be a JSON object",
        );
    }

    let Some(name) = params_val
        .get("name")
        .and_then(Json::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return error_response(
            id,
            ERR_INVALID_PARAMS,
            "Invalid params: missing non-empty string `params.name`",
        );
    };

    let empty_args = Json::obj([] as [(&str, Json); 0]);
    let arguments = match params_val.get("arguments") {
        None | Some(Json::Null) => &empty_args,
        Some(v) if v.as_obj().is_some() => v,
        Some(_) => {
            return error_response(
                id,
                ERR_INVALID_PARAMS,
                "Invalid params: `params.arguments` must be a JSON object",
            );
        }
    };

    match tools::call_tool(ws, name, arguments) {
        Ok(result_json) => {
            let text = result_json.to_json_string();
            let payload = Json::obj([
                (
                    "content",
                    Json::Array(vec![Json::obj([
                        ("type", Json::Str("text".to_string())),
                        ("text", Json::Str(text)),
                    ])]),
                ),
                ("structuredContent", result_json),
                ("isError", Json::Bool(false)),
            ]);
            result_response(id, payload)
        }
        Err(ToolError::InvalidParams(msg)) => {
            error_response(id, ERR_INVALID_PARAMS, &format!("Invalid params: {msg}"))
        }
        Err(ToolError::ExecutionError(msg)) => {
            let payload = Json::obj([
                (
                    "content",
                    Json::Array(vec![Json::obj([
                        ("type", Json::Str("text".to_string())),
                        ("text", Json::Str(msg)),
                    ])]),
                ),
                ("isError", Json::Bool(true)),
            ]);
            result_response(id, payload)
        }
    }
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

/// Return the MCP tool definition array for all 6 §10.4 Faro workspace tools.
pub fn tool_definitions() -> Json {
    let paths_prop = (
        "paths",
        schema_prop(
            "array",
            "Optional list of relative or workspace-contained `.faro` files or directories.",
            Some(vec![(
                "items",
                Json::obj([("type", Json::Str("string".into()))]),
            )]),
        ),
    );

    let edit_item_schema = Json::obj([
        ("type", Json::Str("object".to_string())),
        ("additionalProperties", Json::Bool(false)),
        (
            "description",
            Json::Str(
                "Either a full-file overlay (`file` + `content`) or a byte-span edit (`file` + `start` + `end` + `replacement`)."
                    .to_string(),
            ),
        ),
        (
            "properties",
            Json::obj([
                (
                    "file",
                    schema_prop("string", "Workspace-relative or workspace-contained `.faro` file path.", None),
                ),
                (
                    "content",
                    schema_prop("string", "Full replacement file contents for an in-memory overlay.", None),
                ),
                (
                    "start",
                    schema_prop("integer", "Inclusive start byte offset for a span edit (>= 0).", Some(vec![("minimum", Json::Int(0))])),
                ),
                (
                    "end",
                    schema_prop("integer", "Exclusive end byte offset for a span edit (>= 0).", Some(vec![("minimum", Json::Int(0))])),
                ),
                (
                    "replacement",
                    schema_prop("string", "Replacement text for the `[start, end)` byte range.", None),
                ),
            ]),
        ),
        ("required", Json::Array(vec![Json::Str("file".to_string())])),
    ]);

    Json::Array(vec![
        tool_def(
            "query_audit",
            "Audit a Faro module file or directory and return its typed public API, capabilities, contracts, invariants, and diagnostics.",
            [
                (
                    "module",
                    schema_prop(
                        "string",
                        "Relative or workspace-contained path to a `.faro` file or directory.",
                        None,
                    ),
                ),
                (
                    "show_private",
                    schema_prop(
                        "boolean",
                        "Include private items in the rendered audit text summary.",
                        None,
                    ),
                ),
            ],
            ["module"],
        ),
        tool_def(
            "std_lookup",
            "Look up Faro standard library types, methods, modules, capabilities, primitive conversions, and built-in functions.",
            [(
                "symbol",
                schema_prop(
                    "string",
                    "Standard library symbol or dot-path query (e.g. `Vec`, `Vec.push`, `Store`, `Clock`, `Ui.signal`, `ui.button`, `u64.from_u32`, `task.scope`).",
                    None,
                ),
            )],
            ["symbol"],
        ),
        tool_def(
            "speculative_check",
            "Apply full-content or byte-span edits strictly in memory and run Faro type/capability checking without modifying disk.",
            [
                (
                    "edits",
                    schema_prop(
                        "array",
                        "Ordered list of in-memory full overlays or byte-span edits.",
                        Some(vec![("items", edit_item_schema)]),
                    ),
                ),
                paths_prop.clone(),
            ],
            ["edits"],
        ),
        tool_def(
            "blast_radius",
            "Trace direct references, transitive callers, capability chains, and affected contracts/invariants for a Faro symbol.",
            [
                (
                    "symbol",
                    schema_prop(
                        "string",
                        "Target symbol (`fn`, `Type`, `Type.method`, `Cap`, or `Cap.op`).",
                        None,
                    ),
                ),
                paths_prop.clone(),
            ],
            ["symbol"],
        ),
        tool_def(
            "explain",
            "Return detailed diagnostic documentation, cause, fix guidance, and examples for a Faro diagnostic code.",
            [(
                "code",
                schema_prop(
                    "string",
                    "Faro diagnostic code (e.g. `E_CAP_MISSING`, `E_MISSING_INOUT`, `E_USE_AFTER_MOVE`).",
                    None,
                ),
            )],
            ["code"],
        ),
        tool_def(
            "run_contracts",
            "Execute Tier 2 property and mutation verification against function contracts (`require`/`ensure`/`onfail`) and inspect type invariants and verification status for a Faro symbol.",
            [
                (
                    "symbol",
                    schema_prop(
                        "string",
                        "Target function, type, or method (`fn`, `Type`, or `Type.method`).",
                        None,
                    ),
                ),
                paths_prop,
            ],
            ["symbol"],
        ),
    ])
}

fn tool_def<const P: usize, const R: usize>(
    name: &str,
    description: &str,
    properties: [(&str, Json); P],
    required: [&str; R],
) -> Json {
    Json::obj([
        ("name", Json::Str(name.to_string())),
        ("description", Json::Str(description.to_string())),
        (
            "inputSchema",
            Json::obj([
                ("type", Json::Str("object".to_string())),
                ("additionalProperties", Json::Bool(false)),
                ("properties", Json::obj(properties)),
                (
                    "required",
                    Json::Array(
                        required
                            .into_iter()
                            .map(|s| Json::Str(s.to_string()))
                            .collect(),
                    ),
                ),
            ]),
        ),
    ])
}

fn schema_prop(ty: &str, description: &str, extra: Option<Vec<(&str, Json)>>) -> Json {
    let mut entries = vec![
        ("type", Json::Str(ty.to_string())),
        ("description", Json::Str(description.to_string())),
    ];
    if let Some(ext) = extra {
        entries.extend(ext);
    }
    Json::obj(entries)
}
