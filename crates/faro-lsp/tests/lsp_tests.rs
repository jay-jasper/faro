use faro_lsp::{
    offset_to_position, parse_json, position_to_offset, run_stdio, Json, LspServer, Position,
};
use std::io::Cursor;

fn req(id: i64, method: &str, params: Json) -> Json {
    Json::obj([
        ("jsonrpc", Json::Str("2.0".into())),
        ("id", Json::Int(id)),
        ("method", Json::Str(method.into())),
        ("params", params),
    ])
}

fn notif(method: &str, params: Json) -> Json {
    Json::obj([
        ("jsonrpc", Json::Str("2.0".into())),
        ("method", Json::Str(method.into())),
        ("params", params),
    ])
}

fn encode_lsp_frame(msg: &Json) -> Vec<u8> {
    let body = msg.to_json_string();
    format!("Content-Length: {}\r\n\r\n{}", body.len(), body).into_bytes()
}

fn decode_lsp_frames(bytes: &[u8]) -> Vec<Json> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < bytes.len() {
        let rest = &bytes[pos..];
        let header_end = rest
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("expected LSP header separator");
        let header_str = std::str::from_utf8(&rest[..header_end]).unwrap();
        let mut content_len = None;
        for line in header_str.split("\r\n") {
            if let Some(val) = line.strip_prefix("Content-Length:") {
                content_len = Some(val.trim().parse::<usize>().unwrap());
            }
        }
        let len = content_len.expect("Content-Length header");
        let body_start = pos + header_end + 4;
        let body_end = body_start + len;
        let body_str = std::str::from_utf8(&bytes[body_start..body_end]).unwrap();
        out.push(parse_json(body_str).expect("valid LSP JSON body"));
        pos = body_end;
    }
    out
}

#[test]
fn utf16_position_and_offset_conversions_round_trip() {
    let src = "fn a() {\n    let s = \"😀\"\n    return\n}\n";
    let emoji_byte = src.find('😀').unwrap();
    let pos = offset_to_position(src, emoji_byte);
    assert_eq!(
        pos,
        Position {
            line: 1,
            character: 13
        }
    );
    assert_eq!(position_to_offset(src, pos), emoji_byte);

    let after_emoji_byte = emoji_byte + '😀'.len_utf8();
    let after_pos = offset_to_position(src, after_emoji_byte);
    assert_eq!(
        after_pos,
        Position {
            line: 1,
            character: 15
        }
    );
    assert_eq!(position_to_offset(src, after_pos), after_emoji_byte);

    // Past-end line/character clamps cleanly.
    assert_eq!(
        position_to_offset(
            src,
            Position {
                line: 99,
                character: 50
            }
        ),
        src.len()
    );
}

