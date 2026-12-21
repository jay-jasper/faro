pub mod gen;
pub mod mutate;
pub mod prop;
pub mod smt;

use faro_check::{check_workspace_detailed, SourceFile};
use faro_diag::{Diagnostic, Span};
use faro_mir::{lower_workspace, MirFn, MirFnId};
use std::collections::BTreeSet;
use std::time::Instant;

pub use gen::{generate_args, generate_value, is_generatable_ty, Rng};
pub use mutate::{run_mutation_tests, MutantKind, MutantSummary, MutationReport};
use prop::run_property_tests_detailed;
pub use prop::{run_property_tests, Counterexample, PropertyTestResult, VerifyConfig};
pub use smt::{prove_fn_tier3, prove_workspace_tier3, z3_available, SmtFnReport, SmtStatus};

/// Overall verification status for a single target function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyStatus {
    Passed,
    Failed,
    Skipped,
}

/// Property and mutation verification summary for one function or method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnVerifyReport {
    pub fn_name: String,
    pub owner: Option<String>,
    pub module: String,
    pub status: VerifyStatus,
    pub property: PropertyTestResult,
    pub mutation: Option<MutationReport>,
    pub elapsed_ms: u64,
}

/// Aggregated verification report for a Faro workspace or single source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceVerifyReport {
    pub ok: bool,
    pub elapsed_ms: u64,
    pub diagnostics: Vec<Diagnostic>,
    pub results: Vec<FnVerifyReport>,
}

fn is_user_fn(func: &MirFn, registered_ids: &BTreeSet<usize>) -> bool {
    !func.is_closure
        && !func.is_test
        && !func.name.starts_with("__")
        && !func.name.contains("::")
        && registered_ids.contains(&func.id.0)
}

fn has_contract(func: &MirFn) -> bool {
    !func.requires.is_empty() || !func.ensures.is_empty() || !func.onfails.is_empty()
}

fn matches_symbol_filter(func: &MirFn, sym: &str) -> bool {
    let norm = sym.replace("::", ".");
    if func.name == sym || func.name == norm {
        return true;
    }
    if let Some(ref owner) = func.owner {
        let owner_norm = owner.replace("::", ".");
        if format!("{owner}.{}", func.name) == norm || format!("{owner_norm}.{}", func.name) == norm
        {
            return true;
        }
        if format!("{}.{owner}.{}", func.module_id, func.name) == norm
            || format!(
                "{}.{owner_norm}.{}",
                func.module_id.replace("::", "."),
                func.name
            ) == norm
        {
            return true;
        }
    }
    if let Some((_, inline_mod)) = func.module_id.split_once("::") {
        let mod_norm = inline_mod.replace("::", ".");
        if let Some(ref owner) = func.owner {
            let owner_norm = owner.replace("::", ".");
            if format!("{mod_norm}.{owner_norm}.{}", func.name) == norm {
                return true;
            }
        } else if format!("{mod_norm}.{}", func.name) == norm {
            return true;
        }
    }
    format!("{}.{}", func.module_id, func.name) == norm
        || format!("{}.{}", func.module_id.replace("::", "."), func.name) == norm
}

/// Checks, lowers, and runs property + mutation verification across `files`.
pub fn verify_workspace(
    files: &[SourceFile],
    symbol_filter: Option<&str>,
    config: &VerifyConfig,
) -> WorkspaceVerifyReport {
    let ws_start = Instant::now();
    let checked = check_workspace_detailed(files);
    if !checked.diagnostics.is_empty() {
        return WorkspaceVerifyReport {
            ok: false,
            elapsed_ms: ws_start.elapsed().as_millis() as u64,
            diagnostics: checked.diagnostics,
            results: Vec::new(),
        };
    }

    let program = match lower_workspace(&checked) {
        Ok(p) => p,
        Err(msg) => {
            let file = files.first().map_or("", |f| f.name.as_str());
            let diag = Diagnostic::error("E_MIR_LOWER", Span::new(file, 0, 0), msg);
            return WorkspaceVerifyReport {
                ok: false,
                elapsed_ms: ws_start.elapsed().as_millis() as u64,
                diagnostics: vec![diag],
                results: Vec::new(),
            };
        }
    };

    let registered_ids: BTreeSet<usize> = program.fn_by_key.values().map(|id| id.0).collect();
    let target_ids: Vec<MirFnId> = program
        .fns
        .iter()
        .filter(|func| {
            if !is_user_fn(func, &registered_ids) {
                return false;
            }
            match symbol_filter {
                Some(sym) => matches_symbol_filter(func, sym),
                None => has_contract(func),
            }
        })
        .map(|func| func.id)
        .collect();

    let mut results = Vec::with_capacity(target_ids.len());
    for fn_id in target_ids {
        let fn_start = Instant::now();
        let (property, witnesses, hit_unbound_cap) =
            run_property_tests_detailed(&program, fn_id, config);
        let can_mutate_via_tests =
            hit_unbound_cap && !mutate::baseline_passing_tests(&program, config).is_empty();
        let (status, mutation) = if !property.passed {
            (VerifyStatus::Failed, None)
        } else if property.skipped_reason.is_some() && !can_mutate_via_tests {
            (VerifyStatus::Skipped, None)
        } else {
            let mut_report = run_mutation_tests(&program, fn_id, &witnesses, config);
            (VerifyStatus::Passed, Some(mut_report))
        };
        let elapsed_ms = fn_start.elapsed().as_millis() as u64;
        results.push(FnVerifyReport {
            fn_name: property.fn_name.clone(),
            owner: property.owner.clone(),
            module: property.module.clone(),
            status,
            property,
            mutation,
            elapsed_ms,
        });
    }

    let ok = results.iter().all(|r| r.status != VerifyStatus::Failed);
    WorkspaceVerifyReport {
        ok,
        elapsed_ms: ws_start.elapsed().as_millis() as u64,
        diagnostics: Vec::new(),
        results,
    }
}

/// Checks, lowers, and runs Tier 3 SMT verification on matching `@verify` functions across `files`.
pub fn verify_workspace_tier3(
    files: &[SourceFile],
    symbol_filter: Option<&str>,
    timeout_ms: u64,
) -> Vec<SmtFnReport> {
    let checked = check_workspace_detailed(files);
    if !checked.diagnostics.is_empty() {
        return Vec::new();
    }
    let Ok(program) = lower_workspace(&checked) else {
        return Vec::new();
    };
    let registered_ids: BTreeSet<usize> = program.fn_by_key.values().map(|id| id.0).collect();
    program
        .fns
        .iter()
        .filter(|func| {
            func.is_verify
                && is_user_fn(func, &registered_ids)
                && symbol_filter.is_none_or(|sym| matches_symbol_filter(func, sym))
        })
        .map(|func| prove_fn_tier3(&program, func.id, timeout_ms))
        .collect()
}

/// Convenience wrapper for [`verify_workspace`] on a single named source file.
pub fn verify_single_source(
    name: &str,
    content: &str,
    symbol_filter: Option<&str>,
    config: &VerifyConfig,
) -> WorkspaceVerifyReport {
    let files = [SourceFile {
        name: name.to_string(),
        content: content.to_string(),
    }];
    verify_workspace(&files, symbol_filter, config)
}
