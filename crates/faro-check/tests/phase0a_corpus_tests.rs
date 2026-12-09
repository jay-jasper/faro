use faro_check::check_single_source;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

const PHASE0A_FILES: [&str; 15] = [
    "p01_kv_lexer.faro",
    "p02_csv_row_splitter.faro",
    "p03_http_header_parser.faro",
    "p04_ini_section_scanner.faro",
    "p05_json_token_cursor.faro",
    "g01_directed_weighted_graph.faro",
    "g02_parent_child_tree.faro",
    "g03_doubly_linked_store_list.faro",
    "g04_dag_dependency_resolver.faro",
    "g05_entity_scene_graph.faro",
    "u01_login_form.faro",
    "u02_signup_wizard.faro",
    "u03_todo_filter_panel.faro",
    "u04_settings_editor.faro",
    "u05_cart_checkout_form.faro",
];

#[test]
fn all_phase0a_faro_references_exist_and_check_cleanly_under_50ms() {
    let dir = repo_root().join("bench/phase0a/references/faro");
    for file in PHASE0A_FILES {
        let path = dir.join(file);
        let src = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
        let start = Instant::now();
        let res = check_single_source(file, &src);
        let elapsed = start.elapsed();
        assert!(
            res.diagnostics.is_empty(),
            "check_single_source failed on {file}: {:#?}",
            res.diagnostics
        );
        assert!(
            elapsed.as_millis() < 50,
            "{file} took {}ms (limit < 50ms)",
            elapsed.as_millis()
        );
    }
}
