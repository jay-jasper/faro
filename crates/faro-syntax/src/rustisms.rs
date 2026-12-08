use faro_diag::{Diagnostic, JsonValue, PatchEdit, Span, VerifiedPatch};

pub fn rustism_ref_borrow(span: Span, is_mut: bool, is_type_pos: bool) -> Diagnostic {
    let mut diag = Diagnostic::error(
        "E_RUSTISM_REF_BORROW",
        span.clone(),
        if is_mut {
            "Faro does not use `&mut`; declare parameter `inout x: T` and pass `inout x` at call sites."
        } else {
            "Faro does not use `&`; values are borrowed read-only by default."
        },
    )
    .with_context("rust_syntax", JsonValue::Str(if is_mut { "&mut" } else { "&" }.into()));

    if !(is_mut && is_type_pos) {
        let (title, replacement) = if is_mut {
            ("Replace `&mut ` with `inout `", "inout ".to_string())
        } else {
            (
                "Remove `&` (Faro borrows read-only by default)",
                String::new(),
            )
        };
        diag = diag.with_patch(VerifiedPatch {
            title: title.into(),
            verified: false,
            blocked_by: None,
            edits: vec![PatchEdit {
                file: span.file,
                start: span.start,
                end: span.end,
                replacement,
            }],
        });
    }
    diag
}

pub fn rustism_deref(span: Span) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_DEREF",
        span.clone(),
        "Faro does not use prefix `*` dereference on borrows; use the value directly.",
    )
    .with_context("rust_syntax", JsonValue::Str("*x".into()))
    .with_patch(VerifiedPatch {
        title: "Remove prefix `*`".into(),
        verified: false,
        blocked_by: None,
        edits: vec![PatchEdit {
            file: span.file,
            start: span.start,
            end: span.end,
            replacement: String::new(),
        }],
    })
}

pub fn rustism_lifetime(span: Span, lexeme: &str) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_LIFETIME",
        span.clone(),
        format!("Faro has no lifetime annotations (`{lexeme}`); use `view struct`, `str`, or `Slice<T>`."),
    )
    .with_context("rust_syntax", JsonValue::Str(lexeme.into()))
    .with_patch(VerifiedPatch {
        title: format!("Remove lifetime `{lexeme}`"),
        verified: false,
        blocked_by: None,
        edits: vec![PatchEdit {
            file: span.file,
            start: span.start,
            end: span.end,
            replacement: String::new(),
        }],
    })
}

pub fn rustism_double_colon(span: Span) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_DOUBLE_COLON",
        span.clone(),
        "Faro uses `.` instead of `::` for module paths, associated methods, and enum variants.",
    )
    .with_context("rust_syntax", JsonValue::Str("::".into()))
    .with_patch(VerifiedPatch {
        title: "Replace `::` with `.`".into(),
        verified: false,
        blocked_by: None,
        edits: vec![PatchEdit {
            file: span.file,
            start: span.start,
            end: span.end,
            replacement: ".".into(),
        }],
    })
}

pub fn rustism_turbofish(span: Span) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_TURBOFISH",
        span.clone(),
        "Faro forbids explicit generic arguments in expressions (`::<T>`); annotate the target binding type instead.",
    )
    .with_context("rust_syntax", JsonValue::Str("::<T>".into()))
    .with_patch(VerifiedPatch {
        title: "Remove turbofish `::<...>`".into(),
        verified: false,
        blocked_by: None,
        edits: vec![PatchEdit {
            file: span.file,
            start: span.start,
            end: span.end,
            replacement: String::new(),
        }],
    })
}

pub fn rustism_brace_struct(open_brace: Span, close_brace: Span, type_name: &str) -> Diagnostic {
    let full = open_brace.merge(&close_brace);
    Diagnostic::error(
        "E_RUSTISM_BRACE_STRUCT",
        full,
        format!("Faro has no brace struct literals; construct `{type_name}` with parentheses: `{type_name}(field: value)`."),
    )
    .with_context("rust_syntax", JsonValue::Str("Foo { ... }".into()))
    .with_patch(VerifiedPatch {
        title: format!("Replace `{type_name} {{ ... }}` with `{type_name}(...)`"),
        verified: false,
        blocked_by: None,
        edits: vec![
            PatchEdit {
                file: open_brace.file.clone(),
                start: open_brace.start,
                end: open_brace.end,
                replacement: "(".into(),
            },
            PatchEdit {
                file: close_brace.file,
                start: close_brace.start,
                end: close_brace.end,
                replacement: ")".into(),
            },
        ],
    })
}

