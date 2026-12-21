use faro_mcp::server::{handle_message, serve_stdio, tool_definitions};
use faro_mcp::tools::McpWorkspace;
use faro_mcp::{parse_json, Json};
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(prefix: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "faro_mcp_server_test_{prefix}_{}_{}_{}",
            std::process::id(),
            nanos,
            seq
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self { path: dir }
    }

    fn write(&self, rel: &str, content: &str) {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&full, content).expect("write test file");
    }

    fn write_bytes(&self, rel: &str, bytes: &[u8]) {
        let full = self.path.join(rel);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&full, bytes).expect("write test bytes");
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn frame_content_length(body: &str) -> Vec<u8> {
    format!("Content-Length: {}\r\n\r\n{}", body.len(), body).into_bytes()
}

fn parse_content_length_frames(raw: &[u8]) -> Vec<Json> {
    let mut frames = Vec::new();
    let mut pos = 0;
    while pos < raw.len() {
        let rest = &raw[pos..];
        let header_end = rest
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("expected CRLFCRLF header terminator in Content-Length response");
        let header_str = std::str::from_utf8(&rest[..header_end]).expect("valid UTF-8 header");
        let len_line = header_str
            .lines()
            .find(|l| l.to_ascii_lowercase().starts_with("content-length:"))
            .expect("missing Content-Length header");
        let len: usize = len_line
            .split_once(':')
            .unwrap()
            .1
            .trim()
            .parse()
            .expect("valid Content-Length integer");
        let body_start = pos + header_end + 4;
        let body_end = body_start + len;
        assert!(
            body_end <= raw.len(),
            "Content-Length {len} exceeds remaining bytes {}",
            raw.len() - body_start
        );
        let body_str = std::str::from_utf8(&raw[body_start..body_end]).expect("valid UTF-8 body");
        assert_eq!(body_str.len(), len);
        frames.push(parse_json(body_str).expect("valid JSON body"));
        pos = body_end;
    }
    frames
}

fn create_sample_workspace(prefix: &str) -> TempDir {
    let tmp = TempDir::new(prefix);
    tmp.write(
        "ledger.faro",
        r#"pub struct Account {
    pub balance: u64,
    invariant balance >= 0
}

impl Account {
    pub fn debit(inout self, amount: u64) uses [Clock]
    contract {
        require amount > 0 && self.balance >= amount
        ensure self.balance <= old(self.balance)
    }
    {
        let _t = Clock.now()
        self.balance = self.balance - amount
    }
}
"#,
    );
    tmp.write(
        "service.faro",
        r#"fn apply_fee(inout acc: Account) {
    acc.debit(10)
}

pub fn settle(inout acc: Account) uses [Clock]
contract {
    require acc.balance >= 10
    ensure acc.balance < old(acc.balance)
}
{
    apply_fee(inout acc)
}
"#,
    );
    tmp
}

#[test]
fn tool_definitions_contains_all_six_schemas() {
    let defs = tool_definitions();
    let arr = defs
        .as_array()
        .expect("tool_definitions returns JSON array");
    assert_eq!(arr.len(), 6);

    let names: Vec<&str> = arr
        .iter()
        .map(|t| t.get("name").and_then(Json::as_str).unwrap())
        .collect();
    for expected in [
        "query_audit",
        "std_lookup",
        "speculative_check",
        "blast_radius",
        "explain",
        "run_contracts",
    ] {
        assert!(names.contains(&expected), "missing tool schema: {expected}");
    }

    for tool in arr {
        let name = tool.get("name").and_then(Json::as_str).unwrap();
        let desc = tool
            .get("description")
            .and_then(Json::as_str)
            .expect("tool description must be string");
        assert!(!desc.trim().is_empty(), "empty description for {name}");
        let schema = tool.get("inputSchema").expect("tool must have inputSchema");
        assert_eq!(
            schema.get("type").and_then(Json::as_str),
            Some("object"),
            "inputSchema.type must be object for {name}"
        );
        assert!(
            schema.get("properties").and_then(Json::as_obj).is_some(),
            "inputSchema.properties must be object for {name}"
        );
        assert!(
            schema.get("required").and_then(Json::as_array).is_some(),
            "inputSchema.required must be array for {name}"
        );
        assert_eq!(
            schema.get("additionalProperties").and_then(Json::as_bool),
            Some(false),
            "inputSchema.additionalProperties must be false for {name}"
        );
    }

    let std_tool = arr
        .iter()
        .find(|t| t.get("name").and_then(Json::as_str) == Some("std_lookup"))
        .unwrap();
    let std_text = std_tool.to_json_string();
    assert!(!std_text.contains("std.io"));
    assert!(!std_text.contains("traits"));
    assert!(!std_text.contains("language keywords"));
    assert!(std_text.contains("Vec.push"));
    assert!(std_text.contains("task.scope"));

    let explain_tool = arr
        .iter()
        .find(|t| t.get("name").and_then(Json::as_str) == Some("explain"))
        .unwrap();
    let explain_text = explain_tool.to_json_string();
    assert!(!explain_text.contains("W_DEAD_CODE"));
    assert!(explain_text.contains("E_USE_AFTER_MOVE"));
}

