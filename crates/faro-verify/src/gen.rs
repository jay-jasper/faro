use faro_mir::{MirFn, MirProgram, Value};
use faro_types::ty::{PrimTy, Ty};
use std::collections::{BTreeMap, BTreeSet};

const DEFAULT_SEED: u64 = 0x9E37_79B9_7F4A_7C15;
const MAX_DEPTH: usize = 6;
const MAX_SEQ_LEN: usize = 5;

const UNSIGNED_BOUNDARIES: &[u64] = &[0, 1, 2, 5, 10, 20, 50, 100];
const SIGNED_BOUNDARIES: &[i64] = &[0, 1, -1, 2, -2, 10, -10];
const FLOAT_BOUNDARIES: &[f64] = &[0.0, 1.0, -1.0, 0.5, -0.5, 2.0, -2.0, 10.0];
const CHAR_BOUNDARIES: &[char] = &['a', 'z', '0', ' ', '=', ':'];
const STR_BOUNDARIES: &[&str] = &["", "a", "hello", "key=val", "123"];

/// Deterministic XorShift64 pseudo-random number generator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rng(u64);

impl Default for Rng {
    fn default() -> Self {
        Self::new(0x5EED_FA40_u64)
    }
}

impl Rng {
    /// Creates a new generator from `seed`, substituting a non-zero constant if `seed == 0`.
    pub fn new(seed: u64) -> Self {
        Self(if seed == 0 { DEFAULT_SEED } else { seed })
    }

    /// Returns the next 64-bit pseudo-random integer.
    pub fn next_u64(&mut self) -> u64 {
        let mut x = if self.0 == 0 { DEFAULT_SEED } else { self.0 };
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    /// Returns a deterministic pseudo-random boolean.
    pub fn gen_bool(&mut self) -> bool {
        ((self.next_u64() >> 32) & 1) == 1
    }

    /// Returns a value in `0..upper` (or `0` if `upper <= 1`).
    pub fn gen_range(&mut self, upper: usize) -> usize {
        if upper <= 1 {
            return 0;
        }
        (self.next_u64() as usize) % upper
    }

    /// Selects an element from `items`, or `None` if `items` is empty.
    pub fn choose<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            return None;
        }
        let idx = self.gen_range(items.len());
        Some(&items[idx])
    }
}

fn gen_u64(rng: &mut Rng, boundary_bias: bool) -> u64 {
    if boundary_bias {
        *rng.choose(UNSIGNED_BOUNDARIES).unwrap_or(&0)
    } else {
        rng.gen_range(65) as u64
    }
}

fn gen_i64(rng: &mut Rng, boundary_bias: bool) -> i64 {
    if boundary_bias {
        *rng.choose(SIGNED_BOUNDARIES).unwrap_or(&0)
    } else {
        (rng.gen_range(65) as i64) - 32
    }
}

fn gen_f64(rng: &mut Rng, boundary_bias: bool) -> f64 {
    if boundary_bias {
        *rng.choose(FLOAT_BOUNDARIES).unwrap_or(&0.0)
    } else {
        ((rng.gen_range(201) as i64) - 100) as f64 / 10.0
    }
}

fn gen_char(rng: &mut Rng, boundary_bias: bool) -> char {
    if boundary_bias {
        *rng.choose(CHAR_BOUNDARIES).unwrap_or(&'a')
    } else {
        (0x20u8 + rng.gen_range(95) as u8) as char
    }
}

fn gen_str(rng: &mut Rng, boundary_bias: bool) -> String {
    if boundary_bias {
        (*rng.choose(STR_BOUNDARIES).unwrap_or(&"")).to_string()
    } else {
        const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789 _=:";
        let len = rng.gen_range(9);
        let mut out = String::with_capacity(len);
        for _ in 0..len {
            let ch = *rng.choose(ALPHABET).unwrap_or(&b'a') as char;
            out.push(ch);
        }
        out
    }
}

