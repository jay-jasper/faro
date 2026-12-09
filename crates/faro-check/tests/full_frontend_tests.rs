use faro_check::{check_single_source, check_workspace, SourceFile};
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn all_six_self_contained_spec_programs_pass_full_frontend_check() {
    let dir = repo_root().join("spec/examples/valid");
    for file in [
        "01_ledger_contract.faro",
        "02_view_lexer.faro",
        "05_systems_static_ffi.faro",
        "06_kernel_uart.faro",
        "08_ui_counter_view.faro",
        "09_verify_find.faro",
    ] {
        let path = dir.join(file);
        let src = fs::read_to_string(&path).expect("read spec file");
        let res = check_single_source(file, &src);
        assert!(
            res.diagnostics.is_empty(),
            "full check failed on {file}: {:#?}",
            res.diagnostics
        );
    }
}

#[test]
fn verified_patches_mark_valid_fixes_true_and_root_blocked_fixes_false() {
    // Missing `inout` at call site -> patch verified: true!
    let missing_inout = r#"
pub fn inc(inout x: u64) { x = x + 1 }
pub fn f() {
    let mut n: u64 = 0
    inc(n)
}
"#;
    let r1 = check_single_source("m.faro", missing_inout);
    assert_eq!(r1.diagnostics.len(), 1, "{:#?}", r1.diagnostics);
    assert_eq!(r1.diagnostics[0].code, "E_MISSING_INOUT");
    assert!(r1.diagnostics[0].verified_patches[0].verified);
    assert!(r1.diagnostics[0].verified_patches[0].blocked_by.is_none());

    // Spec §10.3 scenario: adding `Alloc` to a helper called by bare-metal `kmain`
    // is blocked by `kmain` lacking `Alloc` root -> verified: false + blocked_by!
    let bare_metal_blocked = vec![
        SourceFile {
            name: "console.faro".into(),
            content:
                "pub fn console_log(n: u64) -> String { return String.fmt(\"{}\", [n.to_string()]) }\n"
                    .into(),
        },
        SourceFile {
            name: "main.faro".into(),
            content: "@export(\"C\")\npub fn kmain() -> Never uses [Hardware] {\n    let s = console_log(1)\n    while true {}\n}\n"
                .into(),
        },
    ];
    let r2 = check_workspace(&bare_metal_blocked);
    let cap_diag = r2
        .diagnostics
        .iter()
        .find(|d| d.code == "E_CAP_MISSING" && d.span.file == "console.faro")
        .expect("expected E_CAP_MISSING in console.faro");
    assert!(!cap_diag.verified_patches.is_empty());
    assert!(!cap_diag.verified_patches[0].verified);
    assert!(cap_diag.verified_patches[0]
        .blocked_by
        .as_deref()
        .is_some_and(|b| b.contains("E_CAP_MISSING") && b.contains("main.faro")));
}

#[test]
fn syntax_patch_verifies_through_full_workspace_pipeline() {
    // Valid after replacing `::` with `.`
    let fixable = "pub fn f() -> Vec<u8> uses [Alloc] { return Vec::new() }\n";
    let r_ok = check_single_source("ok.faro", fixable);
    assert_eq!(r_ok.diagnostics.len(), 1, "{:#?}", r_ok.diagnostics);
    assert_eq!(r_ok.diagnostics[0].code, "E_RUSTISM_DOUBLE_COLON");
    assert!(r_ok.diagnostics[0].verified_patches[0].verified);
    assert!(r_ok.diagnostics[0].verified_patches[0].blocked_by.is_none());

    // Fixing `::` exposes missing `Alloc` capability -> blocked_by must cite E_CAP_MISSING!
    let exposes_semantic = "pub fn f() -> Vec<u8> { return Vec::new() }\n";
    let r_blocked = check_single_source("bad.faro", exposes_semantic);
    assert_eq!(
        r_blocked.diagnostics.len(),
        1,
        "{:#?}",
        r_blocked.diagnostics
    );
    assert_eq!(r_blocked.diagnostics[0].code, "E_RUSTISM_DOUBLE_COLON");
    assert!(!r_blocked.diagnostics[0].verified_patches[0].verified);
    assert!(r_blocked.diagnostics[0].verified_patches[0]
        .blocked_by
        .as_deref()
        .is_some_and(|b| b.contains("E_CAP_MISSING") && b.contains("bad.faro")));
}

#[test]
fn multi_file_workspace_checks_cross_file_calls_and_inferred_private_uses() {
    let files = vec![
        SourceFile {
            name: "clock_helper.faro".into(),
            content: r#"
fn private_tick() -> u64 {
    return Clock.now()
}

pub fn read_time() -> u64 uses [Clock] {
    return private_tick()
}
"#
            .into(),
        },
        SourceFile {
            name: "app.faro".into(),
            content: r#"
pub fn run() -> u64 uses [Clock] {
    return read_time()
}
"#
            .into(),
        },
    ];

    let res = check_workspace(&files);
    assert!(res.diagnostics.is_empty(), "{:#?}", res.diagnostics);
    let inferred = res
        .inferred_private_uses
        .get(&("clock_helper.faro".into(), "private_tick".into()))
        .expect("expected inferred_private_uses for private_tick");
    assert!(inferred.contains("Clock"), "{inferred:?}");
}

const STORE_HANDLE_GRAPH: &str = r#"
pub struct GraphNode {
    pub weight: u64,
    pub neighbors: Vec<Handle<GraphNode>>,
}

pub fn add_node(inout store: Store<GraphNode>, weight: u64) -> Handle<GraphNode> uses [Alloc] {
    let empty: Vec<Handle<GraphNode>> = Vec.new()
    return store.insert(GraphNode(weight: weight, neighbors: empty))
}

pub fn total_neighbor_weight(store: Store<GraphNode>, h: Handle<GraphNode>) -> u64 {
    return match store.get(h) {
        None => 0,
        Some(node) => {
            let mut sum: u64 = 0
            for nh in node.neighbors {
                sum = sum + match store.get(nh) {
                    Some(n) => n.weight,
                    None => 0,
                }
            }
            sum
        }
    }
}
"#;

#[test]
fn store_handle_graph_program_passes_full_frontend_check() {
    let res = check_single_source("graph.faro", STORE_HANDLE_GRAPH);
    assert!(res.diagnostics.is_empty(), "{:#?}", res.diagnostics);
}

#[test]
fn early_return_unique_handle_passes_all_passes() {
    let src = r#"
pub unique struct FileHandle { fd: u64 }
extern "C" {
    fn raw_close(take h: FileHandle)
}
pub fn close(take h: FileHandle) uses [Ffi] { unsafe { raw_close(h) } }
pub fn process(done: bool) uses [Ffi] {
    let h = FileHandle(fd: 1)
    if done {
        close(h)
        return
    }
    close(h)
}
"#;
    let res = check_single_source("handle.faro", src);
    assert!(res.diagnostics.is_empty(), "{:#?}", res.diagnostics);
}
