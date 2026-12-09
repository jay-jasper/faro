pub mod caps;
pub mod exclusivity;
pub mod linearity;
pub mod ownership;
pub mod patches;
pub mod views;

use faro_diag::Diagnostic;
use faro_syntax::{ast, parse_file};
use faro_types::{check_files, CheckUnit};
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    pub name: String,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct WorkspaceCheckResult {
    pub diagnostics: Vec<Diagnostic>,
    pub inferred_private_uses: HashMap<(String, String), BTreeSet<String>>,
}

#[derive(Debug, Clone)]
pub struct CheckedWorkspace {
    pub files: Vec<SourceFile>,
    pub parsed: Vec<(String, ast::File)>,
    pub typed: Option<faro_types::TypeCheckOutput>,
    pub cap_analysis: Option<caps::CapAnalysis>,
    pub diagnostics: Vec<Diagnostic>,
    pub inferred_private_uses: HashMap<(String, String), BTreeSet<String>>,
}

/// Run parsing, type checking, and all five static analysis passes without patch verification.
pub fn check_workspace_detailed(files: &[SourceFile]) -> CheckedWorkspace {
    let mut diagnostics = Vec::new();
    let mut parsed: Vec<(String, ast::File)> = Vec::with_capacity(files.len());
    for sf in files {
        let res = parse_file(&sf.name, &sf.content);
        diagnostics.extend(res.diagnostics);
        parsed.push((sf.name.clone(), res.file));
    }

    if !diagnostics.is_empty() {
        return CheckedWorkspace {
            files: files.to_vec(),
            parsed,
            typed: None,
            cap_analysis: None,
            diagnostics,
            inferred_private_uses: HashMap::new(),
        };
    }

    let type_units: Vec<CheckUnit<'_>> = parsed
        .iter()
        .map(|(name, file)| CheckUnit {
            module_id: name.as_str(),
            file,
        })
        .collect();
    let typed = check_files(&type_units);
    if !typed.diagnostics.is_empty() {
        let diagnostics = typed.diagnostics.clone();
        return CheckedWorkspace {
            files: files.to_vec(),
            parsed,
            typed: Some(typed),
            cap_analysis: None,
            diagnostics,
            inferred_private_uses: HashMap::new(),
        };
    }

    let check_units: Vec<(&str, &ast::File)> = parsed
        .iter()
        .map(|(name, file)| (name.as_str(), file))
        .collect();

    let cap_analysis = caps::analyze_capabilities(&check_units, &typed);
    diagnostics.extend(cap_analysis.diagnostics.clone());
    diagnostics.extend(ownership::check_ownership(
        &check_units,
        &typed,
        &cap_analysis,
    ));
    diagnostics.extend(exclusivity::check_exclusivity(&check_units, &typed));
    diagnostics.extend(views::check_views(&check_units, &typed));
    diagnostics.extend(linearity::check_linearity(
        &check_units,
        &typed,
        &cap_analysis,
    ));

    let inferred_private_uses = cap_analysis.inferred_private_uses.clone();

    CheckedWorkspace {
        files: files.to_vec(),
        parsed,
        typed: Some(typed),
        cap_analysis: Some(cap_analysis),
        diagnostics,
        inferred_private_uses,
    }
}

pub(crate) fn check_workspace_no_patch_verify(files: &[SourceFile]) -> WorkspaceCheckResult {
    let checked = check_workspace_detailed(files);
    WorkspaceCheckResult {
        diagnostics: checked.diagnostics,
        inferred_private_uses: checked.inferred_private_uses,
    }
}

pub fn check_workspace(files: &[SourceFile]) -> WorkspaceCheckResult {
    let mut result = check_workspace_no_patch_verify(files);
    if !result.diagnostics.is_empty() {
        patches::verify_workspace_patches(files, &mut result.diagnostics);
    }
    result
}

pub fn check_single_source(name: &str, content: &str) -> WorkspaceCheckResult {
    check_workspace(&[SourceFile {
        name: name.to_string(),
        content: content.to_string(),
    }])
}