fn is_non_generatable_named(name: &str) -> bool {
    matches!(
        name,
        "Mmio"
            | "Volatile"
            | "Ptr"
            | "MutPtr"
            | "Signal"
            | "Handle"
            | "Store"
            | "Atomic"
            | "Ref"
            | "MutRef"
            | "MutSlice"
            | "View"
    )
}

fn ty_mentions_named(ty: &Ty, target: &str) -> bool {
    match ty {
        Ty::Named { name, args } => {
            name == target || args.iter().any(|a| ty_mentions_named(a, target))
        }
        Ty::Tuple(elems) => elems.iter().any(|e| ty_mentions_named(e, target)),
        Ty::Array(elem, _) | Ty::Range(elem) => ty_mentions_named(elem, target),
        _ => false,
    }
}

fn is_generatable_ty_inner(
    ty: &Ty,
    program: &MirProgram,
    visiting: &mut BTreeSet<String>,
    via_container: bool,
) -> bool {
    match ty {
        Ty::Prim(PrimTy::Never) => false,
        Ty::Prim(_) => true,
        Ty::Tuple(elems) => elems
            .iter()
            .all(|e| is_generatable_ty_inner(e, program, visiting, via_container)),
        Ty::Array(elem, _) => is_generatable_ty_inner(elem, program, visiting, via_container),
        Ty::Named { name, args } => {
            if is_non_generatable_named(name) {
                return false;
            }
            match name.as_str() {
                "Slice" | "StaticSlice" | "Vec" | "Option" | "Shared" => args
                    .first()
                    .is_some_and(|inner| is_generatable_ty_inner(inner, program, visiting, true)),
                "Result" | "Map" => {
                    args.len() == 2
                        && is_generatable_ty_inner(&args[0], program, visiting, true)
                        && is_generatable_ty_inner(&args[1], program, visiting, true)
                }
                _ => {
                    if let Some(sdef) = program.structs.get(name) {
                        if visiting.contains(name) {
                            return via_container;
                        }
                        visiting.insert(name.clone());
                        let ok = sdef.fields.iter().all(|(_, fty)| {
                            is_generatable_ty_inner(fty, program, visiting, via_container)
                        });
                        visiting.remove(name);
                        ok
                    } else if let Some(variants) = program.enums.get(name) {
                        if variants.is_empty() {
                            return false;
                        }
                        if visiting.contains(name) {
                            return via_container;
                        }
                        let Some(payloads) = program.enum_payloads.get(name) else {
                            return true;
                        };
                        visiting.insert(name.clone());
                        let ok = variants.iter().all(|v| {
                            payloads
                                .get(v)
                                .map(|tys| {
                                    tys.iter().all(|t| {
                                        is_generatable_ty_inner(t, program, visiting, via_container)
                                    })
                                })
                                .unwrap_or(true)
                        });
                        visiting.remove(name);
                        ok
                    } else {
                        false
                    }
                }
            }
        }
        Ty::Fn { .. }
        | Ty::TypeParam(_)
        | Ty::Range(_)
        | Ty::IntVar
        | Ty::FloatVar
        | Ty::StrLit
        | Ty::ErrorUnion(_)
        | Ty::Error => false,
    }
}

/// Returns `true` if `ty` can be synthesized by [`generate_value`] within `program`.
pub fn is_generatable_ty(ty: &Ty, program: &MirProgram) -> bool {
    let mut visiting = BTreeSet::new();
    is_generatable_ty_inner(ty, program, &mut visiting, false)
}

