//! Deterministic, collision-free C11 identifier and symbol mangling.

use faro_mir::{MirFnId, MirProgram};

/// ISO C11 keywords plus standard C11 macro/typedef names that clash in generated C11 code.
const C11_RESERVED_WORDS: &[&str] = &[
    // ISO C11 keywords (6.4.1)
    "auto",
    "break",
    "case",
    "char",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extern",
    "float",
    "for",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "register",
    "restrict",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "struct",
    "switch",
    "typedef",
    "union",
    "unsigned",
    "void",
    "volatile",
    "while",
    "_Alignas",
    "_Alignof",
    "_Atomic",
    "_Bool",
    "_Complex",
    "_Generic",
    "_Imaginary",
    "_Noreturn",
    "_Static_assert",
    "_Thread_local",
    // Standard C11 macro / typedef names from <stdbool.h>, <stddef.h>, <stdint.h>
    "bool",
    "true",
    "false",
    "NULL",
    "size_t",
    "ssize_t",
    "int8_t",
    "int16_t",
    "int32_t",
    "int64_t",
    "uint8_t",
    "uint16_t",
    "uint32_t",
    "uint64_t",
    "intptr_t",
    "uintptr_t",
    "ptrdiff_t",
    "max_align_t",
    "wchar_t",
    "offsetof",
    "intmax_t",
    "uintmax_t",
    "memory_order",
    "atomic_flag",
    "atomic_bool",
];

/// Returns `true` if `ident` is an ISO C11 keyword or reserved standard C11 macro/typedef name.
pub fn is_c11_keyword(ident: &str) -> bool {
    C11_RESERVED_WORDS.contains(&ident)
}

/// Returns `true` if `s` is a valid C11 identifier safe at file scope (no leading `_`, no keywords).
fn is_valid_c11_file_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return false;
    }
    if !bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
    {
        return false;
    }
    !is_c11_keyword(s)
}

/// Returns `true` if `s` is a valid C11 struct/union member identifier (avoids `_`+uppercase, `__`, keywords).
fn is_valid_c11_member_ident(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    if !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return false;
    }
    if bytes[0] == b'_'
        && bytes
            .get(1)
            .is_some_and(|b| *b == b'_' || b.is_ascii_uppercase())
    {
        return false;
    }
    if !bytes[1..]
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
    {
        return false;
    }
    !is_c11_keyword(s)
}

/// Prefix-free, injective byte encoder using `_` escape tags from `{u, d, c, m, l, g, v, p, a, b, s, x}`.
///
/// Notice that `e`, `i`, `k`, and `n` are intentionally NOT escape tags, so synthetic prefixes
/// `faro_empty`, `faro_i`, `faro_kw_`, and `faro_n_` can never collide with any encoded input.
fn encode_unambiguous(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    for byte in raw.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => out.push(byte as char),
            b'_' => out.push_str("_u"),
            b'.' => out.push_str("_d"),
            b':' => out.push_str("_c"),
            b'-' => out.push_str("_m"),
            b'<' => out.push_str("_l"),
            b'>' => out.push_str("_g"),
            b',' => out.push_str("_v"),
            b'#' => out.push_str("_p"),
            b'(' => out.push_str("_a"),
            b')' => out.push_str("_b"),
            b' ' => out.push_str("_s"),
            other => {
                use std::fmt::Write as _;
                let _ = write!(out, "_x{other:02x}");
            }
        }
    }
    out
}

/// Produces a valid, deterministic, collision-free C11 identifier for `raw`.
///
/// Avoids all C11 keywords, standard C11 type/macro clashes, leading digits, leading `_`
/// (which C11 reserves at file scope), leading `_` + uppercase, and `__`.
pub fn mangle_ident(raw: &str) -> String {
    if raw.is_empty() {
        return "faro_empty".to_string();
    }
    let encoded = encode_unambiguous(raw);
    if encoded.starts_with('_') {
        format!("faro_i{encoded}")
    } else if encoded.as_bytes()[0].is_ascii_digit() {
        format!("faro_n_{encoded}")
    } else if is_c11_keyword(&encoded) {
        format!("faro_kw_{encoded}")
    } else {
        encoded
    }
}