#[test]
fn lifecycle_valid_doc_hover_definition_formatting_and_shutdown() {
    let mut server = LspServer::new();
    let uri = "file:///workspace/ledger.faro";

    // 1. initialize
    let init_msgs =
        server.handle_message(&req(1, "initialize", Json::obj([] as [(&str, Json); 0])));
    assert_eq!(init_msgs.len(), 1);
    let init_res = init_msgs[0].get("result").unwrap();
    let caps = init_res.get("capabilities").unwrap();
    assert_eq!(caps.get("textDocumentSync").and_then(Json::as_i64), Some(1));
    assert_eq!(
        caps.get("hoverProvider").and_then(Json::as_bool),
        Some(true)
    );
    assert_eq!(
        caps.get("definitionProvider").and_then(Json::as_bool),
        Some(true)
    );
    assert_eq!(
        caps.get("documentFormattingProvider")
            .and_then(Json::as_bool),
        Some(true)
    );
    assert_eq!(
        caps.get("codeActionProvider").and_then(Json::as_bool),
        Some(true)
    );
    assert_eq!(
        init_res
            .get("serverInfo")
            .and_then(|s| s.get("name"))
            .and_then(Json::as_str),
        Some("faro-lsp")
    );

    // 2. initialized
    let initialized_msgs =
        server.handle_message(&notif("initialized", Json::obj([] as [(&str, Json); 0])));
    assert!(initialized_msgs.is_empty());

    // 3. didOpen with valid Faro source (unformatted spacing on `pub fn main` to test formatting)
    let src = concat!(
        "pub struct Account {\n",
        "    pub balance: u64,\n",
        "}\n",
        "\n",
        "pub fn credit(acc: Account, amount: u64) -> u64 uses [Clock]\n",
        "contract {\n",
        "    require amount > 0\n",
        "    ensure result >= acc.balance\n",
        "}\n",
        "{\n",
        "    let t: u64 = Clock.now()\n",
        "    return acc.balance + amount + t - t\n",
        "}\n",
        "\n",
        "pub fn main() -> u64 uses [Clock] {\n",
        "    let a = Account(balance: 10)\n",
        "    return credit( a, 5 )\n",
        "}\n",
    );

    let open_msgs = server.handle_message(&notif(
        "textDocument/didOpen",
        Json::obj([(
            "textDocument",
            Json::obj([
                ("uri", Json::Str(uri.into())),
                ("languageId", Json::Str("faro".into())),
                ("version", Json::Int(1)),
                ("text", Json::Str(src.into())),
            ]),
        )]),
    ));
    assert_eq!(open_msgs.len(), 1);
    assert_eq!(
        open_msgs[0].get("method").and_then(Json::as_str),
        Some("textDocument/publishDiagnostics")
    );
    let open_diags = open_msgs[0]
        .get("params")
        .and_then(|p| p.get("diagnostics"))
        .and_then(Json::as_array)
        .unwrap();
    assert!(
        open_diags.is_empty(),
        "expected 0 diags, got: {open_diags:?}"
    );

    // 4. hover on `credit` call site in `main`
    let credit_call_offset = src.find("credit( a, 5 )").unwrap() + 2;
    let credit_call_pos = offset_to_position(src, credit_call_offset);
    let hover_msgs = server.handle_message(&req(
        2,
        "textDocument/hover",
        Json::obj([
            ("textDocument", Json::obj([("uri", Json::Str(uri.into()))])),
            ("position", credit_call_pos.to_json()),
        ]),
    ));
    assert_eq!(hover_msgs.len(), 1);
    let hover_md = hover_msgs[0]
        .get("result")
        .and_then(|r| r.get("contents"))
        .and_then(|c| c.get("value"))
        .and_then(Json::as_str)
        .unwrap();
    assert!(hover_md.contains("pub fn credit"), "{hover_md}");
    assert!(hover_md.contains("uses [Clock]"), "{hover_md}");
    assert!(hover_md.contains("Contract: present"), "{hover_md}");
    assert!(hover_md.contains("require amount > 0"), "{hover_md}");

    // hover on `Account` type in `credit` signature
    let account_use_offset = src.find("acc: Account").unwrap() + 6;
    let account_use_pos = offset_to_position(src, account_use_offset);
    let hover_struct = server.handle_message(&req(
        3,
        "textDocument/hover",
        Json::obj([
            ("textDocument", Json::obj([("uri", Json::Str(uri.into()))])),
            ("position", account_use_pos.to_json()),
        ]),
    ));
    let struct_md = hover_struct[0]
        .get("result")
        .and_then(|r| r.get("contents"))
        .and_then(|c| c.get("value"))
        .and_then(Json::as_str)
        .unwrap();
    assert!(struct_md.contains("pub struct Account"), "{struct_md}");
    assert!(struct_md.contains("pub balance: u64"), "{struct_md}");

    // 5. definition on `credit` call site jumps to `credit` declaration
    let def_msgs = server.handle_message(&req(
        4,
        "textDocument/definition",
        Json::obj([
            ("textDocument", Json::obj([("uri", Json::Str(uri.into()))])),
            ("position", credit_call_pos.to_json()),
        ]),
    ));
    assert_eq!(def_msgs.len(), 1);
    let def_res = def_msgs[0].get("result").unwrap();
    assert_eq!(def_res.get("uri").and_then(Json::as_str), Some(uri));
    let def_start_line = def_res
        .get("range")
        .and_then(|r| r.get("start"))
        .and_then(|s| s.get("line"))
        .and_then(Json::as_i64)
        .unwrap();
    assert_eq!(def_start_line, 4);

    // 6. formatting normalizes `credit( a, 5 )` -> `credit(a, 5)`
    let fmt_msgs = server.handle_message(&req(
        5,
        "textDocument/formatting",
        Json::obj([
            ("textDocument", Json::obj([("uri", Json::Str(uri.into()))])),
            (
                "options",
                Json::obj([
                    ("tabSize", Json::Int(4)),
                    ("insertSpaces", Json::Bool(true)),
                ]),
            ),
        ]),
    ));
    assert_eq!(fmt_msgs.len(), 1);
    let edits = fmt_msgs[0].get("result").and_then(Json::as_array).unwrap();
    assert_eq!(edits.len(), 1);
    let new_text = edits[0].get("newText").and_then(Json::as_str).unwrap();
    assert!(new_text.contains("credit(a, 5)"), "{new_text}");

    // 7. shutdown + exit
    let shutdown_msgs = server.handle_message(&req(6, "shutdown", Json::Null));
    assert_eq!(shutdown_msgs.len(), 1);
    assert_eq!(shutdown_msgs[0].get("result"), Some(&Json::Null));
    assert!(server.shutdown_requested());

    let exit_msgs = server.handle_message(&notif("exit", Json::Null));
    assert!(exit_msgs.is_empty());
    assert!(server.should_exit());
}