#[test]
fn newline_delimited_session_covers_lifecycle_notifications_and_all_six_tools() {
    let tmp = create_sample_workspace("ndjson");
    let ledger_before = fs::read_to_string(tmp.path.join("ledger.faro")).unwrap();

    let requests = [
        "",
        "   \t  ",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1.0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":99}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"query_audit","arguments":{"module":"ledger.faro","show_private":true}}}"#,
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"std_lookup","arguments":{"symbol":"Vec"}}}"#,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"speculative_check","arguments":{"edits":[{"file":"service.faro","content":"pub fn broken(acc: Account) {\n    acc.debit(1)\n}\n"}]}}}"#,
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"blast_radius","arguments":{"symbol":"Account.debit"}}}"#,
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"explain","arguments":{"code":"E_CAP_MISSING"}}}"#,
        r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"run_contracts","arguments":{"symbol":"Account.debit"}}}"#,
    ];

    let input = format!("{}\n", requests.join("\n"));
    let mut output = Vec::new();
    serve_stdio(Cursor::new(input.as_bytes()), &mut output, tmp.path.clone())
        .expect("serve_stdio should succeed");

    let out_str = String::from_utf8(output).expect("valid UTF-8 output");
    let lines: Vec<&str> = out_str.lines().collect();
    // 2 notifications must emit NO responses -> 11 requests - 2 notifications = 9 responses.
    assert_eq!(
        lines.len(),
        9,
        "expected 9 responses (notifications suppressed), got {}:\n{out_str}",
        lines.len()
    );

    let responses: Vec<Json> = lines
        .iter()
        .map(|l| parse_json(l).expect("each line must be valid JSON"))
        .collect();

    // id 1: initialize
    let init = &responses[0];
    assert_eq!(init.get("id").and_then(Json::as_i64), Some(1));
    let init_res = init.get("result").unwrap();
    assert_eq!(
        init_res.get("protocolVersion").and_then(Json::as_str),
        Some("2025-03-26")
    );
    assert!(init_res
        .get("capabilities")
        .and_then(|c| c.get("tools"))
        .is_some());
    assert_eq!(
        init_res
            .get("serverInfo")
            .and_then(|s| s.get("name"))
            .and_then(Json::as_str),
        Some("faro-mcp")
    );
    assert_eq!(
        init_res
            .get("serverInfo")
            .and_then(|s| s.get("version"))
            .and_then(Json::as_str),
        Some("0.1.0")
    );

    // id 2: ping (no responses emitted for notifications in between!)
    assert_eq!(responses[1].get("id").and_then(Json::as_i64), Some(2));
    assert_eq!(
        responses[1]
            .get("result")
            .and_then(Json::as_obj)
            .map(|m| m.len()),
        Some(0)
    );

    // id 3: tools/list
    assert_eq!(responses[2].get("id").and_then(Json::as_i64), Some(3));
    let listed_tools = responses[2]
        .get("result")
        .and_then(|r| r.get("tools"))
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(listed_tools.len(), 6);

    // Helper to assert standard MCP tool call envelope
    let assert_tool_ok = |resp: &Json, expected_id: i64| -> Json {
        assert_eq!(resp.get("id").and_then(Json::as_i64), Some(expected_id));
        let res = resp.get("result").expect("expected result");
        assert_eq!(res.get("isError").and_then(Json::as_bool), Some(false));
        let content = res.get("content").and_then(Json::as_array).unwrap();
        assert_eq!(content.len(), 1);
        assert_eq!(content[0].get("type").and_then(Json::as_str), Some("text"));
        let text = content[0].get("text").and_then(Json::as_str).unwrap();
        let parsed_text = parse_json(text).expect("content[0].text is valid JSON");
        let structured = res.get("structuredContent").expect("structuredContent");
        assert_eq!(&parsed_text, structured);
        structured.clone()
    };

    // id 4: query_audit
    let audit_sc = assert_tool_ok(&responses[3], 4);
    assert_eq!(audit_sc.get("ok").and_then(Json::as_bool), Some(true));
    assert!(audit_sc.get("audit").is_some());

    // id 5: std_lookup
    let std_sc = assert_tool_ok(&responses[4], 5);
    assert!(std_sc.get("count").and_then(Json::as_i64).unwrap_or(0) >= 1);

    // id 6: speculative_check (should catch missing inout / missing Clock cap without touching disk!)
    let spec_sc = assert_tool_ok(&responses[5], 6);
    assert_eq!(spec_sc.get("ok").and_then(Json::as_bool), Some(false));
    assert!(!spec_sc
        .get("diagnostics")
        .and_then(Json::as_array)
        .unwrap()
        .is_empty());
    assert_eq!(
        fs::read_to_string(tmp.path.join("ledger.faro")).unwrap(),
        ledger_before
    );
    assert!(fs::read_to_string(tmp.path.join("service.faro"))
        .unwrap()
        .contains("apply_fee"));

    // id 7: blast_radius
    let blast_sc = assert_tool_ok(&responses[6], 7);
    let callers = blast_sc
        .get("transitive_callers")
        .and_then(Json::as_array)
        .unwrap();
    assert!(callers.contains(&Json::Str("apply_fee".into())));
    assert!(callers.contains(&Json::Str("settle".into())));

    // id 8: explain
    let explain_sc = assert_tool_ok(&responses[7], 8);
    assert_eq!(explain_sc.get("found").and_then(Json::as_bool), Some(true));

    // id 9: run_contracts
    let contracts_sc = assert_tool_ok(&responses[8], 9);
    assert_eq!(
        contracts_sc.get("found").and_then(Json::as_bool),
        Some(true)
    );
    assert_eq!(
        contracts_sc.get("status").and_then(Json::as_str),
        Some("tier2_passed")
    );
    let ver = contracts_sc.get("verification").unwrap();
    assert_eq!(ver.get("tier2_passed").and_then(Json::as_bool), Some(true));
    let kill_rate = ver
        .get("kill_rate_pct")
        .and_then(Json::as_i64)
        .expect("kill_rate_pct must be integer");
    let prop_arr = contracts_sc
        .get("property")
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(prop_arr.len(), 1);
    assert_eq!(
        prop_arr[0].get("passed").and_then(Json::as_bool),
        Some(true)
    );
    assert_eq!(
        prop_arr[0].get("cases_run").and_then(Json::as_i64),
        Some(48)
    );
    let mut_arr = contracts_sc
        .get("mutation")
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(mut_arr.len(), 1);
    assert_eq!(
        mut_arr[0].get("kill_rate_pct").and_then(Json::as_i64),
        Some(kill_rate)
    );
}