/// Produces a deterministic, collision-free C11 function identifier for `fn_id` in `program`.
pub fn mangle_fn_name(program: &MirProgram, fn_id: MirFnId) -> String {
    let Some(func) = program.get_fn(fn_id) else {
        return format!("faro_fn_unknown_id{}", fn_id.0);
    };

    let mut out = String::from("faro_fn_");
    out.push_str(&mangle_ident(&func.module_id));
    if let Some(tr) = &func.impl_trait {
        out.push('_');
        out.push_str(&mangle_ident(tr));
    }
    if let Some(owner) = &func.owner {
        out.push('_');
        out.push_str(&mangle_ident(owner));
    }
    out.push('_');
    out.push_str(&mangle_ident(&func.name));
    out.push_str("_id");
    out.push_str(&fn_id.0.to_string());
    out
}

/// Produces a deterministic C11 type identifier `FaroT_<...>`.
pub fn mangle_type_name(name: &str) -> String {
    format!("FaroT_{}", mangle_ident(name))
}

/// Preserves clean C11 identifiers for `@repr(C)` / C ABI exports when valid and non-keyword,
/// otherwise escapes cleanly.
pub fn mangle_c_export_name(name: &str) -> String {
    if is_valid_c11_file_ident(name) {
        name.to_string()
    } else {
        mangle_ident(name)
    }
}

