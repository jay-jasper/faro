pub mod errors;
pub mod extract;
pub mod model;
pub mod render;

pub use model::*;

impl AuditReport {
    /// Render this report in the human-readable §3.6 text layout without function bodies.
    pub fn to_text(&self, show_private: bool) -> String {
        render::render_text(self, show_private)
    }

    /// Render this report as deterministic, strictly valid JSON.
    pub fn to_json(&self) -> String {
        render::render_json(self)
    }
}

use faro_check::{check_workspace_detailed, patches::verify_workspace_patches, SourceFile};
use std::time::Instant;

/// Run the frontend check pipeline and produce an [`AuditReport`] for the workspace.
pub fn audit_workspace(files: &[SourceFile]) -> AuditReport {
    let start = Instant::now();
    let mut checked = check_workspace_detailed(files);
    if !checked.diagnostics.is_empty() {
        verify_workspace_patches(files, &mut checked.diagnostics);
    }
    let elapsed_ms = start.elapsed().as_millis() as u64;
    extract::extract_audit(&checked, elapsed_ms)
}

/// Convenience wrapper around [`audit_workspace`] for a single source file.
pub fn audit_single_source(name: &str, content: &str) -> AuditReport {
    audit_workspace(&[SourceFile {
        name: name.to_string(),
        content: content.to_string(),
    }])
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_check::check_workspace;

    #[test]
    fn verification_status_defaults_to_not_enabled() {
        let status = VerificationStatus::default();
        assert_eq!(status.tier2_passed, None);
        assert_eq!(status.kill_rate_pct, None);
        assert_eq!(status.tier3_status, "not_enabled");
    }

    #[test]
    fn check_workspace_detailed_populates_all_artifacts_on_valid_code() {
        let files = vec![SourceFile {
            name: "ledger.faro".into(),
            content: r#"
pub enum LedgerErr { Frozen }

pub struct Account {
    pub balance: u64,
}

fn check_active(acc: Account) -> () ! LedgerErr {
    if acc.balance == 0 {
        fail LedgerErr.Frozen
    }
}

pub fn ping(acc: Account) -> u64 ! LedgerErr uses [Clock] {
    check_active(acc)?
    return Clock.now()
}
"#
            .into(),
        }];

        let detailed = check_workspace_detailed(&files);
        assert!(
            detailed.diagnostics.is_empty(),
            "unexpected diagnostics: {:?}",
            detailed.diagnostics
        );
        assert_eq!(detailed.files.len(), 1);
        assert_eq!(detailed.parsed.len(), 1);
        assert!(detailed.typed.is_some());
        assert!(detailed.cap_analysis.is_some());
        assert!(detailed
            .inferred_private_uses
            .contains_key(&("ledger.faro".into(), "check_active".into())));

        let plain = check_workspace(&files);
        assert_eq!(plain.diagnostics, detailed.diagnostics);
        assert_eq!(plain.inferred_private_uses, detailed.inferred_private_uses);
    }

    #[test]
    fn check_workspace_detailed_handles_parse_type_and_cap_errors() {
        let parse_err = check_workspace_detailed(&[SourceFile {
            name: "bad_syntax.faro".into(),
            content: "pub fn broken( {".into(),
        }]);
        assert!(!parse_err.diagnostics.is_empty());
        assert!(parse_err.typed.is_none());
        assert!(parse_err.cap_analysis.is_none());
        assert!(parse_err.inferred_private_uses.is_empty());

        let type_err = check_workspace_detailed(&[SourceFile {
            name: "bad_type.faro".into(),
            content: "pub fn f() -> u64 { return true }\n".into(),
        }]);
        assert!(!type_err.diagnostics.is_empty());
        assert!(type_err.typed.is_some());
        assert!(type_err.cap_analysis.is_none());
        assert!(type_err.inferred_private_uses.is_empty());

        let cap_err = check_workspace_detailed(&[SourceFile {
            name: "bad_cap.faro".into(),
            content: "pub fn f() -> u64 { return Clock.now() }\n".into(),
        }]);
        assert!(!cap_err.diagnostics.is_empty());
        assert!(cap_err.typed.is_some());
        assert!(cap_err.cap_analysis.is_some());

        let audit =
            audit_single_source("bad_cap.faro", "pub fn f() -> u64 { return Clock.now() }\n");
        assert!(!audit.ok);
        assert!(audit.modules.is_empty());
        assert_eq!(audit.diagnostics.len(), cap_err.diagnostics.len());
        assert_eq!(audit.diagnostics[0].code, cap_err.diagnostics[0].code);
        assert!(audit.diagnostics[0].verified_patches[0].verified);
        assert_eq!(
            audit.diagnostics,
            faro_check::check_single_source(
                "bad_cap.faro",
                "pub fn f() -> u64 { return Clock.now() }\n"
            )
            .diagnostics
        );
    }
}