#[test]
fn real_spec_examples_valid_workspace_tools_succeed() {
    let examples_dir = repo_root().join("spec/examples/valid");
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":"q1","method":"tools/call","params":{"name":"query_audit","arguments":{"module":"01_ledger_contract.faro"}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":"b1","method":"tools/call","params":{"name":"blast_radius","arguments":{"symbol":"debit","paths":["01_ledger_contract.faro"]}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":"c1","method":"tools/call","params":{"name":"run_contracts","arguments":{"symbol":"debit","paths":["01_ledger_contract.faro"]}}}"#,
        "\n"
    );

    let mut output = Vec::new();
    serve_stdio(Cursor::new(input.as_bytes()), &mut output, examples_dir)
        .expect("serve_stdio on spec/examples/valid");
    let out_str = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = out_str.lines().collect();
    assert_eq!(lines.len(), 3);

    let r0 = parse_json(lines[0]).unwrap();
    assert_eq!(r0.get("id").and_then(Json::as_str), Some("q1"));
    assert_eq!(
        r0.get("result")
            .and_then(|r| r.get("structuredContent"))
            .and_then(|s| s.get("ok"))
            .and_then(Json::as_bool),
        Some(true)
    );

    let r2 = parse_json(lines[2]).unwrap();
    let r2_sc = r2
        .get("result")
        .and_then(|r| r.get("structuredContent"))
        .unwrap();
    assert_eq!(r2_sc.get("found").and_then(Json::as_bool), Some(true));
    assert_eq!(
        r2_sc.get("status").and_then(Json::as_str),
        Some("tier2_passed")
    );
    let r2_ver = r2_sc.get("verification").unwrap();
    assert_eq!(
        r2_ver.get("tier2_passed").and_then(Json::as_bool),
        Some(true)
    );
    assert_eq!(r2_ver.get("kill_rate_pct").and_then(Json::as_i64), Some(50));
    let r2_mut = r2_sc.get("mutation").and_then(Json::as_array).unwrap();
    assert_eq!(r2_mut.len(), 1);
    assert_eq!(
        r2_mut[0].get("kill_rate_pct").and_then(Json::as_i64),
        Some(50)
    );
    let survivors = r2_mut[0]
        .get("survivors")
        .and_then(Json::as_array)
        .expect("survivors array");
    assert!(
        !survivors.is_empty(),
        "50% kill rate on 01_ledger_contract.faro must produce surviving mutants"
    );
    for s in survivors {
        assert!(s.get("id").and_then(Json::as_i64).is_some());
        assert!(s
            .get("kind")
            .and_then(Json::as_str)
            .is_some_and(|k| !k.is_empty()));
        assert!(s.get("block").and_then(Json::as_i64).is_some());
        assert!(s
            .get("description")
            .and_then(Json::as_str)
            .is_some_and(|d| !d.is_empty()));
        assert_eq!(s.get("killed").and_then(Json::as_bool), Some(false));
        assert_eq!(s.get("killed_by"), Some(&Json::Null));
    }
}