fn generate_enum_value(
    enum_name: &str,
    variants: &[String],
    program: &MirProgram,
    rng: &mut Rng,
    depth: usize,
    boundary_bias: bool,
) -> Option<Value> {
    if variants.is_empty() {
        return None;
    }
    let payloads = program.enum_payloads.get(enum_name);
    let payload_for = |v: &str| -> &[Ty] {
        payloads
            .and_then(|m| m.get(v))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    };

    if depth >= MAX_DEPTH {
        let unit_variants: Vec<&String> = variants
            .iter()
            .filter(|v| payload_for(v).is_empty())
            .collect();
        if let Some(chosen) = rng.choose(&unit_variants) {
            return Some(Value::Enum {
                enum_name: enum_name.to_string(),
                variant: (*chosen).clone(),
                fields: Vec::new(),
            });
        }
        return None;
    }

    let (mut candidates, tier_len) = if depth + 1 >= MAX_DEPTH {
        let mut unit: Vec<&String> = Vec::new();
        let mut base: Vec<&String> = Vec::new();
        let mut rest: Vec<&String> = Vec::new();
        for v in variants {
            let tys = payload_for(v);
            if tys.is_empty() {
                unit.push(v);
            } else if !tys.iter().any(|t| ty_mentions_named(t, enum_name)) {
                base.push(v);
            } else {
                rest.push(v);
            }
        }
        let tier_len = if !unit.is_empty() {
            unit.len()
        } else if !base.is_empty() {
            base.len()
        } else {
            rest.len()
        };
        let mut ordered = Vec::with_capacity(variants.len());
        ordered.extend(unit);
        ordered.extend(base);
        ordered.extend(rest);
        (ordered, tier_len)
    } else {
        let all: Vec<&String> = variants.iter().collect();
        let len = all.len();
        (all, len)
    };

    if candidates.is_empty() || tier_len == 0 {
        return None;
    }

    let start_idx = rng.gen_range(tier_len);
    candidates.rotate_left(start_idx);

    for variant in candidates {
        let tys = payload_for(variant);
        let mut fields = Vec::with_capacity(tys.len());
        let mut ok = true;
        for fty in tys {
            if let Some(val) = generate_value(fty, program, rng, depth + 1, boundary_bias) {
                fields.push(val);
            } else {
                ok = false;
                break;
            }
        }
        if ok {
            return Some(Value::Enum {
                enum_name: enum_name.to_string(),
                variant: variant.clone(),
                fields,
            });
        }
    }
    None
}

