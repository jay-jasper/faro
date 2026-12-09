use crate::json::Json;
use faro_syntax::ast::{ParamMode, StructMod};
use faro_types::symbols::{FnInfo, SymbolTable};
use faro_types::ty::{PrimTy, Ty, TypeProperties, ValueForm};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

const PHASE0A_PRELUDE: &str = include_str!("../../../spec/std/phase0a_prelude.faro");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StdSymbolDoc {
    pub symbol: String,
    pub kind: String,
    pub signature: String,
    pub value_form: Option<String>,
    pub sendable: Option<bool>,
    pub uses: Vec<String>,
    pub notes: String,
}

impl StdSymbolDoc {
    pub fn to_json(&self) -> Json {
        Json::obj([
            ("symbol", Json::Str(self.symbol.clone())),
            ("kind", Json::Str(self.kind.clone())),
            ("signature", Json::Str(self.signature.clone())),
            (
                "value_form",
                match &self.value_form {
                    Some(vf) => Json::Str(vf.clone()),
                    None => Json::Null,
                },
            ),
            (
                "sendable",
                match self.sendable {
                    Some(s) => Json::Bool(s),
                    None => Json::Null,
                },
            ),
            (
                "uses",
                Json::Array(self.uses.iter().cloned().map(Json::Str).collect()),
            ),
            ("notes", Json::Str(self.notes.clone())),
        ])
    }
}

static STD_INDEX: OnceLock<Vec<StdSymbolDoc>> = OnceLock::new();

fn value_form_str(form: ValueForm) -> &'static str {
    match form {
        ValueForm::Trivial => "trivial",
        ValueForm::Shared => "shared",
        ValueForm::Owned => "owned",
        ValueForm::Unique => "unique",
        ValueForm::View => "view",
    }
}

fn format_generics(type_params: &[String], cap_params: &[String]) -> String {
    let mut parts: Vec<String> = type_params.to_vec();
    for cp in cap_params {
        parts.push(format!("cap {cp}"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("<{}>", parts.join(", "))
    }
}

fn format_fn_sig(info: &FnInfo) -> String {
    let vis = if info.is_pub { "pub " } else { "" };
    let generics = format_generics(&info.type_params, &info.cap_params);
    let params: Vec<String> = info
        .params
        .iter()
        .map(|p| {
            let mode = match p.mode {
                ParamMode::Borrow => "",
                ParamMode::Inout => "inout ",
                ParamMode::Take => "take ",
            };
            if p.is_self {
                format!("{mode}self")
            } else {
                let pname = p.name.as_deref().unwrap_or("_");
                format!("{mode}{pname}: {}", p.ty.display())
            }
        })
        .collect();
    let ret = if info.ret.ty == Ty::Prim(PrimTy::Unit) && info.ret.errors.is_empty() {
        String::new()
    } else {
        format!(" -> {}", info.ret.display())
    };
    let uses = if info.uses.is_empty() {
        String::new()
    } else {
        format!(" uses [{}]", info.uses.join(", "))
    };
    format!(
        "{vis}fn {}{generics}({}){ret}{uses}",
        info.name,
        params.join(", ")
    )
}

fn struct_notes(name: &str) -> &'static str {
    match name {
        "str" => "Borrowed UTF-8 string view. Static string literals (`static str`) coerce to `str`.",
        "String" => "Reference-counted immutable heap string (`shared`). Implicitly copies when `Alloc` is available.",
        "Slice" => "Read-only borrowed view over contiguous elements (`view`).",
        "MutSlice" => "Exclusive mutable borrowed view over contiguous elements (`view`, non-copyable).",
        "Ref" => "Read-only borrowed view of a single value (`view`).",
        "MutRef" => "Exclusive mutable borrowed view of a single value (`view`, non-copyable).",
        "Vec" => "Owned growable array. Never implicitly copied; move or call `.copy()` (requires `Alloc`).",
        "Map" => "Owned hash map. Never implicitly copied; move or call `.copy()` (requires `Alloc`).",
        "Shared" => "Immutable reference-counted wrapper (`shared`). Requires deeply immutable `T`; update via `Shared.update`.",
        "Handle" => "64-bit generational handle into a `Store<T>` (`trivial`, `Sendable`).",
        "Signal" => "Reactive UI state handle (`trivial`, non-`Sendable`). Read/mutate via the `Ui` capability.",
        "Store" => "Owned generational arena for mutable graphs/cycles addressed by `Handle<T>`.",
        "Atomic" => "Lock-free atomic cell (`owned`, `Sendable`, interior-mutable).",
        "Mmio" => "Linear memory-mapped I/O handle (`unique`). `T` must be `@repr(C)` with `Volatile<U>` register fields.",
        "Volatile" => "Volatile hardware register wrapper accessed via `.read()` / `.write(...)` (`uses [Hardware]`).",
        "Ptr" => "Raw read-only pointer (`trivial`); dereferencing requires `unsafe` and `RawMem`.",
        "MutPtr" => "Raw mutable pointer (`trivial`); dereferencing requires `unsafe` and `RawMem`.",
        "View" => "UI view tree node (`shared`, non-`Sendable`). Constructed via `ui.*` functions.",
        "PanicInfo" => "Information passed to a bare-metal `@panic_handler` (`view`).",
        _ => "",
    }
}

fn enum_notes(name: &str) -> &'static str {
    match name {
        "Option" => "Standard optional value (`Some(T)` or `None`). Value form and `sendable` depend on `T`.",
        "AllocErr" => "Allocation failure error enum (`AllocErr.OutOfMemory`).",
        "Ordering" => "Memory ordering enum for `Atomic<T>` operations.",
        _ => "",
    }
}