#[test]
fn run_contracts_over_stdio_reports_tier2_failed_with_counterexample() {
    let tmp = TempDir::new("buggy_contract_stdio");
    tmp.write(
        "buggy.faro",
        r#"pub fn unchecked_sub(a: u64, b: u64) -> u64
contract {
    require b > 0
    ensure result <= a
} {
    return a - b
}
"#,
    );
    let req = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"run_contracts","arguments":{"symbol":"unchecked_sub"}}}"#;
    let mut output = Vec::new();
    serve_stdio(
        Cursor::new(format!("{req}\n").as_bytes()),
        &mut output,
        tmp.path.clone(),
    )
    .expect("serve_stdio");
    let out_str = String::from_utf8(output).unwrap();
    let resp = parse_json(out_str.trim()).unwrap();
    let sc = resp
        .get("result")
        .and_then(|r| r.get("structuredContent"))
        .unwrap();
    assert_eq!(sc.get("found").and_then(Json::as_bool), Some(true));
    assert_eq!(
        sc.get("status").and_then(Json::as_str),
        Some("tier2_failed")
    );
    assert_eq!(
        sc.get("verification")
            .and_then(|v| v.get("tier2_passed"))
            .and_then(Json::as_bool),
        Some(false)
    );
    let props = sc.get("property").and_then(Json::as_array).unwrap();
    assert_eq!(props.len(), 1);
    assert_eq!(props[0].get("passed").and_then(Json::as_bool), Some(false));
    let ce = props[0].get("counterexample").unwrap();
    assert_eq!(ce.get("trap_kind").and_then(Json::as_str), Some("Overflow"));
    assert_eq!(ce.get("args").and_then(Json::as_array).unwrap().len(), 2);
}

#[test]
fn run_contracts_over_stdio_proves_09_verify_find_tier3() {
    let tmp = TempDir::new("verify_find_tier3");
    tmp.write(
        "09_verify_find.faro",
        include_str!("../../../spec/examples/valid/09_verify_find.faro"),
    );
    let req = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"run_contracts","arguments":{"symbol":"find","paths":["09_verify_find.faro"]}}}"#;
    let mut output = Vec::new();
    serve_stdio(
        Cursor::new(format!("{req}\n").as_bytes()),
        &mut output,
        tmp.path.clone(),
    )
    .expect("serve_stdio");
    let out_str = String::from_utf8(output).unwrap();
    let resp = parse_json(out_str.trim()).unwrap();
    let sc = resp
        .get("result")
        .and_then(|r| r.get("structuredContent"))
        .unwrap();
    assert_eq!(sc.get("found").and_then(Json::as_bool), Some(true));
    assert_eq!(sc.get("ok").and_then(Json::as_bool), Some(true));

    let tier3 = sc
        .get("tier3")
        .and_then(Json::as_array)
        .expect("tier3 array");
    assert_eq!(tier3.len(), 1);
    assert_eq!(tier3[0].get("fn_name").and_then(Json::as_str), Some("find"));
    assert!(
        tier3[0]
            .get("obligations_checked")
            .and_then(Json::as_i64)
            .is_some_and(|n| n > 0),
        "expected obligations_checked > 0: {:?}",
        tier3[0]
    );
    if faro_verify::z3_available() {
        assert_eq!(
            tier3[0].get("status").and_then(Json::as_str),
            Some("proved")
        );
        assert_eq!(tier3[0].get("detail"), Some(&Json::Null));
    } else {
        assert_eq!(
            tier3[0].get("status").and_then(Json::as_str),
            Some("solver_unavailable")
        );
    }
}