pub fn rustism_async_fn(async_span: Span) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_ASYNC_FN",
        async_span.clone(),
        "Faro has no `async` keyword; declare `uses [Async]` on the function signature instead.",
    )
    .with_context("rust_syntax", JsonValue::Str("async fn".into()))
    .with_patch(VerifiedPatch {
        title: "Remove `async` keyword".into(),
        verified: false,
        blocked_by: None,
        edits: vec![PatchEdit {
            file: async_span.file,
            start: async_span.start,
            end: async_span.end,
            replacement: String::new(),
        }],
    })
}

pub fn rustism_macro(span: Span, name: &str) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_MACRO",
        span,
        format!("Faro has no macros (`{name}!`); use regular functions like `String.fmt(...)` or `Vec.new()`."),
    )
    .with_context("rust_syntax", JsonValue::Str(format!("{name}!")))
}

pub fn rustism_as_cast(span: Span, target_type: &str) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_AS_CAST",
        span,
        format!("Faro has no `as` casts; use an explicit conversion method like `{target_type}.from_*(...)`."),
    )
    .with_context("rust_syntax", JsonValue::Str("as".into()))
}

pub fn rustism_dyn_impl_trait(span: Span, kw: &str) -> Diagnostic {
    Diagnostic::error(
        "E_RUSTISM_DYN_IMPL_TRAIT",
        span,
        format!(
            "Faro has no `{kw} Trait` types; use generic bounds `<T: Trait>`, `enum`, or `cap`."
        ),
    )
    .with_context("rust_syntax", JsonValue::Str(format!("{kw} Trait")))
}

pub fn apply_edits(source: &str, edits: &[PatchEdit]) -> Option<String> {
    if edits.is_empty() {
        return None;
    }
    let mut sorted: Vec<&PatchEdit> = edits.iter().collect();
    sorted.sort_by(|a, b| b.start.cmp(&a.start).then_with(|| b.end.cmp(&a.end)));

    let mut prev_start = source.len();
    let mut out = source.to_string();
    for edit in sorted {
        if edit.start > edit.end || edit.end > prev_start {
            return None;
        }
        if !out.is_char_boundary(edit.start) || !out.is_char_boundary(edit.end) {
            return None;
        }
        out.replace_range(edit.start..edit.end, &edit.replacement);
        prev_start = edit.start;
    }
    Some(out)
}