fn cap_notes(name: &str) -> &'static str {
    match name {
        "Alloc" => "Structural heap/RC allocation capability. Cannot be hidden by `with` (except bare-metal entries); must propagate in `uses`.",
        "Async" => "Structural async suspension capability. Never bound by `with`; calls requiring `Async` must be immediately `.await`ed.",
        "Global" => "Global environment/process capability; available in `main`, `@test`, and bare-metal entries.",
        "RawMem" => "Privileged raw memory capability; operations require `unsafe { ... }`.",
        "Ffi" => "Privileged foreign function interface capability; `extern` calls require `unsafe { ... }`.",
        "Clock" => "Environment monotonic/wall clock capability; encapsulable with `with { Clock: ... }`.",
        "Hardware" => "Privileged MMIO and inline assembly capability; operations require `unsafe { ... }`.",
        "Ui" => "Stateful UI signal capability with `inout self` ops; bind with `with { Ui: inout ... }`.",
        "Fs" => "Filesystem environment capability; encapsulable with `with { Fs: ... }`.",
        "Net" => "Network environment capability; encapsulable with `with { Net: ... }`.",
        _ => "",
    }
}

fn primitive_notes(name: &str) -> &'static str {
    match name {
        "f32" | "f64" => "IEEE-754 floating-point primitive (`trivial`, `Sendable`). Does not support `==` / `!=` (`E_NO_STRUCTURAL_EQ`).",
        "Never" => "Bottom/diverging type returned by `return`/`fail`/infinite loops.",
        "static str" => "Compile-time constant UTF-8 string slice (`trivial`, `Sendable`); coerces to `str`.",
        _ => "Built-in primitive type (`trivial`, `Sendable`, implicitly bitwise-copied). Explicit conversions use `Target.from_Src(x)`.",
    }
}

fn insert_doc(map: &mut BTreeMap<String, StdSymbolDoc>, doc: StdSymbolDoc) {
    map.insert(doc.symbol.clone(), doc);
}