#[test]
fn content_length_framed_session_handles_multibyte_utf8_and_lf_headers() {
    let tmp = create_sample_workspace("cl_utf8");

    // Multi-byte UTF-8 characters (Chinese + emoji) inside JSON payload to verify byte-accurate Content-Length
    let req1 = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#;
    let notif = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    let req2 = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"speculative_check","arguments":{"edits":[{"file":"utf8_虚拟.faro","content":"/// 扣减账户余额 🚀\npub fn ping_utf8() -> u64 { 42 }\n"}]}}}"#;
    let req3 = r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"explain","arguments":{"code":"E_CAP_MISSING"}}}"#;

    let mut wire = Vec::new();
    wire.extend_from_slice(&frame_content_length(req1));
    // Also test case-insensitive header + LF-only header separator + blank line between frames
    wire.extend_from_slice(b"\r\n");
    wire.extend_from_slice(format!("content-length: {}\n\n{}", notif.len(), notif).as_bytes());
    wire.extend_from_slice(&frame_content_length(req2));
    wire.extend_from_slice(&frame_content_length(req3));

    let mut output = Vec::new();
    serve_stdio(Cursor::new(wire), &mut output, tmp.path.clone())
        .expect("serve_stdio Content-Length session");

    let frames = parse_content_length_frames(&output);
    assert_eq!(frames.len(), 3);

    assert_eq!(frames[0].get("id").and_then(Json::as_i64), Some(1));
    assert_eq!(
        frames[0]
            .get("result")
            .and_then(|r| r.get("serverInfo"))
            .and_then(|s| s.get("name"))
            .and_then(Json::as_str),
        Some("faro-mcp")
    );

    assert_eq!(frames[1].get("id").and_then(Json::as_i64), Some(2));
    assert_eq!(
        frames[1]
            .get("result")
            .and_then(|r| r.get("structuredContent"))
            .and_then(|s| s.get("ok"))
            .and_then(Json::as_bool),
        Some(true)
    );

    assert_eq!(frames[2].get("id").and_then(Json::as_i64), Some(3));
    assert_eq!(
        frames[2]
            .get("result")
            .and_then(|r| r.get("structuredContent"))
            .and_then(|s| s.get("found"))
            .and_then(Json::as_bool),
        Some(true)
    );
}

#[test]
fn jsonrpc_error_codes_and_tool_execution_errors() {
    let tmp = create_sample_workspace("errors");
    tmp.write_bytes("bad_utf8.faro", &[0xFF, 0xFE, 0x00, 0x80]);

    let lines = [
        // -32700 Parse error (malformed JSON)
        "{not valid json",
        // -32600 Invalid Request (non-object)
        "[1, 2, 3]",
        // -32600 Invalid Request (missing jsonrpc: "2.0", preserves id)
        r#"{"id":10,"method":"ping"}"#,
        // -32600 Invalid Request (wrong jsonrpc version, preserves id)
        r#"{"jsonrpc":"1.0","id":11,"method":"ping"}"#,
        // -32600 Invalid Request (missing method)
        r#"{"jsonrpc":"2.0","id":12}"#,
        // -32601 Method not found
        r#"{"jsonrpc":"2.0","id":13,"method":"unknown/method"}"#,
        // -32602 Invalid params (tools/call missing params)
        r#"{"jsonrpc":"2.0","id":14,"method":"tools/call"}"#,
        // -32602 Invalid params (tools/call missing name)
        r#"{"jsonrpc":"2.0","id":15,"method":"tools/call","params":{"arguments":{}}}"#,
        // -32602 Invalid params (tools/call non-object arguments)
        r#"{"jsonrpc":"2.0","id":16,"method":"tools/call","params":{"name":"ping","arguments":[]}}"#,
        // -32602 Invalid params (unknown tool name)
        r#"{"jsonrpc":"2.0","id":17,"method":"tools/call","params":{"name":"no_such_tool","arguments":{}}}"#,
        // -32602 Invalid params (missing required tool argument)
        r#"{"jsonrpc":"2.0","id":18,"method":"tools/call","params":{"name":"explain","arguments":{}}}"#,
        // isError: true (ExecutionError from reading invalid UTF-8 .faro file in query_audit)
        r#"{"jsonrpc":"2.0","id":19,"method":"tools/call","params":{"name":"query_audit","arguments":{"module":"bad_utf8.faro"}}}"#,
        // Valid ping afterwards proves loop survived parse/request errors
        r#"{"jsonrpc":"2.0","id":20,"method":"ping"}"#,
    ];

    let input = format!("{}\n", lines.join("\n"));
    let mut output = Vec::new();
    serve_stdio(Cursor::new(input.as_bytes()), &mut output, tmp.path.clone())
        .expect("serve_stdio should continue after errors");

    let out_str = String::from_utf8(output).unwrap();
    let resps: Vec<Json> = out_str
        .lines()
        .map(|l| parse_json(l).expect("response line must be valid JSON"))
        .collect();
    assert_eq!(resps.len(), lines.len());

    // -32700 Parse error with id: null
    assert_eq!(resps[0].get("id"), Some(&Json::Null));
    assert_eq!(
        resps[0]
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(Json::as_i64),
        Some(-32700)
    );

    // -32600 Invalid Request (non-object -> id: null)
    assert_eq!(resps[1].get("id"), Some(&Json::Null));
    assert_eq!(
        resps[1]
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(Json::as_i64),
        Some(-32600)
    );

    // -32600 preserving id 10, 11, 12
    for (idx, expected_id) in [(2, 10), (3, 11), (4, 12)] {
        assert_eq!(
            resps[idx].get("id").and_then(Json::as_i64),
            Some(expected_id)
        );
        assert_eq!(
            resps[idx]
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(Json::as_i64),
            Some(-32600)
        );
    }

    // -32601 Method not found (id 13)
    assert_eq!(resps[5].get("id").and_then(Json::as_i64), Some(13));
    assert_eq!(
        resps[5]
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(Json::as_i64),
        Some(-32601)
    );

    // -32602 Invalid params (ids 14..=18)
    for (idx, expected_id) in [(6, 14), (7, 15), (8, 16), (9, 17), (10, 18)] {
        assert_eq!(
            resps[idx].get("id").and_then(Json::as_i64),
            Some(expected_id)
        );
        assert_eq!(
            resps[idx]
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(Json::as_i64),
            Some(-32602)
        );
    }

    // isError: true (id 19)
    assert_eq!(resps[11].get("id").and_then(Json::as_i64), Some(19));
    assert!(resps[11].get("error").is_none());
    let exec_err = resps[11].get("result").unwrap();
    assert_eq!(exec_err.get("isError").and_then(Json::as_bool), Some(true));
    assert!(
        !exec_err.get("content").and_then(Json::as_array).unwrap()[0]
            .get("text")
            .and_then(Json::as_str)
            .unwrap()
            .is_empty()
    );

    // Subsequent valid ping succeeds (id 20)
    assert_eq!(resps[12].get("id").and_then(Json::as_i64), Some(20));
    assert!(resps[12].get("result").is_some());
}