pub fn verify_syntax_patches(file_name: &str, source: &str, diagnostics: &mut [Diagnostic]) {
    for diag in diagnostics.iter_mut() {
        for patch in diag.verified_patches.iter_mut() {
            if patch.edits.is_empty() {
                patch.verified = false;
                patch.blocked_by = Some("Patch contains no edits".into());
                continue;
            }
            if patch.edits.iter().any(|e| e.file != file_name) {
                patch.verified = false;
                patch.blocked_by = Some("Patch edits target a different file".into());
                continue;
            }
            let Some(patched_src) = apply_edits(source, &patch.edits) else {
                patch.verified = false;
                patch.blocked_by = Some("Invalid or overlapping patch edit spans".into());
                continue;
            };
            let recheck = crate::parse_file(file_name, &patched_src);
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
    use crate::parse_file_with_verified_patches;

    #[test]
    fn verifies_double_colon_patch_as_true() {
        let src = "pub fn f() -> Vec<u8> uses [Alloc] { return Vec::new() }\n";
        let res = parse_file_with_verified_patches("t.faro", src);
        assert_eq!(res.diagnostics.len(), 1);
        assert_eq!(res.diagnostics[0].code, "E_RUSTISM_DOUBLE_COLON");
        assert!(res.diagnostics[0].verified_patches[0].verified);
        assert!(res.diagnostics[0].verified_patches[0].blocked_by.is_none());
    }

    #[test]
    fn verifies_brace_struct_patch_as_true() {
        let src = "pub fn f() -> Account { return Account { id: 1, balance: 0 } }\n";
        let res = parse_file_with_verified_patches("t.faro", src);
        assert_eq!(res.diagnostics.len(), 1);
        assert_eq!(res.diagnostics[0].code, "E_RUSTISM_BRACE_STRUCT");
        assert!(res.diagnostics[0].verified_patches[0].verified);
    }

    #[test]
    fn marks_patch_blocked_when_other_error_remains() {
        let src = "pub fn bad(x: &u64) -> u64 { return *x }\n";
        let res = parse_file_with_verified_patches("t.faro", src);
        assert_eq!(res.diagnostics.len(), 2);
        assert_eq!(res.diagnostics[0].code, "E_RUSTISM_REF_BORROW");
        assert_eq!(res.diagnostics[1].code, "E_RUSTISM_DEREF");
        // Fixing only `&` still leaves `*x`, so verified=false with blocked_by
        assert!(!res.diagnostics[0].verified_patches[0].verified);
        assert!(res.diagnostics[0].verified_patches[0]
            .blocked_by
            .as_deref()
            .is_some_and(|b| b.contains("E_RUSTISM_DEREF")));
    }

    #[test]
    fn does_not_emit_verified_patch_for_mut_borrow_in_type_position() {
        let src = "pub fn inc(x: &mut u64) { x = x + 1 }\n";
        let res = parse_file_with_verified_patches("t.faro", src);
        let ref_diags: Vec<_> = res
            .diagnostics
            .iter()
            .filter(|d| d.code == "E_RUSTISM_REF_BORROW")
            .collect();
        assert_eq!(ref_diags.len(), 1, "got: {:#?}", res.diagnostics);
        assert!(
            ref_diags[0].verified_patches.is_empty(),
            "expected no partial auto-patch for `&mut` in type position, got: {:#?}",
            ref_diags[0].verified_patches
        );
        assert!(
            !ref_diags[0].verified_patches.iter().any(|p| p.verified),
            "must not emit verified: true patch for `&mut` in type position"
        );
    }

    #[test]
    fn detects_all_remaining_rustism_codes() {
        let r_async =
            parse_file_with_verified_patches("a.faro", "pub async fn f() -> u64 { return 1 }\n");
        assert_eq!(r_async.diagnostics[0].code, "E_RUSTISM_ASYNC_FN");
        assert!(r_async.diagnostics[0].verified_patches[0].verified);

        let r_turbo = parse_file_with_verified_patches(
            "b.faro",
            "pub fn f() -> Vec<u8> { return Vec::<u8>::new() }\n",
        );
        let codes: Vec<_> = r_turbo
            .diagnostics
            .iter()
            .map(|d| d.code.as_str())
            .collect();
        assert!(codes.contains(&"E_RUSTISM_TURBOFISH"), "{codes:?}");
        assert!(codes.contains(&"E_RUSTISM_DOUBLE_COLON"), "{codes:?}");

        let r_life = parse_file_with_verified_patches(
            "c.faro",
            "pub fn f<'a>(x: &'a u8) -> u8 { return x }\n",
        );
        assert!(r_life
            .diagnostics
            .iter()
            .any(|d| d.code == "E_RUSTISM_LIFETIME"));

        let r_macro =
            parse_file_with_verified_patches("d.faro", "pub fn f() { println!(\"hi\") }\n");
        assert_eq!(r_macro.diagnostics[0].code, "E_RUSTISM_MACRO");

        let r_cast = parse_file_with_verified_patches(
            "e.faro",
            "pub fn f(x: u32) -> u64 { return x as u64 }\n",
        );
        assert_eq!(r_cast.diagnostics[0].code, "E_RUSTISM_AS_CAST");

        let r_dyn = parse_file_with_verified_patches("f.faro", "pub fn f(x: dyn Display) {}\n");
        assert_eq!(r_dyn.diagnostics[0].code, "E_RUSTISM_DYN_IMPL_TRAIT");
    }

    #[test]
    fn apply_edits_handles_valid_and_invalid_spans() {
        let src = "let x = Foo { a: 1 }";
        let open = src.find('{').unwrap();
        let close = src.find('}').unwrap();
        let valid = apply_edits(
            src,
            &[
                PatchEdit {
                    file: "t.faro".into(),
                    start: open,
                    end: open + 1,
                    replacement: "(".into(),
                },
                PatchEdit {
                    file: "t.faro".into(),
                    start: close,
                    end: close + 1,
                    replacement: ")".into(),
                },
            ],
        );
        assert_eq!(valid.as_deref(), Some("let x = Foo ( a: 1 )"));

        // Empty edits list
        assert_eq!(apply_edits(src, &[]), None);

        // Overlapping edits
        assert_eq!(
            apply_edits(
                src,
                &[
                    PatchEdit {
                        file: "t.faro".into(),
                        start: 0,
                        end: 5,
                        replacement: "a".into(),
                    },
                    PatchEdit {
                        file: "t.faro".into(),
                        start: 4,
                        end: 7,
                        replacement: "b".into(),
                    },
                ],
            ),
            None
        );

        // Out-of-bounds span
        assert_eq!(
            apply_edits(
                src,
                &[PatchEdit {
                    file: "t.faro".into(),
                    start: 0,
                    end: src.len() + 1,
                    replacement: "x".into(),
                }],
            ),
            None
        );

        // Reversed span (start > end)
        assert_eq!(
            apply_edits(
                src,
                &[PatchEdit {
                    file: "t.faro".into(),
                    start: 5,
                    end: 2,
                    replacement: "x".into(),
                }],
            ),
            None
        );

        // Non-UTF-8-boundary span ("é" is 2 bytes: indices 0..2)
        let utf8_src = "é = 1";
        assert_eq!(
            apply_edits(
                utf8_src,
                &[PatchEdit {
                    file: "t.faro".into(),
                    start: 1,
                    end: 2,
                    replacement: "e".into(),
                }],
            ),
            None
        );
    }

    #[test]
    fn verify_syntax_patches_handles_invalid_spans_and_foreign_file_edits() {
        let src = "pub fn f() -> u64 { return 1 }\n";
        let mut diags = vec![
            Diagnostic::error("E_TEST", Span::new("t.faro", 0, 3), "test").with_patch(
                VerifiedPatch {
                    title: "Overlapping".into(),
                    verified: true,
                    blocked_by: None,
                    edits: vec![
                        PatchEdit {
                            file: "t.faro".into(),
                            start: 0,
                            end: 4,
                            replacement: "fn".into(),
                        },
                        PatchEdit {
                            file: "t.faro".into(),
                            start: 2,
                            end: 6,
                            replacement: "fn".into(),
                        },
                    ],
                },
            ),
            Diagnostic::error("E_TEST", Span::new("t.faro", 0, 3), "test").with_patch(
                VerifiedPatch {
                    title: "Wrong file".into(),
                    verified: true,
                    blocked_by: None,
                    edits: vec![PatchEdit {
                        file: "other.faro".into(),
                        start: 0,
                        end: 3,
                        replacement: "fn".into(),
                    }],
                },
            ),
            Diagnostic::error("E_TEST", Span::new("t.faro", 0, 3), "test").with_patch(
                VerifiedPatch {
                    title: "Empty edits".into(),
                    verified: true,
                    blocked_by: None,
                    edits: vec![],
                },
            ),
        ];

        verify_syntax_patches("t.faro", src, &mut diags);

        assert!(!diags[0].verified_patches[0].verified);
        assert_eq!(
            diags[0].verified_patches[0].blocked_by.as_deref(),
            Some("Invalid or overlapping patch edit spans")
        );
        assert!(!diags[1].verified_patches[0].verified);
        assert!(diags[1].verified_patches[0].blocked_by.is_some());
        assert_eq!(
            diags[1].verified_patches[0].blocked_by.as_deref(),
            Some("Patch edits target a different file")
        );
        assert!(!diags[2].verified_patches[0].verified);
        assert!(diags[2].verified_patches[0].blocked_by.is_some());
        assert_eq!(
            diags[2].verified_patches[0].blocked_by.as_deref(),
            Some("Patch contains no edits")
        );
    }
}