#[test]
fn diagnostics_code_action_quickfix_and_did_change_clear_diagnostics() {
    let mut server = LspServer::new();
    let uri = "file:///workspace/fixme.faro";

    // Rustism brace struct + missing Clock capability test: first test missing Clock capability
    let cap_err_src = "pub fn now_ticks() -> u64 {\n    return Clock.now()\n}\n";
    let open_msgs = server.handle_message(&notif(
        "textDocument/didOpen",
        Json::obj([(
            "textDocument",
            Json::obj([
                ("uri", Json::Str(uri.into())),
                ("languageId", Json::Str("faro".into())),
                ("version", Json::Int(1)),
                ("text", Json::Str(cap_err_src.into())),
            ]),
        )]),
    ));
    let diags = open_msgs[0]
        .get("params")
        .and_then(|p| p.get("diagnostics"))
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(diags.len(), 1);
    assert_eq!(
        diags[0].get("code").and_then(Json::as_str),
        Some("E_CAP_MISSING")
    );
    assert_eq!(diags[0].get("source").and_then(Json::as_str), Some("faro"));

    // Request codeAction overlapping the diagnostic on line 1
    let diag_range = diags[0].get("range").unwrap().clone();
    let ca_msgs = server.handle_message(&req(
        10,
        "textDocument/codeAction",
        Json::obj([
            ("textDocument", Json::obj([("uri", Json::Str(uri.into()))])),
            ("range", diag_range),
            (
                "context",
                Json::obj([("diagnostics", Json::Array(diags.to_vec()))]),
            ),
        ]),
    ));
    let actions = ca_msgs[0].get("result").and_then(Json::as_array).unwrap();
    assert_eq!(actions.len(), 1, "expected quickfix action: {actions:?}");
    assert_eq!(
        actions[0].get("kind").and_then(Json::as_str),
        Some("quickfix")
    );
    assert_eq!(
        actions[0].get("isPreferred").and_then(Json::as_bool),
        Some(true)
    );
    let uri_edits = actions[0]
        .get("edit")
        .and_then(|e| e.get("changes"))
        .and_then(|c| c.get(uri))
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(uri_edits.len(), 1);
    assert_eq!(
        uri_edits[0].get("newText").and_then(Json::as_str),
        Some(" uses [Clock]")
    );

    // Also verify a syntax Rustism produces quickfix CodeAction
    let rustism_uri = "file:///workspace/rustism.faro";
    let rustism_src = "pub struct Account { id: u64, balance: u64 }\npub fn ok() -> Account {\n    return Account { id: 1, balance: 0 }\n}\n";
    let r_open = server.handle_message(&notif(
        "textDocument/didOpen",
        Json::obj([(
            "textDocument",
            Json::obj([
                ("uri", Json::Str(rustism_uri.into())),
                ("languageId", Json::Str("faro".into())),
                ("version", Json::Int(1)),
                ("text", Json::Str(rustism_src.into())),
            ]),
        )]),
    ));
    let r_diags = r_open[0]
        .get("params")
        .and_then(|p| p.get("diagnostics"))
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(
        r_diags[0].get("code").and_then(Json::as_str),
        Some("E_RUSTISM_BRACE_STRUCT")
    );
    let r_ca = server.handle_message(&req(
        11,
        "textDocument/codeAction",
        Json::obj([
            (
                "textDocument",
                Json::obj([("uri", Json::Str(rustism_uri.into()))]),
            ),
            ("range", r_diags[0].get("range").unwrap().clone()),
        ]),
    ));
    let r_actions = r_ca[0].get("result").and_then(Json::as_array).unwrap();
    assert_eq!(r_actions.len(), 1);
    assert_eq!(
        r_actions[0].get("kind").and_then(Json::as_str),
        Some("quickfix")
    );

    // Apply didChange fixing the error -> publishDiagnostics drops to 0
    let fixed_src = "pub fn now_ticks() -> u64 uses [Clock] {\n    return Clock.now()\n}\n";
    let change_msgs = server.handle_message(&notif(
        "textDocument/didChange",
        Json::obj([
            (
                "textDocument",
                Json::obj([("uri", Json::Str(uri.into())), ("version", Json::Int(2))]),
            ),
            (
                "contentChanges",
                Json::Array(vec![Json::obj([("text", Json::Str(fixed_src.into()))])]),
            ),
        ]),
    ));
    assert_eq!(change_msgs.len(), 1);
    let post_diags = change_msgs[0]
        .get("params")
        .and_then(|p| p.get("diagnostics"))
        .and_then(Json::as_array)
        .unwrap();
    assert!(
        post_diags.is_empty(),
        "expected 0 diagnostics after fix, got: {post_diags:?}"
    );

    // didClose emits empty diagnostics
    let close_msgs = server.handle_message(&notif(
        "textDocument/didClose",
        Json::obj([("textDocument", Json::obj([("uri", Json::Str(uri.into()))]))]),
    ));
    assert_eq!(close_msgs.len(), 1);
    assert!(close_msgs[0]
        .get("params")
        .and_then(|p| p.get("diagnostics"))
        .and_then(Json::as_array)
        .unwrap()
        .is_empty());
}