/// Deterministically generates a MIR [`Value`] of type `ty`, or `None` if `ty` is non-generatable or hits the depth limit.
pub fn generate_value(
    ty: &Ty,
    program: &MirProgram,
    rng: &mut Rng,
    depth: usize,
    boundary_bias: bool,
) -> Option<Value> {
    match ty {
        Ty::Prim(prim) => match prim {
            PrimTy::Unit => Some(Value::Unit),
            PrimTy::Bool => Some(Value::Bool(rng.gen_bool())),
            PrimTy::Char => Some(Value::Char(gen_char(rng, boundary_bias))),
            PrimTy::U8 => Some(Value::U8(gen_u64(rng, boundary_bias) as u8)),
            PrimTy::U16 => Some(Value::U16(gen_u64(rng, boundary_bias) as u16)),
            PrimTy::U32 => Some(Value::U32(gen_u64(rng, boundary_bias) as u32)),
            PrimTy::U64 => Some(Value::U64(gen_u64(rng, boundary_bias))),
            PrimTy::Usize => Some(Value::Usize(gen_u64(rng, boundary_bias) as usize)),
            PrimTy::I8 => Some(Value::I8(gen_i64(rng, boundary_bias) as i8)),
            PrimTy::I16 => Some(Value::I16(gen_i64(rng, boundary_bias) as i16)),
            PrimTy::I32 => Some(Value::I32(gen_i64(rng, boundary_bias) as i32)),
            PrimTy::I64 => Some(Value::I64(gen_i64(rng, boundary_bias))),
            PrimTy::Isize => Some(Value::Isize(gen_i64(rng, boundary_bias) as isize)),
            PrimTy::F32 => Some(Value::F32(gen_f64(rng, boundary_bias) as f32)),
            PrimTy::F64 => Some(Value::F64(gen_f64(rng, boundary_bias))),
            PrimTy::StaticStr | PrimTy::Str | PrimTy::String => {
                Some(Value::Str(gen_str(rng, boundary_bias)))
            }
            PrimTy::Never => None,
        },
        Ty::Tuple(elems) => {
            if elems.is_empty() {
                return Some(Value::Tuple(Vec::new()));
            }
            if depth >= MAX_DEPTH {
                return None;
            }
            let mut vals = Vec::with_capacity(elems.len());
            for elem in elems {
                vals.push(generate_value(
                    elem,
                    program,
                    rng,
                    depth + 1,
                    boundary_bias,
                )?);
            }
            Some(Value::Tuple(vals))
        }
        Ty::Array(elem, len) => {
            if *len == 0 {
                if is_generatable_ty(elem, program) {
                    return Some(Value::Array(Vec::new()));
                }
                return None;
            }
            if depth >= MAX_DEPTH {
                return None;
            }
            let mut vals = Vec::with_capacity(*len);
            for _ in 0..*len {
                vals.push(generate_value(
                    elem,
                    program,
                    rng,
                    depth + 1,
                    boundary_bias,
                )?);
            }
            Some(Value::Array(vals))
        }
        Ty::Named { name, args } => {
            if is_non_generatable_named(name) {
                return None;
            }
            match name.as_str() {
                "Slice" | "StaticSlice" | "Vec" => {
                    let elem_ty = args.first()?;
                    if !is_generatable_ty(elem_ty, program) {
                        return None;
                    }
                    let elems = if depth + 1 >= MAX_DEPTH {
                        Vec::new()
                    } else {
                        let len = rng.gen_range(MAX_SEQ_LEN + 1);
                        let mut out = Vec::with_capacity(len);
                        for _ in 0..len {
                            let Some(val) =
                                generate_value(elem_ty, program, rng, depth + 1, boundary_bias)
                            else {
                                break;
                            };
                            out.push(val);
                        }
                        out
                    };
                    if name == "Vec" {
                        Some(Value::Vec(elems))
                    } else {
                        Some(Value::slice_from_vec(elems))
                    }
                }
                "Option" => {
                    let inner_ty = args.first()?;
                    if !is_generatable_ty(inner_ty, program) {
                        return None;
                    }
                    let pick_none = depth + 1 >= MAX_DEPTH
                        || if boundary_bias {
                            rng.gen_bool()
                        } else {
                            rng.gen_range(3) == 0
                        };
                    if pick_none {
                        Some(Value::Option(None))
                    } else {
                        match generate_value(inner_ty, program, rng, depth + 1, boundary_bias) {
                            Some(inner) => Some(Value::Option(Some(Box::new(inner)))),
                            None => Some(Value::Option(None)),
                        }
                    }
                }
                "Result" => {
                    if args.len() != 2 || depth >= MAX_DEPTH {
                        return None;
                    }
                    if !is_generatable_ty(&args[0], program)
                        || !is_generatable_ty(&args[1], program)
                    {
                        return None;
                    }
                    if rng.gen_bool() {
                        if let Some(ok) =
                            generate_value(&args[0], program, rng, depth + 1, boundary_bias)
                        {
                            return Some(Value::Result(Ok(Box::new(ok))));
                        }
                        let err = generate_value(&args[1], program, rng, depth + 1, boundary_bias)?;
                        Some(Value::Result(Err(Box::new(err))))
                    } else {
                        if let Some(err) =
                            generate_value(&args[1], program, rng, depth + 1, boundary_bias)
                        {
                            return Some(Value::Result(Err(Box::new(err))));
                        }
                        let ok = generate_value(&args[0], program, rng, depth + 1, boundary_bias)?;
                        Some(Value::Result(Ok(Box::new(ok))))
                    }
                }
                "Shared" => {
                    let inner_ty = args.first()?;
                    if depth >= MAX_DEPTH {
                        return None;
                    }
                    let inner = generate_value(inner_ty, program, rng, depth + 1, boundary_bias)?;
                    Some(Value::Shared(Box::new(inner)))
                }
                "Map" => {
                    if args.len() != 2 {
                        return None;
                    }
                    if !is_generatable_ty(&args[0], program)
                        || !is_generatable_ty(&args[1], program)
                    {
                        return None;
                    }
                    if depth + 1 >= MAX_DEPTH {
                        return Some(Value::Map(Vec::new()));
                    }
                    let len = rng.gen_range(4);
                    let mut entries: Vec<(Value, Value)> = Vec::with_capacity(len);
                    for _ in 0..len {
                        let Some(k) =
                            generate_value(&args[0], program, rng, depth + 1, boundary_bias)
                        else {
                            break;
                        };
                        let Some(v) =
                            generate_value(&args[1], program, rng, depth + 1, boundary_bias)
                        else {
                            break;
                        };
                        if !entries
                            .iter()
                            .any(|(ek, _)| ek.structural_eq(&k) == Some(true))
                        {
                            entries.push((k, v));
                        }
                    }
                    Some(Value::Map(entries))
                }
                _ => {
                    if let Some(sdef) = program.structs.get(name) {
                        if depth >= MAX_DEPTH {
                            return None;
                        }
                        let mut fields = BTreeMap::new();
                        for (fname, fty) in &sdef.fields {
                            let val = generate_value(fty, program, rng, depth + 1, boundary_bias)?;
                            fields.insert(fname.clone(), val);
                        }
                        Some(Value::Struct {
                            type_name: name.clone(),
                            fields,
                        })
                    } else if let Some(variants) = program.enums.get(name) {
                        if !is_generatable_ty(ty, program) {
                            return None;
                        }
                        generate_enum_value(name, variants, program, rng, depth, boundary_bias)
                    } else {
                        None
                    }
                }
            }
        }
        Ty::Fn { .. }
        | Ty::TypeParam(_)
        | Ty::Range(_)
        | Ty::IntVar
        | Ty::FloatVar
        | Ty::StrLit
        | Ty::ErrorUnion(_)
        | Ty::Error => None,
    }
}