/// Preserves exact C11 struct/union field names when valid and non-keyword (including `_reserved`),
/// otherwise escapes cleanly.
pub fn mangle_field_name(name: &str) -> String {
    if is_valid_c11_member_ident(name) {
        name.to_string()
    } else {
        mangle_ident(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_diag::Span;
    use faro_mir::MirFn;
    use faro_types::ty::{PrimTy, Ty};
    use std::collections::HashSet;

    #[test]
    fn recognizes_all_c11_keywords_and_std_names() {
        let keywords = [
            "auto",
            "break",
            "case",
            "char",
            "const",
            "continue",
            "default",
            "do",
            "double",
            "else",
            "enum",
            "extern",
            "float",
            "for",
            "goto",
            "if",
            "inline",
            "int",
            "long",
            "register",
            "restrict",
            "return",
            "short",
            "signed",
            "sizeof",
            "static",
            "struct",
            "switch",
            "typedef",
            "union",
            "unsigned",
            "void",
            "volatile",
            "while",
            "_Alignas",
            "_Alignof",
            "_Atomic",
            "_Bool",
            "_Complex",
            "_Generic",
            "_Imaginary",
            "_Noreturn",
            "_Static_assert",
            "_Thread_local",
            "bool",
            "true",
            "false",
            "NULL",
            "size_t",
            "ssize_t",
            "int8_t",
            "int16_t",
            "int32_t",
            "int64_t",
            "uint8_t",
            "uint16_t",
            "uint32_t",
            "uint64_t",
            "intptr_t",
            "uintptr_t",
            "ptrdiff_t",
            "max_align_t",
            "wchar_t",
            "offsetof",
            "intmax_t",
            "uintmax_t",
            "memory_order",
            "atomic_flag",
            "atomic_bool",
        ];
        for kw in keywords {
            assert!(is_c11_keyword(kw), "expected keyword: {kw}");
            let mangled = mangle_ident(kw);
            assert!(
                !is_c11_keyword(&mangled),
                "mangled keyword collided: {mangled}"
            );
            assert!(
                is_valid_c11_file_ident(&mangled),
                "invalid C ident: {mangled}"
            );
        }

        assert!(!is_c11_keyword("Header"));
        assert!(!is_c11_keyword("magic"));
        assert!(!is_c11_keyword("len"));
    }

    #[test]
    fn mangle_ident_is_injective_and_valid_c11() {
        let samples = [
            "",
            "a",
            "a_b",
            "a::b",
            "a.b",
            "a-b",
            "a_ub",
            "a_c_cb",
            "Option<String>",
            "Option<i64>",
            "int",
            "faro_kw_int",
            "faro,w:ase",
            "case",
            "faro_empty",
            "0abc",
            "faro_n_0abc",
            "_Foo",
            "__bar",
            "_unused",
            "faro_i_uFoo",
            "foo#0",
            "hello world!",
            "café",
        ];

        let mut seen = HashSet::new();
        for s in samples {
            let m = mangle_ident(s);
            assert!(is_valid_c11_file_ident(&m), "invalid ident `{m}` for `{s}`");
            assert!(!m.contains("__"), "double underscore in `{m}` for `{s}`");
            assert!(
                seen.insert(m.clone()),
                "collision on `{m}` for sample `{s}`"
            );
            // Determinism check
            assert_eq!(m, mangle_ident(s));
        }
    }

    #[test]
    fn mangle_fn_name_disambiguates_modules_methods_traits_closures_and_contracts() {
        let sp = Span::new("mod.faro", 0, 1);
        let mut prog = MirProgram::new();

        let f_a = prog.alloc_fn(MirFn::new(
            "helper",
            "a.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        ));
        let f_b = prog.alloc_fn(MirFn::new(
            "helper",
            "b.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        ));

        let mut f_meth = MirFn::new("len", "a.faro", Ty::Prim(PrimTy::Usize), sp.clone());
        f_meth.owner = Some("Buf".into());
        let id_meth = prog.alloc_fn(f_meth);

        let mut f_trait = MirFn::new("len", "a.faro", Ty::Prim(PrimTy::Usize), sp.clone());
        f_trait.owner = Some("Buf".into());
        f_trait.impl_trait = Some("Sized".into());
        let id_trait = prog.alloc_fn(f_trait);

        let mut f_cl0 = MirFn::new(
            "helper::__closure#0",
            "a.faro",
            Ty::Prim(PrimTy::I64),
            sp.clone(),
        );
        f_cl0.is_closure = true;
        let id_cl0 = prog.alloc_fn(f_cl0);

        let mut f_cl1 = MirFn::new(
            "helper::__closure#0",
            "a.faro",
            Ty::Prim(PrimTy::I64),
            sp.clone(),
        );
        f_cl1.is_closure = true;
        let id_cl1 = prog.alloc_fn(f_cl1);

        let f_contract = prog.alloc_fn(MirFn::new(
            "helper::__require#0",
            "a.faro",
            Ty::Prim(PrimTy::Bool),
            sp,
        ));

        let names: Vec<String> = [f_a, f_b, id_meth, id_trait, id_cl0, id_cl1, f_contract]
            .into_iter()
            .map(|id| mangle_fn_name(&prog, id))
            .collect();

        let unique: HashSet<&String> = names.iter().collect();
        assert_eq!(
            unique.len(),
            names.len(),
            "collision in fn names: {names:?}"
        );
        for n in &names {
            assert!(is_valid_c11_file_ident(n), "invalid C fn name: {n}");
        }
    }

    #[test]
    fn type_export_and_field_mangling_preserve_valid_c_names() {
        assert_eq!(mangle_type_name("Account"), "FaroT_Account");
        assert_eq!(mangle_type_name("int"), "FaroT_faro_kw_int");

        assert_eq!(mangle_c_export_name("Header"), "Header");
        assert_eq!(mangle_c_export_name("my_header"), "my_header");
        assert_eq!(mangle_c_export_name("struct"), "faro_kw_struct");
        assert_eq!(mangle_c_export_name("_Hidden"), "faro_i_uHidden");

        assert_eq!(mangle_field_name("magic"), "magic");
        assert_eq!(mangle_field_name("_reserved"), "_reserved");
        assert_eq!(mangle_field_name("default"), "faro_kw_default");
        assert_eq!(mangle_field_name("_Upper"), "faro_i_uUpper");
        assert_eq!(mangle_field_name("__dbl"), "faro_i_u_udbl");
    }
}