#[test]
fn content_length_parse_error_and_nonexistent_workspace_root_execution_error() {
    let missing_root = std::env::temp_dir().join("faro_mcp_definitely_missing_root_987654");
    let bad_json = "{broken";
    let good_call = r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"blast_radius","arguments":{"symbol":"Foo"}}}"#;

    let mut wire = Vec::new();
    wire.extend_from_slice(&frame_content_length(bad_json));
    wire.extend_from_slice(&frame_content_length(good_call));

    let mut output = Vec::new();
    serve_stdio(Cursor::new(wire), &mut output, missing_root.clone())
        .expect("serve_stdio handles Content-Length errors cleanly");

    let frames = parse_content_length_frames(&output);
    assert_eq!(frames.len(), 2);

    assert_eq!(frames[0].get("id"), Some(&Json::Null));
    assert_eq!(
        frames[0]
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(Json::as_i64),
        Some(-32700)
    );

    assert_eq!(frames[1].get("id").and_then(Json::as_i64), Some(2));
    assert_eq!(
        frames[1]
            .get("result")
            .and_then(|r| r.get("isError"))
            .and_then(Json::as_bool),
        Some(true)
    );

    // Direct handle_message check for notification returning None
    let ws = McpWorkspace::new(missing_root);
    let notif = parse_json(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap();
    assert_eq!(handle_message(&ws, &notif), None);
}