#[test]
fn framed_stdio_session_runs_end_to_end() {
    let uri = "file:///tmp/framed.faro";
    let mut input = Vec::new();
    input.extend(encode_lsp_frame(&req(
        1,
        "initialize",
        Json::obj([] as [(&str, Json); 0]),
    )));
    input.extend(encode_lsp_frame(&notif(
        "initialized",
        Json::obj([] as [(&str, Json); 0]),
    )));
    input.extend(encode_lsp_frame(&notif(
        "textDocument/didOpen",
        Json::obj([(
            "textDocument",
            Json::obj([
                ("uri", Json::Str(uri.into())),
                ("languageId", Json::Str("faro".into())),
                ("version", Json::Int(1)),
                (
                    "text",
                    Json::Str("pub fn add(a: u64, b: u64) -> u64 {\n    return a + b\n}\n".into()),
                ),
            ]),
        )]),
    )));
    input.extend(encode_lsp_frame(&req(2, "shutdown", Json::Null)));
    input.extend(encode_lsp_frame(&notif("exit", Json::Null)));

    let mut output = Vec::new();
    run_stdio(Cursor::new(input), &mut output).expect("run_stdio succeeds");

    let frames = decode_lsp_frames(&output);
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0].get("id").and_then(Json::as_i64), Some(1));
    assert_eq!(
        frames[0]
            .get("result")
            .and_then(|r| r.get("serverInfo"))
            .and_then(|s| s.get("name"))
            .and_then(Json::as_str),
        Some("faro-lsp")
    );
    assert_eq!(
        frames[1].get("method").and_then(Json::as_str),
        Some("textDocument/publishDiagnostics")
    );
    assert!(frames[1]
        .get("params")
        .and_then(|p| p.get("diagnostics"))
        .and_then(Json::as_array)
        .unwrap()
        .is_empty());
    assert_eq!(frames[2].get("id").and_then(Json::as_i64), Some(2));
    assert_eq!(frames[2].get("result"), Some(&Json::Null));
}

