use faro_diag::{Diagnostic, JsonValue, PatchEdit, Span, VerifiedPatch};

pub fn rustism_ref_borrow(span: Span, is_mut: bool, is_type_pos: bool) -> Diagnostic {
    let title = if is_mut {
        if is_type_pos {
            "Remove `&mut` from type and put `inout` before parameter name"
        } else {
            "Replace `&mut ` with `inout `"
        }
    } else {
        "Remove `&` (Faro borrows read-only by default)"
    };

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

    let replacement = if is_mut && !is_type_pos {
        "inout ".to_string()
    } else {
        String::new()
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
        format!("Faro has no `{kw} Trait` types; use generic bounds `<T: Trait>`, `enum`, or `cap`."),
    )
    .with_context("rust_syntax", JsonValue::Str(format!("{kw} Trait")))
}