#[test]
fn rejects_oversized_content_length_and_recovers_from_invalid_utf8_newline() {
    let tmp = create_sample_workspace("limits");

    // 1. Content-Length exceeding 16 MiB must fail cleanly without allocating
    let oversized = b"Content-Length: 16777217\r\n\r\n{}";
    let mut out1 = Vec::new();
    let err = serve_stdio(Cursor::new(oversized), &mut out1, tmp.path.clone())
        .expect_err("oversized Content-Length should return io::Error");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

    // 2. Invalid UTF-8 bytes in newline-delimited mode emit -32700 and keep serving
    let mut mixed = Vec::new();
    mixed.extend_from_slice(b"\xFF\xFE\n");
    mixed.extend_from_slice(br#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
    mixed.push(b'\n');
    let mut out2 = Vec::new();
    serve_stdio(Cursor::new(mixed), &mut out2, tmp.path.clone())
        .expect("serve_stdio should recover from invalid UTF-8 line");
    let out_str = String::from_utf8(out2).unwrap();
    let lines: Vec<&str> = out_str.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(
        parse_json(lines[0])
            .unwrap()
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(Json::as_i64),
        Some(-32700)
    );
    assert_eq!(
        parse_json(lines[1])
            .unwrap()
            .get("id")
            .and_then(Json::as_i64),
        Some(1)
    );
}

#[test]
fn header_order_missing_and_conflicting_content_length_and_truncated_eof() {
    let tmp = create_sample_workspace("headers");

    // 1. Content-Type before Content-Length, followed by missing Content-Length, then valid frame
    let ping_req = r#"{"jsonrpc":"2.0","id":7,"method":"ping"}"#;
    let mut wire1 = Vec::new();
    wire1.extend_from_slice(
        format!(
            "Content-Type: application/vscode-jsonrpc; charset=utf-8\r\nContent-Length: {}\r\n\r\n{}",
            ping_req.len(),
            ping_req
        )
        .as_bytes(),
    );
    wire1.extend_from_slice(b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n");
    wire1.extend_from_slice(&frame_content_length(ping_req));

    let mut out1 = Vec::new();
    serve_stdio(Cursor::new(wire1), &mut out1, tmp.path.clone())
        .expect("serve_stdio should handle Content-Type before Content-Length and missing length");

    let frames1 = parse_content_length_frames(&out1);
    assert_eq!(frames1.len(), 3);
    assert_eq!(frames1[0].get("id").and_then(Json::as_i64), Some(7));
    assert!(frames1[0].get("result").is_some());
    assert_eq!(frames1[1].get("id"), Some(&Json::Null));
    assert_eq!(
        frames1[1]
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(Json::as_i64),
        Some(-32700)
    );
    assert_eq!(frames1[2].get("id").and_then(Json::as_i64), Some(7));
    assert!(frames1[2].get("result").is_some());

    // 2. Conflicting duplicate Content-Length emits -32700 in Content-Length framing
    let conflicting = b"Content-Length: 10\r\nContent-Length: 20\r\n\r\n{\"a\":12345}";
    let mut out2 = Vec::new();
    serve_stdio(Cursor::new(conflicting), &mut out2, tmp.path.clone())
        .expect("conflicting Content-Length emits -32700 cleanly");
    let frames2 = parse_content_length_frames(&out2);
    assert_eq!(frames2.len(), 1);
    assert_eq!(frames2[0].get("id"), Some(&Json::Null));
    assert_eq!(
        frames2[0]
            .get("error")
            .and_then(|e| e.get("code"))
            .and_then(Json::as_i64),
        Some(-32700)
    );

    // 3. Truncated Content-Length body EOF returns io::ErrorKind::UnexpectedEof
    let truncated_body = b"Content-Length: 50\r\n\r\n{\"jsonrpc\"";
    let mut out3 = Vec::new();
    let err = serve_stdio(Cursor::new(truncated_body), &mut out3, tmp.path.clone())
        .expect_err("truncated Content-Length body must return UnexpectedEof");
    assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
}

#[test]
fn invalid_id_types_return_minus_32600_and_null_id_is_preserved() {
    let tmp = create_sample_workspace("ids");
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":true,"method":"ping"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":[],"method":"ping"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":null,"method":"ping"}"#,
        "\n",
    );

    let mut output = Vec::new();
    serve_stdio(Cursor::new(input.as_bytes()), &mut output, tmp.path.clone())
        .expect("serve_stdio handles id edge cases");

    let out_str = String::from_utf8(output).unwrap();
    let resps: Vec<Json> = out_str
        .lines()
        .map(|l| parse_json(l).expect("valid response JSON"))
        .collect();
    assert_eq!(resps.len(), 4);

    for resp in &resps[..3] {
        assert_eq!(resp.get("id"), Some(&Json::Null));
        assert_eq!(
            resp.get("error")
                .and_then(|e| e.get("code"))
                .and_then(Json::as_i64),
            Some(-32600)
        );
    }

    assert_eq!(resps[3].get("id"), Some(&Json::Null));
    assert!(resps[3].get("error").is_none());
    assert_eq!(
        resps[3]
            .get("result")
            .and_then(Json::as_obj)
            .map(|m| m.len()),
        Some(0)
    );
}

struct RepeatingByteReader {
    byte: u8,
    remaining: usize,
    bytes_read: usize,
}

impl std::io::Read for RepeatingByteReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.remaining == 0 {
            return Ok(0);
        }
        let n = buf.len().min(self.remaining);
        buf[..n].fill(self.byte);
        self.remaining -= n;
        self.bytes_read += n;
        Ok(n)
    }
}