#[test]
fn hover_and_definition_cover_all_item_kinds_locals_did_save_and_clean_fmt() {
    let mut server = LspServer::new();
    let uri = "file:///workspace/all_items.faro";
    let src = concat!(
        "pub type Amount = u64\n",
        "pub const LIMIT: Amount = 100\n",
        "static CALLS: u64 = 0\n",
        "pub enum Status {\n",
        "    Active,\n",
        "    Frozen,\n",
        "}\n",
        "pub trait Describable {\n",
        "    fn tag(self) -> u64\n",
        "}\n",
        "pub cap Audit {\n",
        "    fn record(code: u64)\n",
        "}\n",
        "pub struct Wallet {\n",
        "    pub balance: Amount,\n",
        "}\n",
        "impl Wallet {\n",
        "    pub fn deposit(inout self, amt: Amount) -> Amount uses [Audit] {\n",
        "        Audit.record(amt)\n",
        "        return self.balance + amt\n",
        "    }\n",
        "}\n",
        "pub fn use_all(w: Wallet) -> Amount uses [Audit] {\n",
        "    let local_amt: Amount = LIMIT\n",
        "    let st: Status = Status.Active\n",
        "    let mut copy = w\n",
        "    return copy.deposit(local_amt)\n",
        "}\n",
    );

    server.handle_message(&notif(
        "textDocument/didOpen",
        Json::obj([(
            "textDocument",
            Json::obj([
                ("uri", Json::Str(uri.into())),
                ("languageId", Json::Str("faro".into())),
                ("version", Json::Int(1)),
                ("text", Json::Str(src.into())),
            ]),
        )]),
    ));

    let hover_at = |server: &mut LspServer, id: i64, needle: &str, shift: usize| -> String {
        let offset = src.find(needle).unwrap() + shift;
        let pos = offset_to_position(src, offset);
        let resp = server.handle_message(&req(
            id,
            "textDocument/hover",
            Json::obj([
                ("textDocument", Json::obj([("uri", Json::Str(uri.into()))])),
                ("position", pos.to_json()),
            ]),
        ));
        resp[0]
            .get("result")
            .and_then(|r| r.get("contents"))
            .and_then(|c| c.get("value"))
            .and_then(Json::as_str)
            .unwrap()
            .to_string()
    };

    assert!(hover_at(&mut server, 1, "Amount = LIMIT", 0).contains("type alias"));
    assert!(hover_at(&mut server, 2, "LIMIT\n", 1).contains("constant"));
    assert!(hover_at(&mut server, 3, "CALLS:", 1).contains("static"));
    assert!(hover_at(&mut server, 4, "Status.Active", 1).contains("enum"));
    assert!(hover_at(&mut server, 5, "Describable", 1).contains("trait"));
    assert!(hover_at(&mut server, 6, "Audit.record", 1).contains("capability"));
    assert!(hover_at(&mut server, 7, "copy.deposit(local_amt)", 6).contains("method on `Wallet`"));

    // Hover on unknown identifier returns null.
    let unknown_pos = offset_to_position(src, src.find("local_amt =").unwrap_or(0));
    let null_hover = server.handle_message(&req(
        8,
        "textDocument/hover",
        Json::obj([
            ("textDocument", Json::obj([("uri", Json::Str(uri.into()))])),
            ("position", unknown_pos.to_json()),
        ]),
    ));
    assert_eq!(null_hover[0].get("result"), Some(&Json::Null));

    // Definition on `local_amt` in `copy.deposit(local_amt)` jumps to `let local_amt` line (line 23).
    let local_use = offset_to_position(src, src.find("deposit(local_amt)").unwrap() + 9);
    let def_local = server.handle_message(&req(
        9,
        "textDocument/definition",
        Json::obj([
            ("textDocument", Json::obj([("uri", Json::Str(uri.into()))])),
            ("position", local_use.to_json()),
        ]),
    ));
    let def_line = def_local[0]
        .get("result")
        .and_then(|r| r.get("range"))
        .and_then(|r| r.get("start"))
        .and_then(|s| s.get("line"))
        .and_then(Json::as_i64)
        .unwrap();
    assert_eq!(def_line, 23);

    // Formatting returns [] when already canonically formatted.
    let fmt_clean = server.handle_message(&req(
        10,
        "textDocument/formatting",
        Json::obj([("textDocument", Json::obj([("uri", Json::Str(uri.into()))]))]),
    ));
    assert_eq!(
        fmt_clean[0].get("result").and_then(Json::as_array),
        Some([].as_slice())
    );

    // didSave re-checks and emits publishDiagnostics.
    let save_msgs = server.handle_message(&notif(
        "textDocument/didSave",
        Json::obj([("textDocument", Json::obj([("uri", Json::Str(uri.into()))]))]),
    ));
    assert_eq!(save_msgs.len(), 1);
    assert_eq!(
        save_msgs[0].get("method").and_then(Json::as_str),
        Some("textDocument/publishDiagnostics")
    );
}