fn build_std_index() -> Vec<StdSymbolDoc> {
    let parsed = faro_syntax::parse_file("<prelude>", PHASE0A_PRELUDE);
    assert!(
        parsed.diagnostics.is_empty(),
        "phase0a_prelude.faro failed to parse: {:?}",
        parsed.diagnostics
    );
    let checked = faro_types::check_single_file("<prelude>", &parsed.file);

    let mut docs = BTreeMap::new();
    let symbols: &SymbolTable = &checked.symbols;

    // 1. Structs from prelude + built-ins (e.g., PanicInfo)
    for (name, s) in &symbols.structs {
        let props: Option<&TypeProperties> = checked.type_props.get(name);
        let mod_prefix = match s.modifier {
            StructMod::None => "",
            StructMod::View => "view ",
            StructMod::Unique => "unique ",
        };
        let vis = if s.is_pub { "pub " } else { "" };
        let generics = format_generics(&s.type_params, &[]);
        let fields_str = if s.fields.is_empty() {
            String::new()
        } else {
            let fs: Vec<String> = s
                .fields
                .iter()
                .map(|f| {
                    let fv = if f.is_pub { "pub " } else { "" };
                    format!("{fv}{}: {}", f.name, f.ty.display())
                })
                .collect();
            format!(" {{ {} }}", fs.join(", "))
        };
        insert_doc(
            &mut docs,
            StdSymbolDoc {
                symbol: name.clone(),
                kind: "struct".into(),
                signature: format!("{vis}{mod_prefix}struct {name}{generics}{fields_str}"),
                value_form: props.map(|p| value_form_str(p.form).to_string()),
                sendable: props.map(|p| p.sendable),
                uses: vec![],
                notes: struct_notes(name).to_string(),
            },
        );
    }

    // 2. Enums and their variants
    for (name, e) in &symbols.enums {
        let props = checked.type_props.get(name);
        let vis = if e.is_pub { "pub " } else { "" };
        let generics = format_generics(&e.type_params, &[]);
        let variants: Vec<String> = e
            .variants
            .iter()
            .map(|(vname, payload)| {
                if payload.is_empty() {
                    vname.clone()
                } else {
                    let ps: Vec<String> = payload.iter().map(Ty::display).collect();
                    format!("{vname}({})", ps.join(", "))
                }
            })
            .collect();
        let (value_form, sendable) = if name == "Option" {
            (None, None)
        } else {
            (
                props.map(|p| value_form_str(p.form).to_string()),
                props.map(|p| p.sendable),
            )
        };
        insert_doc(
            &mut docs,
            StdSymbolDoc {
                symbol: name.clone(),
                kind: "enum".into(),
                signature: format!("{vis}enum {name}{generics} {{ {} }}", variants.join(", ")),
                value_form: value_form.clone(),
                sendable,
                uses: vec![],
                notes: enum_notes(name).to_string(),
            },
        );
        for (vname, payload) in &e.variants {
            let vsig = if payload.is_empty() {
                format!("{name}.{vname}")
            } else {
                let ps: Vec<String> = payload.iter().map(Ty::display).collect();
                format!("{name}.{vname}({})", ps.join(", "))
            };
            insert_doc(
                &mut docs,
                StdSymbolDoc {
                    symbol: format!("{name}.{vname}"),
                    kind: "variant".into(),
                    signature: vsig,
                    value_form: value_form.clone(),
                    sendable,
                    uses: vec![],
                    notes: format!("Variant of `{name}{generics}`."),
                },
            );
        }
    }

    // 3. Capabilities and their ops
    for (name, cap) in &symbols.caps {
        let mut op_names: Vec<&str> = cap.ops.keys().map(String::as_str).collect();
        op_names.sort();
        let sig = if op_names.is_empty() {
            format!("pub cap {name} {{}}")
        } else {
            format!("pub cap {name} {{ {} }}", op_names.join(", "))
        };
        insert_doc(
            &mut docs,
            StdSymbolDoc {
                symbol: name.clone(),
                kind: "cap".into(),
                signature: sig,
                value_form: None,
                sendable: None,
                uses: vec![],
                notes: cap_notes(name).to_string(),
            },
        );
        for (op_name, op_info) in &cap.ops {
            let mut uses = op_info.uses.clone();
            uses.sort();
            uses.dedup();
            insert_doc(
                &mut docs,
                StdSymbolDoc {
                    symbol: format!("{name}.{op_name}"),
                    kind: "cap_op".into(),
                    signature: format_fn_sig(op_info),
                    value_form: None,
                    sendable: None,
                    uses,
                    notes: format!("Operation on capability `{name}`."),
                },
            );
        }
    }

    // 4. Methods (prelude impl methods + primitive built-in methods from SymbolTable::register_builtin_primitives)
    for ((recv, mname), fn_info) in &symbols.methods {
        let mut uses = fn_info.uses.clone();
        uses.sort();
        uses.dedup();
        let notes = if mname.starts_with("from_") {
            format!("Explicit numeric conversion to `{recv}` (Faro forbids `as` casts).")
        } else if mname == "to_string" {
            format!("Formats `{recv}` as a heap `String` (requires `Alloc`).")
        } else {
            format!("Method on `{recv}`.")
        };
        insert_doc(
            &mut docs,
            StdSymbolDoc {
                symbol: format!("{recv}.{mname}"),
                kind: "method".into(),
                signature: format_fn_sig(fn_info),
                value_form: None,
                sendable: None,
                uses,
                notes,
            },
        );
    }

    // 5. Module functions (`ui.*`) + module entries (`ui`)
    let mut mod_names = BTreeSet::new();
    for ((mod_name, fn_name), fn_info) in &symbols.mod_fns {
        mod_names.insert(mod_name.clone());
        let mut uses = fn_info.uses.clone();
        uses.sort();
        uses.dedup();
        insert_doc(
            &mut docs,
            StdSymbolDoc {
                symbol: format!("{mod_name}.{fn_name}"),
                kind: "fn".into(),
                signature: format_fn_sig(fn_info),
                value_form: None,
                sendable: None,
                uses,
                notes: format!("Function in module `{mod_name}`."),
            },
        );
    }
    for mod_name in mod_names {
        let notes = if mod_name == "ui" {
            "Minimal UI view constructor module (`ui.text`, `ui.vstack`, `ui.hstack`, `ui.button`, `ui.input`, `ui.checkbox`)."
        } else {
            "Built-in standard module."
        };
        insert_doc(
            &mut docs,
            StdSymbolDoc {
                symbol: mod_name.clone(),
                kind: "mod".into(),
                signature: format!("mod {mod_name}"),
                value_form: None,
                sendable: None,
                uses: vec![],
                notes: notes.to_string(),
            },
        );
    }

    // 6. Top-level prelude functions (`assert`, etc.)
    for (name, fn_info) in &symbols.fns {
        let mut uses = fn_info.uses.clone();
        uses.sort();
        uses.dedup();
        let notes = if name == "assert" {
            "Runtime assertion; aborts/traps if `cond` is false."
        } else {
            "Prelude function."
        };
        insert_doc(
            &mut docs,
            StdSymbolDoc {
                symbol: name.clone(),
                kind: "fn".into(),
                signature: format_fn_sig(fn_info),
                value_form: None,
                sendable: None,
                uses,
                notes: notes.to_string(),
            },
        );
    }

    // 7. Built-in primitive types
    for prim in [
        PrimTy::U8,
        PrimTy::U16,
        PrimTy::U32,
        PrimTy::U64,
        PrimTy::Usize,
        PrimTy::I8,
        PrimTy::I16,
        PrimTy::I32,
        PrimTy::I64,
        PrimTy::Isize,
        PrimTy::F32,
        PrimTy::F64,
        PrimTy::Bool,
        PrimTy::Char,
        PrimTy::Never,
        PrimTy::StaticStr,
    ] {
        let name = prim.name();
        insert_doc(
            &mut docs,
            StdSymbolDoc {
                symbol: name.to_string(),
                kind: "primitive".into(),
                signature: name.to_string(),
                value_form: Some("trivial".into()),
                sendable: Some(true),
                uses: vec![],
                notes: primitive_notes(name).to_string(),
            },
        );
    }

    // 8. Predeclared compiler built-ins & structured concurrency forms
    let builtins = [
        StdSymbolDoc {
            symbol: "size_of".into(),
            kind: "builtin".into(),
            signature: "fn size_of(T) -> usize".into(),
            value_form: None,
            sendable: None,
            uses: vec![],
            notes: "Predeclared compile-time size query returning byte size of type `T`.".into(),
        },
        StdSymbolDoc {
            symbol: "align_of".into(),
            kind: "builtin".into(),
            signature: "fn align_of(T) -> usize".into(),
            value_form: None,
            sendable: None,
            uses: vec![],
            notes: "Predeclared compile-time alignment query returning byte alignment of type `T`.".into(),
        },
        StdSymbolDoc {
            symbol: "forall".into(),
            kind: "builtin".into(),
            signature: "fn forall(range: Range<usize>, pred: fn(usize) -> bool) -> bool".into(),
            value_form: None,
            sendable: None,
            uses: vec![],
            notes: "Universal quantifier; allowed exclusively inside `contract` and `invariant` clauses.".into(),
        },
        StdSymbolDoc {
            symbol: "exists".into(),
            kind: "builtin".into(),
            signature: "fn exists(range: Range<usize>, pred: fn(usize) -> bool) -> bool".into(),
            value_form: None,
            sendable: None,
            uses: vec![],
            notes: "Existential quantifier; allowed exclusively inside `contract` and `invariant` clauses.".into(),
        },
        StdSymbolDoc {
            symbol: "old".into(),
            kind: "builtin".into(),
            signature: "fn old<T>(expr: T) -> T".into(),
            value_form: None,
            sendable: None,
            uses: vec![],
            notes: "Pre-call snapshot inside `ensure` and `onfail` postconditions; `expr` must be implicitly copyable.".into(),
        },
        StdSymbolDoc {
            symbol: "Some".into(),
            kind: "builtin".into(),
            signature: "Some<T>(value: T) -> Option<T>".into(),
            value_form: None,
            sendable: None,
            uses: vec![],
            notes: "Predeclared `Option<T>` constructor for present values.".into(),
        },
        StdSymbolDoc {
            symbol: "None".into(),
            kind: "builtin".into(),
            signature: "None<T> -> Option<T>".into(),
            value_form: None,
            sendable: None,
            uses: vec![],
            notes: "Predeclared `Option<T>` empty variant.".into(),
        },
        StdSymbolDoc {
            symbol: "Ok".into(),
            kind: "builtin".into(),
            signature: "Ok<T, E>(value: T) -> T ! E".into(),
            value_form: None,
            sendable: None,
            uses: vec![],
            notes: "Predeclared success match pattern/wrapper for fallible calls `T ! E`.".into(),
        },
        StdSymbolDoc {
            symbol: "Err".into(),
            kind: "builtin".into(),
            signature: "Err<T, E>(err: E) -> T ! E".into(),
            value_form: None,
            sendable: None,
            uses: vec![],
            notes: "Predeclared error match pattern for fallible calls `T ! E`.".into(),
        },
        StdSymbolDoc {
            symbol: "StaticSlice".into(),
            kind: "struct".into(),
            signature: "pub struct StaticSlice<T>".into(),
            value_form: Some("trivial".into()),
            sendable: Some(true),
            uses: vec![],
            notes: "Compile-time constant slice (`trivial`, `Sendable`); storable in `static` and regular structs.".into(),
        },
        StdSymbolDoc {
            symbol: "task".into(),
            kind: "mod".into(),
            signature: "mod task".into(),
            value_form: None,
            sendable: None,
            uses: vec![],
            notes: "Structured concurrency module providing `task.scope(|s| { ... }).await`.".into(),
        },
        StdSymbolDoc {
            symbol: "task.scope".into(),
            kind: "fn".into(),
            signature: "pub fn scope<T>(body: fn(TaskScope) -> T uses [Async]) -> T uses [Async]".into(),
            value_form: None,
            sendable: None,
            uses: vec!["Async".into()],
            notes: "Runs structured concurrent tasks via `s.spawn(...)` and `s.spawn_parallel(...)`; must be `.await`ed.".into(),
        },
        StdSymbolDoc {
            symbol: "TaskScope".into(),
            kind: "struct".into(),
            signature: "pub view struct TaskScope".into(),
            value_form: Some("view".into()),
            sendable: Some(false),
            uses: vec![],
            notes: "Scoped handle passed to `task.scope(|s| { ... })` for spawning child tasks.".into(),
        },
        StdSymbolDoc {
            symbol: "TaskScope.spawn".into(),
            kind: "method".into(),
            signature: "pub fn spawn<T>(self, task: fn() -> T uses [Async]) uses [Async]".into(),
            value_form: None,
            sendable: None,
            uses: vec!["Async".into()],
            notes: "Spawns an async child task inside `task.scope`.".into(),
        },
        StdSymbolDoc {
            symbol: "TaskScope.spawn_parallel".into(),
            kind: "method".into(),
            signature: "pub fn spawn_parallel<T>(self, task: fn() -> T)".into(),
            value_form: None,
            sendable: None,
            uses: vec![],
            notes: "Spawns a CPU-parallel task inside `task.scope`; captured inputs must be `Sendable`.".into(),
        },
    ];
    for b in builtins {
        insert_doc(&mut docs, b);
    }

    docs.into_values().collect()
}

