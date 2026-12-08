use crate::SourceFile;
use faro_diag::Diagnostic;
use faro_syntax::rustisms::apply_edits;

/// Re-run the full workspace pipeline (without recursive patch verification) to mark each
/// candidate patch `verified: true` iff the entire workspace produces 0 diagnostics, or
/// `verified: false` with `blocked_by: Some(...)` citing the first remaining error.
pub fn verify_workspace_patches(files: &[SourceFile], diagnostics: &mut [Diagnostic]) {
    for diag in diagnostics.iter_mut() {
        for patch in diag.verified_patches.iter_mut() {
            if patch.edits.is_empty() {
                patch.verified = false;
                patch.blocked_by = Some("Patch contains no edits".into());
                continue;
            }
            if patch
                .edits
                .iter()
                .any(|e| !files.iter().any(|f| f.name == e.file))
            {
                patch.verified = false;
                patch.blocked_by = Some("Patch edits target a file not in workspace".into());
                continue;
            }

            let mut patched_files: Vec<SourceFile> = files.to_vec();
            let mut valid = true;
            for sf in patched_files.iter_mut() {
                let file_edits: Vec<_> = patch
                    .edits
                    .iter()
                    .filter(|e| e.file == sf.name)
                    .cloned()
                    .collect();
                if file_edits.is_empty() {
                    continue;
                }
                match apply_edits(&sf.content, &file_edits) {
                    Some(new_src) => sf.content = new_src,
                    None => {
                        valid = false;
                        patch.verified = false;
                        patch.blocked_by = Some("Invalid or overlapping patch edit spans".into());
                        break;
                    }
                }
            }
            if !valid {
                continue;
            }

            let recheck = crate::check_workspace_no_patch_verify(&patched_files);
            if recheck.diagnostics.is_empty() {
                patch.verified = true;
                patch.blocked_by = None;
            } else {
                let first = &recheck.diagnostics[0];
                patch.verified = false;
                patch.blocked_by = Some(format!(
                    "{} at {}:{}: {}",
                    first.code, first.span.file, first.span.start, first.message
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_diag::{PatchEdit, Span, VerifiedPatch};

    #[test]
    fn verify_workspace_patches_rejects_empty_foreign_and_invalid_edits() {
        let files = vec![SourceFile {
            name: "a.faro".into(),
            content: "pub fn f() -> u64 { return 1 }\n".into(),
        }];
        let mut diags = vec![
            Diagnostic::error("E_TEST", Span::new("a.faro", 0, 3), "empty").with_patch(
                VerifiedPatch {
                    title: "Empty".into(),
                    verified: true,
                    blocked_by: None,
                    edits: vec![],
                },
            ),
            Diagnostic::error("E_TEST", Span::new("a.faro", 0, 3), "foreign").with_patch(
                VerifiedPatch {
                    title: "Foreign".into(),
                    verified: true,
                    blocked_by: None,
                    edits: vec![PatchEdit {
                        file: "missing.faro".into(),
                        start: 0,
                        end: 3,
                        replacement: "fn".into(),
                    }],
                },
            ),
            Diagnostic::error("E_TEST", Span::new("a.faro", 0, 3), "mixed foreign").with_patch(
                VerifiedPatch {
                    title: "Mixed foreign".into(),
                    verified: true,
                    blocked_by: None,
                    edits: vec![
                        PatchEdit {
                            file: "a.faro".into(),
                            start: 0,
                            end: 3,
                            replacement: "pub".into(),
                        },
                        PatchEdit {
                            file: "missing.faro".into(),
                            start: 0,
                            end: 1,
                            replacement: "x".into(),
                        },
                    ],
                },
            ),
            Diagnostic::error("E_TEST", Span::new("a.faro", 0, 3), "overlap").with_patch(
                VerifiedPatch {
                    title: "Overlap".into(),
                    verified: true,
                    blocked_by: None,
                    edits: vec![
                        PatchEdit {
                            file: "a.faro".into(),
                            start: 0,
                            end: 4,
                            replacement: "pub".into(),
                        },
                        PatchEdit {
                            file: "a.faro".into(),
                            start: 2,
                            end: 6,
                            replacement: "fn".into(),
                        },
                    ],
                },
            ),
        ];

        verify_workspace_patches(&files, &mut diags);

        assert!(!diags[0].verified_patches[0].verified);
        assert_eq!(
            diags[0].verified_patches[0].blocked_by.as_deref(),
            Some("Patch contains no edits")
        );

        assert!(!diags[1].verified_patches[0].verified);
        assert_eq!(
            diags[1].verified_patches[0].blocked_by.as_deref(),
            Some("Patch edits target a file not in workspace")
        );

        assert!(!diags[2].verified_patches[0].verified);
        assert_eq!(
            diags[2].verified_patches[0].blocked_by.as_deref(),
            Some("Patch edits target a file not in workspace")
        );

        assert!(!diags[3].verified_patches[0].verified);
        assert_eq!(
            diags[3].verified_patches[0].blocked_by.as_deref(),
            Some("Invalid or overlapping patch edit spans")
        );
    }

    #[test]
    fn verify_workspace_patches_applies_multi_file_edits() {
        let a_src = "pub fn helper(inout x: u64) { x = x + 1 }\n";
        let b_src = "pub fn caller() {\n    let mut n: u64 = 0\n    helper(n)\n}\n";
        let files = vec![
            SourceFile {
                name: "a.faro".into(),
                content: a_src.into(),
            },
            SourceFile {
                name: "b.faro".into(),
                content: b_src.into(),
            },
        ];

        // Multi-file patch: add `inout ` at call site in b.faro and tweak a.faro helper body
        let call_arg_pos = b_src.find("helper(n)").unwrap() + "helper(".len();
        let helper_one_pos = a_src.find("1").unwrap();
        let mut diags = vec![Diagnostic::error(
            "E_TEST",
            Span::new("b.faro", call_arg_pos, call_arg_pos + 1),
            "multi-file fix",
        )
        .with_patch(VerifiedPatch {
            title: "Fix across both files".into(),
            verified: false,
            blocked_by: None,
            edits: vec![
                PatchEdit {
                    file: "a.faro".into(),
                    start: helper_one_pos,
                    end: helper_one_pos + 1,
                    replacement: "2".into(),
                },
                PatchEdit {
                    file: "b.faro".into(),
                    start: call_arg_pos,
                    end: call_arg_pos,
                    replacement: "inout ".into(),
                },
            ],
        })];

        verify_workspace_patches(&files, &mut diags);

        assert!(diags[0].verified_patches[0].verified);
        assert!(diags[0].verified_patches[0].blocked_by.is_none());
    }
}
