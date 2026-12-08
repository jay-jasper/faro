use faro_syntax::parse_file;
use faro_types::check_single_file;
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
fn self_contained_spec_examples_typecheck_with_zero_diagnostics() {
    let dir = repo_root().join("spec/examples/valid");
    let self_contained = [
        "01_ledger_contract.faro",
        "02_view_lexer.faro",
        "05_systems_static_ffi.faro",
        "06_kernel_uart.faro",
        "08_ui_counter_view.faro",
        "09_verify_find.faro",
    ];
    for file in self_contained {
        let path = dir.join(file);
        let src = fs::read_to_string(&path).unwrap();
        let parsed = parse_file(file, &src);
        assert!(
            parsed.diagnostics.is_empty(),
            "syntax errors in {file}: {:#?}",
            parsed.diagnostics
        );
        let checked = check_single_file(file, &parsed.file);
        assert!(
            checked.diagnostics.is_empty(),
            "type errors in {file}: {:#?}",
            checked.diagnostics
        );
    }
}

#[test]
fn store_handle_graph_program_typechecks_cleanly() {
    let src = r#"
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
    let parsed = parse_file("graph.faro", src);
    assert!(parsed.diagnostics.is_empty(), "{:#?}", parsed.diagnostics);
    let checked = check_single_file("graph.faro", &parsed.file);
    assert!(checked.diagnostics.is_empty(), "{:#?}", checked.diagnostics);
}