fn std_index() -> &'static [StdSymbolDoc] {
    STD_INDEX.get_or_init(build_std_index).as_slice()
}

pub fn lookup_std_symbol(query: &str) -> Vec<StdSymbolDoc> {
    let normalized = query.trim().replace("::", ".");
    if normalized.is_empty() {
        return Vec::new();
    }

    let index = std_index();

    // Exact match: prefer case-sensitive match first, then case-insensitive exact match.
    let exact = index.iter().find(|d| d.symbol == normalized).or_else(|| {
        index
            .iter()
            .find(|d| d.symbol.eq_ignore_ascii_case(&normalized))
    });

    if let Some(root) = exact {
        let prefix = format!("{}.", root.symbol);
        let mut children: Vec<StdSymbolDoc> = index
            .iter()
            .filter(|d| d.symbol.starts_with(&prefix))
            .cloned()
            .collect();
        children.sort_by(|a, b| a.symbol.cmp(&b.symbol));

        let mut out = Vec::with_capacity(1 + children.len());
        out.push(root.clone());
        out.extend(children);
        return out;
    }

    // Fallback: case-insensitive prefix / member-prefix / substring search, capped at 25.
    let q_lower = normalized.to_ascii_lowercase();
    let mut ranked: Vec<(u8, &StdSymbolDoc)> = index
        .iter()
        .filter_map(|doc| {
            let sym_lower = doc.symbol.to_ascii_lowercase();
            let member_lower = sym_lower
                .split_once('.')
                .map(|(_, m)| m)
                .unwrap_or(sym_lower.as_str());

            let rank = if sym_lower.starts_with(&q_lower) {
                0
            } else if member_lower.starts_with(&q_lower) {
                1
            } else if sym_lower.contains(&q_lower) {
                2
            } else if doc.signature.to_ascii_lowercase().contains(&q_lower)
                || doc.notes.to_ascii_lowercase().contains(&q_lower)
            {
                3
            } else {
                return None;
            };
            Some((rank, doc))
        })
        .collect();

    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.symbol.cmp(&b.1.symbol)));
    ranked.truncate(25);
    ranked.into_iter().map(|(_, doc)| doc.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_method_and_function_lookups() {
        let vec_push = lookup_std_symbol("Vec.push");
        assert_eq!(vec_push.len(), 1, "{vec_push:?}");
        assert_eq!(vec_push[0].symbol, "Vec.push");
        assert!(vec_push[0].signature.contains("inout self"));
        assert!(vec_push[0].signature.contains("take value: T"));
        assert_eq!(vec_push[0].uses, vec!["Alloc"]);

        // Normalizes Rust `::` to `.`
        let vec_push_colon = lookup_std_symbol("Vec::push");
        assert_eq!(vec_push_colon, vec_push);

        let ui_signal = lookup_std_symbol("Ui.signal");
        assert_eq!(ui_signal.len(), 1, "{ui_signal:?}");
        assert_eq!(ui_signal[0].symbol, "Ui.signal");
        assert!(ui_signal[0].uses.contains(&"Ui".to_string()));
        assert!(ui_signal[0].uses.contains(&"Alloc".to_string()));

        let ui_button = lookup_std_symbol("ui.button");
        assert_eq!(ui_button.len(), 1, "{ui_button:?}");
        assert_eq!(ui_button[0].symbol, "ui.button");
        assert_eq!(ui_button[0].uses, vec!["Alloc"]);

        let str_slice = lookup_std_symbol("str.slice");
        assert_eq!(str_slice.len(), 1, "{str_slice:?}");
        assert_eq!(str_slice[0].symbol, "str.slice");

        let string_fmt = lookup_std_symbol("String.fmt");
        assert_eq!(string_fmt.len(), 1, "{string_fmt:?}");
        assert_eq!(string_fmt[0].symbol, "String.fmt");
        assert_eq!(string_fmt[0].uses, vec!["Alloc"]);
    }

    #[test]
    fn type_and_module_level_listings_return_container_first_then_sorted_members() {
        let vec_docs = lookup_std_symbol("Vec");
        assert!(vec_docs.len() > 5, "{vec_docs:?}");
        assert_eq!(vec_docs[0].symbol, "Vec");
        assert_eq!(vec_docs[0].value_form.as_deref(), Some("owned"));
        assert_eq!(vec_docs[0].sendable, Some(true));
        assert!(vec_docs[1..].iter().all(|d| d.symbol.starts_with("Vec.")));
        let member_names: Vec<&str> = vec_docs[1..].iter().map(|d| d.symbol.as_str()).collect();
        let mut sorted = member_names.clone();
        sorted.sort();
        assert_eq!(member_names, sorted);
        assert!(member_names.contains(&"Vec.push"));
        assert!(member_names.contains(&"Vec.new"));

        let store_docs = lookup_std_symbol("Store");
        assert!(store_docs.len() > 3);
        assert_eq!(store_docs[0].symbol, "Store");
        assert_eq!(store_docs[0].value_form.as_deref(), Some("owned"));
        assert!(store_docs.iter().any(|d| d.symbol == "Store.insert"));
        assert!(store_docs.iter().any(|d| d.symbol == "Store.get_mut"));

        let ui_mod_docs = lookup_std_symbol("ui");
        assert!(ui_mod_docs.len() > 3);
        assert_eq!(ui_mod_docs[0].symbol, "ui");
        assert!(ui_mod_docs.iter().any(|d| d.symbol == "ui.button"));
        assert!(ui_mod_docs.iter().any(|d| d.symbol == "ui.text"));

        let ui_cap_docs = lookup_std_symbol("Ui");
        assert!(ui_cap_docs.len() > 3);
        assert_eq!(ui_cap_docs[0].symbol, "Ui");
        assert!(ui_cap_docs.iter().any(|d| d.symbol == "Ui.signal"));
    }

    #[test]
    fn primitive_methods_and_predeclared_builtins_are_indexed() {
        for sym in [
            "u64.from_u32",
            "u64.to_string",
            "i32.to_string",
            "u32.to_string",
            "usize.to_string",
            "assert",
            "size_of",
            "align_of",
            "forall",
            "exists",
            "old",
            "task.scope",
        ] {
            let docs = lookup_std_symbol(sym);
            assert!(
                !docs.is_empty() && docs[0].symbol == sym,
                "expected exact doc for {sym}, got {docs:?}"
            );
        }

        let sig_docs = lookup_std_symbol("Signal");
        assert_eq!(sig_docs[0].symbol, "Signal");
        assert_eq!(sig_docs[0].value_form.as_deref(), Some("trivial"));
        assert_eq!(sig_docs[0].sendable, Some(false));

        let mmio_docs = lookup_std_symbol("Mmio");
        assert_eq!(mmio_docs[0].symbol, "Mmio");
        assert_eq!(mmio_docs[0].value_form.as_deref(), Some("unique"));

        let u64_docs = lookup_std_symbol("u64");
        assert_eq!(u64_docs[0].symbol, "u64");
        assert_eq!(u64_docs[0].value_form.as_deref(), Some("trivial"));
        assert!(u64_docs.iter().any(|d| d.symbol == "u64.from_u32"));
        assert!(u64_docs.iter().any(|d| d.symbol == "u64.to_string"));

        let opt_docs = lookup_std_symbol("Option");
        assert_eq!(opt_docs[0].symbol, "Option");
        assert_eq!(opt_docs[0].value_form, None);
        assert_eq!(opt_docs[0].sendable, None);
        assert!(opt_docs.iter().any(|d| d.symbol == "Option.Some"));
        assert!(opt_docs.iter().any(|d| d.symbol == "Option.None"));

        for sym in [
            "Clock.now",
            "Hardware.map",
            "Shared.update",
            "Volatile.read",
            "Atomic.load",
            "Map.insert",
            "Slice.at",
            "MutSlice.at_mut",
            "Ref",
            "MutRef",
            "Handle",
            "PanicInfo",
            "Alloc",
            "Async",
            "RawMem",
            "Ffi",
            "Fs",
            "Net",
        ] {
            let docs = lookup_std_symbol(sym);
            assert!(
                !docs.is_empty() && docs[0].symbol == sym,
                "expected doc for {sym}, got {docs:?}"
            );
        }
    }

    #[test]
    fn substring_fallback_and_unknown_query_behave_cleanly() {
        let sub = lookup_std_symbol("to_string");
        assert!(!sub.is_empty());
        assert!(sub.len() <= 25);
        assert!(sub.iter().any(|d| d.symbol == "u64.to_string"));

        assert!(lookup_std_symbol("   ").is_empty());
        assert!(lookup_std_symbol("totally_nonexistent_faro_symbol_xyz").is_empty());
    }

    #[test]
    fn std_symbol_doc_serializes_to_json() {
        let docs = lookup_std_symbol("Vec.new");
        let j = docs[0].to_json();
        assert_eq!(j.get("symbol").and_then(Json::as_str), Some("Vec.new"));
        assert!(j.get("kind").and_then(Json::as_str).is_some());
        assert!(j.get("signature").and_then(Json::as_str).is_some());
        assert!(j.get("uses").and_then(Json::as_array).is_some());
        assert!(j.get("notes").and_then(Json::as_str).is_some());

        let sig_docs = lookup_std_symbol("Signal");
        let sj = sig_docs[0].to_json();
        assert_eq!(sj.get("symbol").and_then(Json::as_str), Some("Signal"));
        assert_eq!(sj.get("value_form").and_then(Json::as_str), Some("trivial"));
        assert_eq!(sj.get("sendable").and_then(Json::as_bool), Some(false));

        let vec_docs = lookup_std_symbol("Vec");
        let vj = vec_docs[0].to_json();
        assert_eq!(vj.get("value_form").and_then(Json::as_str), Some("owned"));
        assert_eq!(vj.get("sendable").and_then(Json::as_bool), Some(true));
    }
}