#[test]
fn rejects_oversized_header_line_too_many_headers_oversized_ndjson_and_plus_content_length() {
    let tmp = create_sample_workspace("bounded_reads");

    // 1. Oversized subsequent header line (> 64 KiB)
    let big_val = "a".repeat(64 * 1024 + 1);
    let big_sub_header = format!("Content-Length: 2\r\nX-Pad: {big_val}\r\n\r\n{{}}");
    let mut out1 = Vec::new();
    let err1 = serve_stdio(
        Cursor::new(big_sub_header.as_bytes()),
        &mut out1,
        tmp.path.clone(),
    )
    .expect_err("oversized subsequent header line must return InvalidData");
    assert_eq!(err1.kind(), std::io::ErrorKind::InvalidData);

    // 2. Oversized first header line (> 64 KiB)
    let big_first_header = format!("X-Pad: {big_val}\r\nContent-Length: 2\r\n\r\n{{}}");
    let mut out2 = Vec::new();
    let err2 = serve_stdio(
        Cursor::new(big_first_header.as_bytes()),
        &mut out2,
        tmp.path.clone(),
    )
    .expect_err("oversized first header line must return InvalidData");
    assert_eq!(err2.kind(), std::io::ErrorKind::InvalidData);

    // 3. Too many headers in one frame (> 128)
    let mut many_headers = String::from("Content-Length: 2\r\n");
    for i in 0..128 {
        many_headers.push_str(&format!("X-H{i}: 1\r\n"));
    }
    many_headers.push_str("\r\n{}");
    let mut out3 = Vec::new();
    let err3 = serve_stdio(
        Cursor::new(many_headers.as_bytes()),
        &mut out3,
        tmp.path.clone(),
    )
    .expect_err("too many headers must return InvalidData");
    assert_eq!(err3.kind(), std::io::ErrorKind::InvalidData);

    // 4. Oversized NDJSON line (> 16 MiB) fails with InvalidData without reading whole stream
    let max_ndjson = 16 * 1024 * 1024;
    let stream = RepeatingByteReader {
        byte: b'{',
        remaining: max_ndjson * 2,
        bytes_read: 0,
    };
    let mut buf_reader = std::io::BufReader::with_capacity(8192, stream);
    let mut out4 = Vec::new();
    let err4 = serve_stdio(&mut buf_reader, &mut out4, tmp.path.clone())
        .expect_err("oversized NDJSON line must return InvalidData");
    assert_eq!(err4.kind(), std::io::ErrorKind::InvalidData);
    assert!(
        buf_reader.get_ref().bytes_read <= max_ndjson + 8192,
        "reader read too many bytes: {}",
        buf_reader.get_ref().bytes_read
    );

    // 5. Content-Length with leading `+` sign is rejected as InvalidData
    let plus_len = b"Content-Length: +10\r\n\r\n{\"id\":1}\n";
    let mut out5 = Vec::new();
    let err5 = serve_stdio(Cursor::new(plus_len), &mut out5, tmp.path.clone())
        .expect_err("Content-Length with `+` must return InvalidData");
    assert_eq!(err5.kind(), std::io::ErrorKind::InvalidData);
}

#[test]
fn rejects_non_object_params_and_unknown_tool_argument_keys_with_minus_32602() {
    let tmp = create_sample_workspace("params_validation");
    let input = concat!(
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":[]}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":2,"method":"ping","params":"bad"}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/list","params":42}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":4,"method":"ping","params":null}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":5,"method":"tools/list","params":null}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"query_audit","arguments":{"module":"ledger.faro","showPrivate":true}}}"#,
        "\n",
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"speculative_check","arguments":{"edits":[{"file":"ledger.faro","content":"","extra":1}]}}}"#,
        "\n",
    );

    let mut output = Vec::new();
    serve_stdio(Cursor::new(input.as_bytes()), &mut output, tmp.path.clone())
        .expect("serve_stdio should handle invalid params");

    let out_str = String::from_utf8(output).unwrap();
    let resps: Vec<Json> = out_str
        .lines()
        .map(|l| parse_json(l).expect("valid JSON"))
        .collect();
    assert_eq!(resps.len(), 7);

    for (idx, expected_id) in [(0, 1), (1, 2), (2, 3), (5, 6), (6, 7)] {
        assert_eq!(
            resps[idx].get("id").and_then(Json::as_i64),
            Some(expected_id)
        );
        assert_eq!(
            resps[idx]
                .get("error")
                .and_then(|e| e.get("code"))
                .and_then(Json::as_i64),
            Some(-32602),
            "expected -32602 for id {expected_id}, got {:?}",
            resps[idx]
        );
    }

    // `params: null` succeeds for ping and tools/list
    assert_eq!(resps[3].get("id").and_then(Json::as_i64), Some(4));
    assert!(resps[3].get("result").is_some());
    assert_eq!(resps[4].get("id").and_then(Json::as_i64), Some(5));
    assert!(resps[4].get("result").is_some());
}