/// Deterministically generates an argument vector matching `func.params`, or `None` if any parameter is non-generatable.
pub fn generate_args(
    func: &MirFn,
    program: &MirProgram,
    rng: &mut Rng,
    boundary_bias: bool,
) -> Option<Vec<Value>> {
    let mut args = Vec::with_capacity(func.params.len());
    for param in &func.params {
        args.push(generate_value(&param.ty, program, rng, 0, boundary_bias)?);
    }
    Some(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_check::{check_workspace_detailed, SourceFile};
    use faro_mir::{lower_workspace, MirStructDef};

    fn named(name: &str, args: Vec<Ty>) -> Ty {
        Ty::Named {
            name: name.to_string(),
            args,
        }
    }

    #[test]
    fn rng_guards_zero_seed_and_is_deterministic() {
        let mut r0 = Rng::new(0);
        let mut r1 = Rng::new(0);
        let mut r2 = Rng::new(42);
        let mut r3 = Rng::new(42);
        for _ in 0..32 {
            let v0 = r0.next_u64();
            assert_ne!(v0, 0);
            assert_eq!(v0, r1.next_u64());
            assert_eq!(r2.next_u64(), r3.next_u64());
        }
        assert_ne!(Rng::new(0).next_u64(), Rng::new(42).next_u64());
    }

    #[test]
    fn generates_primitives_reliably_and_deterministically() {
        let prog = MirProgram::new();
        let tys = [
            Ty::Prim(PrimTy::Unit),
            Ty::Prim(PrimTy::Bool),
            Ty::Prim(PrimTy::Char),
            Ty::Prim(PrimTy::U8),
            Ty::Prim(PrimTy::U16),
            Ty::Prim(PrimTy::U32),
            Ty::Prim(PrimTy::U64),
            Ty::Prim(PrimTy::Usize),
            Ty::Prim(PrimTy::I8),
            Ty::Prim(PrimTy::I16),
            Ty::Prim(PrimTy::I32),
            Ty::Prim(PrimTy::I64),
            Ty::Prim(PrimTy::Isize),
            Ty::Prim(PrimTy::F32),
            Ty::Prim(PrimTy::F64),
            Ty::Prim(PrimTy::Str),
            Ty::Prim(PrimTy::String),
        ];

        for bias in [true, false] {
            let mut rng_a = Rng::new(0x1234_5678);
            let mut rng_b = Rng::new(0x1234_5678);
            for _ in 0..16 {
                for ty in &tys {
                    let a = generate_value(ty, &prog, &mut rng_a, 0, bias).expect("primitive");
                    let b = generate_value(ty, &prog, &mut rng_b, 0, bias).expect("primitive");
                    assert_eq!(a, b);
                }
            }
        }
    }

    #[test]
    fn generates_slices_arrays_options_tuples_enums_and_structs() {
        let mut prog = MirProgram::new();
        prog.enums.insert(
            "Color".into(),
            vec!["Red".into(), "Green".into(), "Blue".into()],
        );
        prog.structs.insert(
            "Point".into(),
            MirStructDef {
                name: "Point".into(),
                module_id: "m.faro".into(),
                is_pub: true,
                fields: vec![
                    ("x".into(), Ty::Prim(PrimTy::I32)),
                    ("y".into(), Ty::Prim(PrimTy::I32)),
                    ("tag".into(), named("Option", vec![Ty::Prim(PrimTy::Str)])),
                ],
                is_unique: false,
                is_repr_c: false,
                is_packed: false,
                align: None,
                invariants: Vec::new(),
                discard_fn: None,
            },
        );

        let mut rng = Rng::new(99);
        let slice_val = generate_value(
            &named("Slice", vec![Ty::Prim(PrimTy::U32)]),
            &prog,
            &mut rng,
            0,
            true,
        )
        .expect("Slice<u32>");
        match slice_val {
            Value::Slice { elems, is_mut, .. } => {
                assert!(!is_mut);
                assert!(elems.len() <= MAX_SEQ_LEN);
            }
            other => panic!("expected Slice, got {other:?}"),
        }

        let vec_val = generate_value(
            &named("Vec", vec![Ty::Prim(PrimTy::U8)]),
            &prog,
            &mut rng,
            0,
            false,
        )
        .expect("Vec<u8>");
        match vec_val {
            Value::Vec(elems) => assert!(elems.len() <= MAX_SEQ_LEN),
            other => panic!("expected Vec, got {other:?}"),
        }

        let arr_val = generate_value(
            &Ty::Array(Box::new(Ty::Prim(PrimTy::U16)), 3),
            &prog,
            &mut rng,
            0,
            true,
        )
        .expect("[u16; 3]");
        match arr_val {
            Value::Array(elems) => assert_eq!(elems.len(), 3),
            other => panic!("expected Array, got {other:?}"),
        }

        let tuple_val = generate_value(
            &Ty::Tuple(vec![Ty::Prim(PrimTy::Bool), named("Color", vec![])]),
            &prog,
            &mut rng,
            0,
            true,
        )
        .expect("(bool, Color)");
        match tuple_val {
            Value::Tuple(elems) => {
                assert_eq!(elems.len(), 2);
                assert!(matches!(elems[0], Value::Bool(_)));
                assert!(matches!(elems[1], Value::Enum { .. }));
            }
            other => panic!("expected Tuple, got {other:?}"),
        }

        let struct_val =
            generate_value(&named("Point", vec![]), &prog, &mut rng, 0, true).expect("Point");
        match struct_val {
            Value::Struct { type_name, fields } => {
                assert_eq!(type_name, "Point");
                assert!(fields.contains_key("x"));
                assert!(fields.contains_key("y"));
                assert!(fields.contains_key("tag"));
            }
            other => panic!("expected Struct, got {other:?}"),
        }
    }

    #[test]
    fn non_generatable_types_return_none() {
        let mut prog = MirProgram::new();
        prog.enums.insert("BadEnum".into(), vec!["Raw".into()]);
        let mut bad_payload = BTreeMap::new();
        bad_payload.insert("Raw".into(), vec![named("Ptr", vec![Ty::Prim(PrimTy::U8)])]);
        prog.enum_payloads.insert("BadEnum".into(), bad_payload);

        let mut rng = Rng::new(7);
        let non_gen = [
            named("Mmio", vec![named("Reg", vec![])]),
            named("Volatile", vec![Ty::Prim(PrimTy::U32)]),
            named("Ptr", vec![Ty::Prim(PrimTy::U8)]),
            named("MutPtr", vec![Ty::Prim(PrimTy::U8)]),
            named("Signal", vec![Ty::Prim(PrimTy::I32)]),
            named("Handle", vec![named("Item", vec![])]),
            named("Store", vec![named("Item", vec![])]),
            named("Atomic", vec![Ty::Prim(PrimTy::U64)]),
            named("Ref", vec![Ty::Prim(PrimTy::U32)]),
            named("MutRef", vec![Ty::Prim(PrimTy::U32)]),
            named("MutSlice", vec![Ty::Prim(PrimTy::U32)]),
            named("Slice", vec![named("Ptr", vec![Ty::Prim(PrimTy::U8)])]),
            named("Option", vec![named("Mmio", vec![named("Reg", vec![])])]),
            named("BadEnum", vec![]),
            Ty::Fn {
                params: vec![],
                ret: Box::new(faro_types::ty::RetTy::unit()),
                uses: vec![],
            },
            Ty::TypeParam("T".into()),
            Ty::Prim(PrimTy::Never),
            Ty::Error,
        ];
        for ty in &non_gen {
            assert!(!is_generatable_ty(ty, &prog), "{}", ty.display());
            assert_eq!(
                generate_value(ty, &prog, &mut rng, 0, true),
                None,
                "expected None for {}",
                ty.display()
            );
        }
    }

    #[test]
    fn generates_recursive_vec_and_option_shared_structs_without_depth_failure() {
        let checked = check_workspace_detailed(&[SourceFile {
            name: "rec.faro".into(),
            content: r#"
pub struct Node {
    pub val: u32,
    pub children: Vec<Node>,
}
pub struct Chain {
    pub head: u32,
    pub next: Option<Shared<Chain>>,
}
pub fn sum_node(n: Node) -> u32 {
    return n.val
}
pub fn head_chain(c: Chain) -> u32 {
    return c.head
}
"#
            .into(),
        }]);
        assert!(
            checked.diagnostics.is_empty(),
            "diagnostics: {:#?}",
            checked.diagnostics
        );
        let prog = lower_workspace(&checked).expect("lower");
        assert!(is_generatable_ty(&named("Node", vec![]), &prog));
        assert!(is_generatable_ty(&named("Chain", vec![]), &prog));

        let mut rng = Rng::new(0x5EED_FA40);
        for i in 0..64 {
            let bias = i % 2 == 0;
            let node = generate_value(&named("Node", vec![]), &prog, &mut rng, 0, bias)
                .expect("recursive Node must terminate cleanly");
            assert!(matches!(node, Value::Struct { .. }));
            let chain = generate_value(&named("Chain", vec![]), &prog, &mut rng, 0, bias)
                .expect("recursive Option<Shared<Chain>> must terminate cleanly");
            assert!(matches!(chain, Value::Struct { .. }));
        }
    }

    #[test]
    fn generates_payloaded_and_recursive_enums() {
        let checked = check_workspace_detailed(&[SourceFile {
            name: "enums.faro".into(),
            content: r#"
pub enum Expr {
    Lit(u32),
    Pair(u32, u32),
}
pub enum Tree {
    Leaf(u32),
    Branch(Shared<Tree>, Shared<Tree>),
}
pub fn eval_expr(e: Expr) -> u32 {
    match e {
        Expr.Lit(x) => return x,
        Expr.Pair(a, b) => return a + b,
    }
}
pub fn tree_val(t: Tree) -> u32 {
    match t {
        Tree.Leaf(x) => return x,
        Tree.Branch(_, _) => return 1,
    }
}
"#
            .into(),
        }]);
        assert!(
            checked.diagnostics.is_empty(),
            "diagnostics: {:#?}",
            checked.diagnostics
        );
        let prog = lower_workspace(&checked).expect("lower");
        assert!(is_generatable_ty(&named("Expr", vec![]), &prog));
        assert!(is_generatable_ty(&named("Tree", vec![]), &prog));

        let mut rng = Rng::new(77);
        let (mut saw_lit, mut saw_pair) = (false, false);
        for i in 0..32 {
            let val = generate_value(&named("Expr", vec![]), &prog, &mut rng, 0, i % 2 == 0)
                .expect("Expr");
            match val {
                Value::Enum {
                    enum_name,
                    variant,
                    fields,
                } => {
                    assert_eq!(enum_name, "Expr");
                    match variant.as_str() {
                        "Lit" => {
                            assert_eq!(fields.len(), 1);
                            saw_lit = true;
                        }
                        "Pair" => {
                            assert_eq!(fields.len(), 2);
                            saw_pair = true;
                        }
                        other => panic!("unexpected variant {other}"),
                    }
                }
                other => panic!("expected Enum, got {other:?}"),
            }
            let tree = generate_value(&named("Tree", vec![]), &prog, &mut rng, 0, i % 2 == 0)
                .expect("recursive Tree");
            assert!(matches!(tree, Value::Enum { .. }));
        }
        assert!(saw_lit && saw_pair, "expected both Lit and Pair variants");
    }

    #[test]
    fn generate_args_matches_function_params() {
        let checked = check_workspace_detailed(&[SourceFile {
            name: "m.faro".into(),
            content: r#"
pub struct Inner {
    pub x: u32,
}
pub struct Outer {
    pub inner: Option<Inner>,
    pub count: u32,
}
pub fn step(o: Outer, k: u32) -> u32 {
    return o.count + k
}
"#
            .into(),
        }]);
        assert!(checked.diagnostics.is_empty());
        let prog = lower_workspace(&checked).expect("lower");
        let fn_id = prog.lookup_fn("m.faro", "step").expect("step");
        let func = prog.get_fn(fn_id).expect("fn");
        let mut rng = Rng::new(11);
        let args = generate_args(func, &prog, &mut rng, false).expect("args");
        assert_eq!(args.len(), 2);
        assert!(matches!(args[0], Value::Struct { .. }));
        assert!(matches!(args[1], Value::U32(_)));
    }

    #[test]
    fn generates_maps_without_duplicate_keys() {
        let prog = MirProgram::new();
        let map_ty = named("Map", vec![Ty::Prim(PrimTy::Bool), Ty::Prim(PrimTy::U32)]);
        let mut rng = Rng::new(0xDEAD_BEEF);
        for i in 0..128 {
            let val = generate_value(&map_ty, &prog, &mut rng, 0, i % 2 == 0).expect("Map");
            let Value::Map(entries) = val else {
                panic!("expected Value::Map, got {val:?}");
            };
            for a in 0..entries.len() {
                for b in (a + 1)..entries.len() {
                    assert_ne!(
                        entries[a].0.structural_eq(&entries[b].0),
                        Some(true),
                        "duplicate map key generated: {:?}",
                        entries
                    );
                }
            }
        }
    }
}
