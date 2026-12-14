use crate::interp::Interpreter;
use crate::ir::MirProgram;
use crate::value::{EvalOutcome, PlaceRef, RuntimeProj, Trap, TrapKind, Value, ViewNode};
use faro_diag::Span;
use faro_types::ty::{PrimTy, Ty};
use std::collections::HashSet;

pub fn eval_builtin(
    interp: &mut Interpreter,
    target: &str,
    method: &str,
    args: Vec<Value>,
    inout_places: Vec<Option<PlaceRef>>,
    span: &Span,
) -> Result<EvalOutcome, Trap> {
    match target {
        "" => eval_global_builtin(interp, method, args, span),
        "str" => eval_str_builtin(method, args, span),
        "String" => eval_string_builtin(interp, method, args, span),
        "Slice" | "MutSlice" => {
            eval_slice_builtin(interp, target, method, args, inout_places, span)
        }
        "Vec" => eval_vec_builtin(interp, method, args, inout_places, span),
        "Map" => eval_map_builtin(interp, method, args, inout_places, span),
        "Shared" => eval_shared_builtin(interp, method, args, span),
        "Store" => eval_store_builtin(interp, method, args, inout_places, span),
        "Atomic" => eval_atomic_builtin(interp, method, args, span),
        "ui" => eval_ui_builtin(method, args, span),
        "Volatile" => interp.eval_volatile_op(method, args, span),
        "extern" => interp.eval_extern_fn(method, args, span),
        prim if is_prim_target(prim) => eval_prim_builtin(prim, method, args, span),
        _ => Err(Trap::with_span(
            TrapKind::Custom,
            format!("unknown builtin `{target}.{method}`"),
            span.clone(),
        )),
    }
}

fn is_prim_target(target: &str) -> bool {
    matches!(
        target,
        "u8" | "u16"
            | "u32"
            | "u64"
            | "usize"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "isize"
            | "f32"
            | "f64"
            | "bool"
            | "char"
    )
}

fn eval_global_builtin(
    interp: &mut Interpreter,
    method: &str,
    args: Vec<Value>,
    span: &Span,
) -> Result<EvalOutcome, Trap> {
    match method {
        "assert" => {
            let cond = expect_bool(args.first(), span)?;
            if !cond {
                return Err(Trap::with_span(
                    TrapKind::AssertionFailed,
                    "assertion failed",
                    span.clone(),
                ));
            }
            Ok(EvalOutcome::Return(Value::Unit))
        }
        "forall" | "exists" => {
            let is_forall = method == "forall";
            let (start, end) = match args.first() {
                Some(Value::Range { start, end }) => (*start, *end),
                other => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("{method} expects Range, got {other:?}"),
                        span.clone(),
                    ))
                }
            };
            let pred = args.get(1).cloned().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "missing predicate", span.clone())
            })?;
            let param_ty = closure_first_arg_ty(&interp.program, &pred);
            for i in start..end {
                let idx_val = int_from_i128(i, param_ty.as_ref());
                let (outcome, _) =
                    interp.invoke_closure(pred.clone(), vec![idx_val], vec![None])?;
                let res_val = match outcome {
                    EvalOutcome::Return(v) => v,
                    EvalOutcome::Fail(err) => return Ok(EvalOutcome::Fail(err)),
                };
                let b = expect_bool(Some(&res_val), span)?;
                if is_forall && !b {
                    return Ok(EvalOutcome::Return(Value::Bool(false)));
                }
                if !is_forall && b {
                    return Ok(EvalOutcome::Return(Value::Bool(true)));
                }
            }
            Ok(EvalOutcome::Return(Value::Bool(is_forall)))
        }
        "size_of" | "align_of" => {
            let type_name = expect_str(args.first(), span)?;
            let (size, align) = type_name_size_and_align(&interp.program, &type_name);
            let out = if method == "size_of" { size } else { align };
            Ok(EvalOutcome::Return(Value::Usize(out)))
        }
        _ => Err(Trap::with_span(
            TrapKind::Custom,
            format!("unknown global builtin `{method}`"),
            span.clone(),
        )),
    }
}

fn closure_first_arg_ty(program: &MirProgram, closure: &Value) -> Option<Ty> {
    if let Value::Closure { fn_id, captures } = closure {
        let func = program.get_fn(*fn_id)?;
        func.params.get(captures.len()).map(|p| p.ty.clone())
    } else {
        None
    }
}

pub(crate) fn int_from_i128(v: i128, ty: Option<&Ty>) -> Value {
    match ty {
        Some(Ty::Prim(PrimTy::I8)) => Value::I8(v as i8),
        Some(Ty::Prim(PrimTy::I16)) => Value::I16(v as i16),
        Some(Ty::Prim(PrimTy::I32)) => Value::I32(v as i32),
        Some(Ty::Prim(PrimTy::I64)) => Value::I64(v as i64),
        Some(Ty::Prim(PrimTy::Isize)) => Value::Isize(v as isize),
        Some(Ty::Prim(PrimTy::U8)) => Value::U8(v as u8),
        Some(Ty::Prim(PrimTy::U16)) => Value::U16(v as u16),
        Some(Ty::Prim(PrimTy::U32)) => Value::U32(v as u32),
        Some(Ty::Prim(PrimTy::U64)) => Value::U64(v as u64),
        Some(Ty::Prim(PrimTy::Usize)) => Value::Usize(v as usize),
        _ => Value::I64(v as i64),
    }
}

pub(crate) fn value_to_i128(v: &Value, span: Option<&Span>) -> Result<i128, Trap> {
    let res = match v {
        Value::I8(x) => *x as i128,
        Value::I16(x) => *x as i128,
        Value::I32(x) => *x as i128,
        Value::I64(x) => *x as i128,
        Value::Isize(x) => *x as i128,
        Value::U8(x) => *x as i128,
        Value::U16(x) => *x as i128,
        Value::U32(x) => *x as i128,
        Value::U64(x) => *x as i128,
        Value::Usize(x) => *x as i128,
        other => {
            let msg = format!("expected integer value, got `{other}`");
            return Err(match span {
                Some(sp) => Trap::with_span(TrapKind::Custom, msg, sp.clone()),
                None => Trap::new(TrapKind::Custom, msg),
            });
        }
    };
    Ok(res)
}

pub(crate) fn value_to_usize(v: &Value, span: Option<&Span>) -> Result<usize, Trap> {
    let raw = value_to_i128(v, span)?;
    usize::try_from(raw).map_err(|_| {
        let msg = format!("index {raw} out of usize range");
        match span {
            Some(sp) => Trap::with_span(TrapKind::OutOfBounds, msg, sp.clone()),
            None => Trap::new(TrapKind::OutOfBounds, msg),
        }
    })
}

fn eval_prim_builtin(
    target: &str,
    method: &str,
    args: Vec<Value>,
    span: &Span,
) -> Result<EvalOutcome, Trap> {
    if method == "to_string" {
        let v = args
            .first()
            .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing self", span.clone()))?;
        let s = match v {
            Value::Char(c) => c.to_string(),
            other => other.to_string(),
        };
        return Ok(EvalOutcome::Return(Value::Str(s)));
    }

    if let Some(src_name) = method.strip_prefix("from_") {
        let _ = src_name;
        let v = args
            .first()
            .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing value", span.clone()))?;
        return Ok(EvalOutcome::Return(cast_int_value(v, target, span)?));
    }

    let lhs = args
        .first()
        .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing self", span.clone()))?;
    let rhs = args
        .get(1)
        .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing rhs", span.clone()))?;

    let val = match method {
        "wrapping_add" => eval_int_method(lhs, rhs, IntMethodKind::WrappingAdd, span)?,
        "wrapping_sub" => eval_int_method(lhs, rhs, IntMethodKind::WrappingSub, span)?,
        "wrapping_mul" => eval_int_method(lhs, rhs, IntMethodKind::WrappingMul, span)?,
        "saturating_add" => eval_int_method(lhs, rhs, IntMethodKind::SaturatingAdd, span)?,
        "saturating_sub" => eval_int_method(lhs, rhs, IntMethodKind::SaturatingSub, span)?,
        "saturating_mul" => eval_int_method(lhs, rhs, IntMethodKind::SaturatingMul, span)?,
        "checked_add" => eval_int_method(lhs, rhs, IntMethodKind::CheckedAdd, span)?,
        "checked_sub" => eval_int_method(lhs, rhs, IntMethodKind::CheckedSub, span)?,
        "checked_mul" => eval_int_method(lhs, rhs, IntMethodKind::CheckedMul, span)?,
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("unknown primitive method `{target}.{method}`"),
                span.clone(),
            ))
        }
    };
    Ok(EvalOutcome::Return(val))
}

fn cast_int_value(v: &Value, target: &str, span: &Span) -> Result<Value, Trap> {
    macro_rules! do_cast {
        ($x:expr) => {
            match target {
                "i8" => Value::I8(*$x as i8),
                "i16" => Value::I16(*$x as i16),
                "i32" => Value::I32(*$x as i32),
                "i64" => Value::I64(*$x as i64),
                "isize" => Value::Isize(*$x as isize),
                "u8" => Value::U8(*$x as u8),
                "u16" => Value::U16(*$x as u16),
                "u32" => Value::U32(*$x as u32),
                "u64" => Value::U64(*$x as u64),
                "usize" => Value::Usize(*$x as usize),
                _ => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("unsupported conversion target `{target}`"),
                        span.clone(),
                    ))
                }
            }
        };
    }
    Ok(match v {
        Value::I8(x) => do_cast!(x),
        Value::I16(x) => do_cast!(x),
        Value::I32(x) => do_cast!(x),
        Value::I64(x) => do_cast!(x),
        Value::Isize(x) => do_cast!(x),
        Value::U8(x) => do_cast!(x),
        Value::U16(x) => do_cast!(x),
        Value::U32(x) => do_cast!(x),
        Value::U64(x) => do_cast!(x),
        Value::Usize(x) => do_cast!(x),
        other => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("cannot convert `{other}` to `{target}`"),
                span.clone(),
            ))
        }
    })
}

#[derive(Clone, Copy)]
enum IntMethodKind {
    WrappingAdd,
    WrappingSub,
    WrappingMul,
    SaturatingAdd,
    SaturatingSub,
    SaturatingMul,
    CheckedAdd,
    CheckedSub,
    CheckedMul,
}

fn eval_int_method(
    lhs: &Value,
    rhs: &Value,
    kind: IntMethodKind,
    span: &Span,
) -> Result<Value, Trap> {
    macro_rules! int_op {
        ($a:expr, $b:expr, $wrap:ident) => {
            match kind {
                IntMethodKind::WrappingAdd => $wrap($a.wrapping_add(*$b)),
                IntMethodKind::WrappingSub => $wrap($a.wrapping_sub(*$b)),
                IntMethodKind::WrappingMul => $wrap($a.wrapping_mul(*$b)),
                IntMethodKind::SaturatingAdd => $wrap($a.saturating_add(*$b)),
                IntMethodKind::SaturatingSub => $wrap($a.saturating_sub(*$b)),
                IntMethodKind::SaturatingMul => $wrap($a.saturating_mul(*$b)),
                IntMethodKind::CheckedAdd => {
                    Value::Option($a.checked_add(*$b).map(|r| Box::new($wrap(r))))
                }
                IntMethodKind::CheckedSub => {
                    Value::Option($a.checked_sub(*$b).map(|r| Box::new($wrap(r))))
                }
                IntMethodKind::CheckedMul => {
                    Value::Option($a.checked_mul(*$b).map(|r| Box::new($wrap(r))))
                }
            }
        };
    }

    Ok(match (lhs, rhs) {
        (Value::I8(a), Value::I8(b)) => int_op!(a, b, i8_val),
        (Value::I16(a), Value::I16(b)) => int_op!(a, b, i16_val),
        (Value::I32(a), Value::I32(b)) => int_op!(a, b, i32_val),
        (Value::I64(a), Value::I64(b)) => int_op!(a, b, i64_val),
        (Value::Isize(a), Value::Isize(b)) => int_op!(a, b, isize_val),
        (Value::U8(a), Value::U8(b)) => int_op!(a, b, u8_val),
        (Value::U16(a), Value::U16(b)) => int_op!(a, b, u16_val),
        (Value::U32(a), Value::U32(b)) => int_op!(a, b, u32_val),
        (Value::U64(a), Value::U64(b)) => int_op!(a, b, u64_val),
        (Value::Usize(a), Value::Usize(b)) => int_op!(a, b, usize_val),
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("integer method type mismatch: `{lhs}` and `{rhs}`"),
                span.clone(),
            ))
        }
    })
}

fn i8_val(v: i8) -> Value {
    Value::I8(v)
}
fn i16_val(v: i16) -> Value {
    Value::I16(v)
}
fn i32_val(v: i32) -> Value {
    Value::I32(v)
}
fn i64_val(v: i64) -> Value {
    Value::I64(v)
}
fn isize_val(v: isize) -> Value {
    Value::Isize(v)
}
fn u8_val(v: u8) -> Value {
    Value::U8(v)
}
fn u16_val(v: u16) -> Value {
    Value::U16(v)
}
fn u32_val(v: u32) -> Value {
    Value::U32(v)
}
fn u64_val(v: u64) -> Value {
    Value::U64(v)
}
fn usize_val(v: usize) -> Value {
    Value::Usize(v)
}

fn eval_str_builtin(method: &str, args: Vec<Value>, span: &Span) -> Result<EvalOutcome, Trap> {
    let s = expect_str(args.first(), span)?;
    let out = match method {
        "len" => Value::Usize(s.len()),
        "is_empty" => Value::Bool(s.is_empty()),
        "byte_at" => {
            let idx = value_to_usize(
                args.get(1).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing index", span.clone())
                })?,
                Some(span),
            )?;
            let b = s.as_bytes().get(idx).copied().ok_or_else(|| {
                Trap::with_span(
                    TrapKind::OutOfBounds,
                    format!("str.byte_at index {idx} out of bounds (len {})", s.len()),
                    span.clone(),
                )
            })?;
            Value::U8(b)
        }
        "slice" => {
            let start = value_to_usize(
                args.get(1).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing start", span.clone())
                })?,
                Some(span),
            )?;
            let end = value_to_usize(
                args.get(2).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing end", span.clone())
                })?,
                Some(span),
            )?;
            if start > end
                || end > s.len()
                || !s.is_char_boundary(start)
                || !s.is_char_boundary(end)
            {
                return Err(Trap::with_span(
                    TrapKind::OutOfBounds,
                    format!("invalid str.slice({start}, {end}) for len {}", s.len()),
                    span.clone(),
                ));
            }
            Value::Str(s[start..end].to_string())
        }
        "bytes" => Value::slice_from_vec(s.as_bytes().iter().copied().map(Value::U8).collect()),
        "starts_with" => {
            let pat = expect_str(args.get(1), span)?;
            Value::Bool(s.starts_with(&pat))
        }
        "ends_with" => {
            let pat = expect_str(args.get(1), span)?;
            Value::Bool(s.ends_with(&pat))
        }
        "trim" => Value::Str(s.trim().to_string()),
        "eq" => {
            let other = expect_str(args.get(1), span)?;
            Value::Bool(s == other)
        }
        "parse_u64" => Value::Option(s.parse::<u64>().ok().map(|v| Box::new(Value::U64(v)))),
        "parse_i64" => Value::Option(s.parse::<i64>().ok().map(|v| Box::new(Value::I64(v)))),
        "to_string" => Value::Str(s),
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("unknown str method `{method}`"),
                span.clone(),
            ))
        }
    };
    Ok(EvalOutcome::Return(out))
}

fn eval_string_builtin(
    interp: &Interpreter,
    method: &str,
    args: Vec<Value>,
    span: &Span,
) -> Result<EvalOutcome, Trap> {
    let out = match method {
        "new" => Value::Str(String::new()),
        "len" => Value::Usize(expect_str(args.first(), span)?.len()),
        "is_empty" => Value::Bool(expect_str(args.first(), span)?.is_empty()),
        "as_str" => Value::Str(expect_str(args.first(), span)?),
        "fmt" => {
            let template = expect_str(args.first(), span)?;
            let fmt_args_val = args.get(1).ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "missing String.fmt args", span.clone())
            })?;
            let fmt_args = interp.materialize_slice(fmt_args_val)?;
            Value::Str(format_template(&template, &fmt_args))
        }
        "concat" => {
            let parts_val = args.first().ok_or_else(|| {
                Trap::with_span(
                    TrapKind::Custom,
                    "missing String.concat parts",
                    span.clone(),
                )
            })?;
            let parts = interp.materialize_slice(parts_val)?;
            let mut out = String::new();
            for part in parts {
                match part {
                    Value::Str(s) => out.push_str(&s),
                    other => out.push_str(&other.to_string()),
                }
            }
            Value::Str(out)
        }
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("unknown String method `{method}`"),
                span.clone(),
            ))
        }
    };
    Ok(EvalOutcome::Return(out))
}

fn format_template(template: &str, args: &[Value]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    let mut idx = 0usize;
    while let Some(pos) = rest.find("{}") {
        out.push_str(&rest[..pos]);
        if let Some(arg) = args.get(idx) {
            out.push_str(&arg.to_string());
            idx += 1;
        } else {
            out.push_str("{}");
        }
        rest = &rest[pos + 2..];
    }
    out.push_str(rest);
    out
}

fn eval_slice_builtin(
    interp: &mut Interpreter,
    target: &str,
    method: &str,
    args: Vec<Value>,
    inout_places: Vec<Option<PlaceRef>>,
    span: &Span,
) -> Result<EvalOutcome, Trap> {
    match method {
        "empty" => Ok(EvalOutcome::Return(Value::slice_from_vec(Vec::new()))),
        "len" => {
            let elems = interp.materialize_slice(args.first().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "missing self", span.clone())
            })?)?;
            Ok(EvalOutcome::Return(Value::Usize(elems.len())))
        }
        "is_empty" => {
            let elems = interp.materialize_slice(args.first().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "missing self", span.clone())
            })?)?;
            Ok(EvalOutcome::Return(Value::Bool(elems.is_empty())))
        }
        "at" => {
            let slice_val = args
                .first()
                .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing self", span.clone()))?;
            let idx = value_to_usize(
                args.get(1).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing index", span.clone())
                })?,
                Some(span),
            )?;
            let elems = interp.materialize_slice(slice_val)?;
            let elem = elems.get(idx).cloned().ok_or_else(|| {
                Trap::with_span(
                    TrapKind::OutOfBounds,
                    format!(
                        "{target}.at index {idx} out of bounds (len {})",
                        elems.len()
                    ),
                    span.clone(),
                )
            })?;
            let pref = interp.alloc_snapshot(elem);
            Ok(EvalOutcome::Return(Value::PlaceRef(pref)))
        }
        "at_mut" => {
            let slice_val = args
                .first()
                .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing self", span.clone()))?;
            let idx = value_to_usize(
                args.get(1).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing index", span.clone())
                })?,
                Some(span),
            )?;
            let Value::Slice {
                is_mut: true,
                backing,
                offset,
                len,
                ..
            } = slice_val
            else {
                return Err(Trap::with_span(
                    TrapKind::Custom,
                    "MutSlice.at_mut requires mutable slice",
                    span.clone(),
                ));
            };
            if idx >= *len {
                return Err(Trap::with_span(
                    TrapKind::OutOfBounds,
                    format!("MutSlice.at_mut index {idx} out of bounds (len {len})"),
                    span.clone(),
                ));
            }
            let base_pref = match backing {
                Some(backing_pref) => (**backing_pref).clone(),
                None => expect_inout_place(&inout_places, 0, "MutSlice.at_mut", span)?.clone(),
            };
            let mut projs = base_pref.projections;
            projs.push(RuntimeProj::Index(*offset + idx));
            Ok(EvalOutcome::Return(Value::PlaceRef(PlaceRef {
                frame_id: base_pref.frame_id,
                local: base_pref.local,
                projections: projs,
                is_mut: true,
            })))
        }
        "slice" => {
            let slice_val = args
                .first()
                .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing self", span.clone()))?;
            let start = value_to_usize(
                args.get(1).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing start", span.clone())
                })?,
                Some(span),
            )?;
            let end = value_to_usize(
                args.get(2).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing end", span.clone())
                })?,
                Some(span),
            )?;
            let elems = interp.materialize_slice(slice_val)?;
            if start > end || end > elems.len() {
                return Err(Trap::with_span(
                    TrapKind::OutOfBounds,
                    format!(
                        "invalid {target}.slice({start}, {end}) for len {}",
                        elems.len()
                    ),
                    span.clone(),
                ));
            }
            let new_slice = match slice_val {
                Value::Slice {
                    backing: Some(backing_pref),
                    offset,
                    ..
                } => Value::Slice {
                    elems: elems[start..end].to_vec(),
                    is_mut: false,
                    backing: Some(backing_pref.clone()),
                    offset: offset + start,
                    len: end - start,
                },
                _ => Value::slice_from_vec(elems[start..end].to_vec()),
            };
            Ok(EvalOutcome::Return(new_slice))
        }
        "swap" => {
            let slice_place = inout_places
                .first()
                .and_then(|p| p.as_ref())
                .ok_or_else(|| {
                    Trap::with_span(
                        TrapKind::Custom,
                        "MutSlice.swap requires inout receiver",
                        span.clone(),
                    )
                })?;
            let i = value_to_usize(
                args.get(1).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing index i", span.clone())
                })?,
                Some(span),
            )?;
            let j = value_to_usize(
                args.get(2).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing index j", span.clone())
                })?,
                Some(span),
            )?;
            let cur = interp.read_place_ref(slice_place)?;
            match cur {
                Value::Slice {
                    is_mut: true,
                    backing: Some(backing_pref),
                    offset,
                    len,
                    ..
                } => {
                    if i >= len || j >= len {
                        return Err(Trap::with_span(
                            TrapKind::OutOfBounds,
                            format!("MutSlice.swap({i}, {j}) out of bounds (len {len})"),
                            span.clone(),
                        ));
                    }
                    swap_in_backing(interp, &backing_pref, offset + i, offset + j, span)?;
                }
                Value::Slice {
                    is_mut: true,
                    backing: None,
                    len,
                    ..
                } => {
                    if i >= len || j >= len {
                        return Err(Trap::with_span(
                            TrapKind::OutOfBounds,
                            format!("MutSlice.swap({i}, {j}) out of bounds (len {len})"),
                            span.clone(),
                        ));
                    }
                    interp.mutate_place_ref(slice_place, |v| {
                        if let Value::Slice { elems, .. } = v {
                            elems.swap(i, j);
                            Ok(())
                        } else {
                            Err(Trap::with_span(
                                TrapKind::Custom,
                                "expected Slice",
                                span.clone(),
                            ))
                        }
                    })?;
                }
                _ => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        "MutSlice.swap requires mutable slice",
                        span.clone(),
                    ))
                }
            }
            Ok(EvalOutcome::Return(Value::Unit))
        }
        "as_slice" => {
            let elems = interp.materialize_slice(args.first().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "missing self", span.clone())
            })?)?;
            Ok(EvalOutcome::Return(Value::slice_from_vec(elems)))
        }
        _ => Err(Trap::with_span(
            TrapKind::Custom,
            format!("unknown {target} method `{method}`"),
            span.clone(),
        )),
    }
}

fn swap_in_backing(
    interp: &mut Interpreter,
    backing_pref: &PlaceRef,
    abs_i: usize,
    abs_j: usize,
    span: &Span,
) -> Result<(), Trap> {
    let mut cur_pref = backing_pref.clone();
    let mut total_offset = 0usize;
    loop {
        let val = interp.read_place_ref(&cur_pref)?;
        match val {
            Value::Slice {
                backing: Some(inner),
                offset,
                ..
            } => {
                total_offset += offset;
                cur_pref = *inner;
            }
            _ => break,
        }
    }
    let idx_i = total_offset + abs_i;
    let idx_j = total_offset + abs_j;
    interp.mutate_place_ref(&cur_pref, |val| match val {
        Value::Vec(elems) | Value::Array(elems) | Value::Slice { elems, .. } => {
            if idx_i >= elems.len() || idx_j >= elems.len() {
                return Err(Trap::with_span(
                    TrapKind::OutOfBounds,
                    format!(
                        "slice backing swap({idx_i}, {idx_j}) out of bounds (len {})",
                        elems.len()
                    ),
                    span.clone(),
                ));
            }
            elems.swap(idx_i, idx_j);
            Ok(())
        }
        other => Err(Trap::with_span(
            TrapKind::Custom,
            format!("invalid slice backing `{other}`"),
            span.clone(),
        )),
    })
}

fn eval_vec_builtin(
    interp: &mut Interpreter,
    method: &str,
    mut args: Vec<Value>,
    inout_places: Vec<Option<PlaceRef>>,
    span: &Span,
) -> Result<EvalOutcome, Trap> {
    match method {
        "new" => Ok(EvalOutcome::Return(Value::Vec(Vec::new()))),
        "with_capacity" => {
            let cap = value_to_usize(
                args.first().ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing capacity", span.clone())
                })?,
                Some(span),
            )?;
            Ok(EvalOutcome::Return(Value::Vec(Vec::with_capacity(cap))))
        }
        "len" => match args.first() {
            Some(Value::Vec(v)) => Ok(EvalOutcome::Return(Value::Usize(v.len()))),
            other => Err(Trap::with_span(
                TrapKind::Custom,
                format!("Vec.len expected Vec, got {other:?}"),
                span.clone(),
            )),
        },
        "is_empty" => match args.first() {
            Some(Value::Vec(v)) => Ok(EvalOutcome::Return(Value::Bool(v.is_empty()))),
            other => Err(Trap::with_span(
                TrapKind::Custom,
                format!("Vec.is_empty expected Vec, got {other:?}"),
                span.clone(),
            )),
        },
        "push" | "try_push" => {
            let pref = expect_inout_place(&inout_places, 0, "Vec.push", span)?;
            let elem = args.pop().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "Vec.push missing value", span.clone())
            })?;
            interp.mutate_place_ref(pref, |v| match v {
                Value::Vec(vec) => {
                    vec.push(elem);
                    Ok(())
                }
                other => Err(Trap::with_span(
                    TrapKind::Custom,
                    format!("Vec.push expected Vec, got `{other}`"),
                    span.clone(),
                )),
            })?;
            Ok(EvalOutcome::Return(Value::Unit))
        }
        "pop" => {
            let pref = expect_inout_place(&inout_places, 0, "Vec.pop", span)?;
            let popped = interp.mutate_place_ref(pref, |v| match v {
                Value::Vec(vec) => Ok(vec.pop()),
                other => Err(Trap::with_span(
                    TrapKind::Custom,
                    format!("Vec.pop expected Vec, got `{other}`"),
                    span.clone(),
                )),
            })?;
            Ok(EvalOutcome::Return(Value::Option(popped.map(Box::new))))
        }
        "at" => {
            let idx = value_to_usize(
                args.get(1).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing index", span.clone())
                })?,
                Some(span),
            )?;
            let Some(Value::Vec(vec)) = args.first() else {
                return Err(Trap::with_span(
                    TrapKind::Custom,
                    "Vec.at expected Vec",
                    span.clone(),
                ));
            };
            let elem = vec.get(idx).cloned().ok_or_else(|| {
                Trap::with_span(
                    TrapKind::OutOfBounds,
                    format!("Vec.at index {idx} out of bounds (len {})", vec.len()),
                    span.clone(),
                )
            })?;
            let pref = interp.alloc_snapshot(elem);
            Ok(EvalOutcome::Return(Value::PlaceRef(pref)))
        }
        "at_mut" => {
            let pref = expect_inout_place(&inout_places, 0, "Vec.at_mut", span)?;
            let idx = value_to_usize(
                args.get(1).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing index", span.clone())
                })?,
                Some(span),
            )?;
            let len = match interp.read_place_ref(pref)? {
                Value::Vec(v) => v.len(),
                other => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("Vec.at_mut expected Vec, got `{other}`"),
                        span.clone(),
                    ))
                }
            };
            if idx >= len {
                return Err(Trap::with_span(
                    TrapKind::OutOfBounds,
                    format!("Vec.at_mut index {idx} out of bounds (len {len})"),
                    span.clone(),
                ));
            }
            let mut projs = pref.projections.clone();
            projs.push(RuntimeProj::Index(idx));
            Ok(EvalOutcome::Return(Value::PlaceRef(PlaceRef {
                frame_id: pref.frame_id,
                local: pref.local,
                projections: projs,
                is_mut: true,
            })))
        }
        "take_at" => {
            let pref = expect_inout_place(&inout_places, 0, "Vec.take_at", span)?;
            let idx = value_to_usize(
                args.get(1).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "missing index", span.clone())
                })?,
                Some(span),
            )?;
            let taken = interp.mutate_place_ref(pref, |v| match v {
                Value::Vec(vec) => {
                    if idx >= vec.len() {
                        Err(Trap::with_span(
                            TrapKind::OutOfBounds,
                            format!("Vec.take_at index {idx} out of bounds (len {})", vec.len()),
                            span.clone(),
                        ))
                    } else {
                        Ok(vec.remove(idx))
                    }
                }
                other => Err(Trap::with_span(
                    TrapKind::Custom,
                    format!("Vec.take_at expected Vec, got `{other}`"),
                    span.clone(),
                )),
            })?;
            Ok(EvalOutcome::Return(taken))
        }
        "swap" => {
            let pref = expect_inout_place(&inout_places, 0, "Vec.swap", span)?;
            let i = value_to_usize(
                args.get(1)
                    .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing i", span.clone()))?,
                Some(span),
            )?;
            let j = value_to_usize(
                args.get(2)
                    .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing j", span.clone()))?,
                Some(span),
            )?;
            interp.mutate_place_ref(pref, |v| match v {
                Value::Vec(vec) => {
                    if i >= vec.len() || j >= vec.len() {
                        Err(Trap::with_span(
                            TrapKind::OutOfBounds,
                            format!("Vec.swap({i}, {j}) out of bounds (len {})", vec.len()),
                            span.clone(),
                        ))
                    } else {
                        vec.swap(i, j);
                        Ok(())
                    }
                }
                other => Err(Trap::with_span(
                    TrapKind::Custom,
                    format!("Vec.swap expected Vec, got `{other}`"),
                    span.clone(),
                )),
            })?;
            Ok(EvalOutcome::Return(Value::Unit))
        }
        "clear" => {
            let pref = expect_inout_place(&inout_places, 0, "Vec.clear", span)?;
            interp.mutate_place_ref(pref, |v| match v {
                Value::Vec(vec) => {
                    vec.clear();
                    Ok(())
                }
                other => Err(Trap::with_span(
                    TrapKind::Custom,
                    format!("Vec.clear expected Vec, got `{other}`"),
                    span.clone(),
                )),
            })?;
            Ok(EvalOutcome::Return(Value::Unit))
        }
        "as_slice" => match args.into_iter().next() {
            Some(Value::Vec(vec)) => Ok(EvalOutcome::Return(Value::slice_from_vec(vec))),
            other => Err(Trap::with_span(
                TrapKind::Custom,
                format!("Vec.as_slice expected Vec, got {other:?}"),
                span.clone(),
            )),
        },
        "as_mut_slice" => {
            let pref = expect_inout_place(&inout_places, 0, "Vec.as_mut_slice", span)?.clone();
            let elems = match interp.read_place_ref(&pref)? {
                Value::Vec(vec) => vec,
                other => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("Vec.as_mut_slice expected Vec, got `{other}`"),
                        span.clone(),
                    ))
                }
            };
            let len = elems.len();
            Ok(EvalOutcome::Return(Value::Slice {
                elems,
                is_mut: true,
                backing: Some(Box::new(pref)),
                offset: 0,
                len,
            }))
        }
        "copy" => match args.into_iter().next() {
            Some(v @ Value::Vec(_)) => Ok(EvalOutcome::Return(v)),
            other => Err(Trap::with_span(
                TrapKind::Custom,
                format!("Vec.copy expected Vec, got {other:?}"),
                span.clone(),
            )),
        },
        _ => Err(Trap::with_span(
            TrapKind::Custom,
            format!("unknown Vec method `{method}`"),
            span.clone(),
        )),
    }
}

fn map_find_index(
    interp: &Interpreter,
    entries: &[(Value, Value)],
    key: &Value,
) -> Result<Option<usize>, Trap> {
    let key_prep = interp.prepare_for_structural_eq(key)?;
    for (idx, (k, _)) in entries.iter().enumerate() {
        let k_prep = interp.prepare_for_structural_eq(k)?;
        if k_prep.structural_eq(&key_prep) == Some(true) {
            return Ok(Some(idx));
        }
    }
    Ok(None)
}

fn eval_map_builtin(
    interp: &mut Interpreter,
    method: &str,
    mut args: Vec<Value>,
    inout_places: Vec<Option<PlaceRef>>,
    span: &Span,
) -> Result<EvalOutcome, Trap> {
    match method {
        "new" => Ok(EvalOutcome::Return(Value::Map(Vec::new()))),
        "len" => match args.first() {
            Some(Value::Map(m)) => Ok(EvalOutcome::Return(Value::Usize(m.len()))),
            other => Err(Trap::with_span(
                TrapKind::Custom,
                format!("Map.len expected Map, got {other:?}"),
                span.clone(),
            )),
        },
        "is_empty" => match args.first() {
            Some(Value::Map(m)) => Ok(EvalOutcome::Return(Value::Bool(m.is_empty()))),
            other => Err(Trap::with_span(
                TrapKind::Custom,
                format!("Map.is_empty expected Map, got {other:?}"),
                span.clone(),
            )),
        },
        "contains" => {
            let Some(Value::Map(m)) = args.first() else {
                return Err(Trap::with_span(
                    TrapKind::Custom,
                    "Map.contains expected Map",
                    span.clone(),
                ));
            };
            let key = args.get(1).ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "Map.contains missing key", span.clone())
            })?;
            let found = map_find_index(interp, m, key)?.is_some();
            Ok(EvalOutcome::Return(Value::Bool(found)))
        }
        "get" => {
            let Some(Value::Map(m)) = args.first() else {
                return Err(Trap::with_span(
                    TrapKind::Custom,
                    "Map.get expected Map",
                    span.clone(),
                ));
            };
            let key = args.get(1).ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "Map.get missing key", span.clone())
            })?;
            if let Some(idx) = map_find_index(interp, m, key)? {
                let val = m[idx].1.clone();
                let pref = interp.alloc_snapshot(val);
                Ok(EvalOutcome::Return(Value::Option(Some(Box::new(
                    Value::PlaceRef(pref),
                )))))
            } else {
                Ok(EvalOutcome::Return(Value::Option(None)))
            }
        }
        "insert" => {
            let pref = expect_inout_place(&inout_places, 0, "Map.insert", span)?;
            let val = args.pop().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "Map.insert missing value", span.clone())
            })?;
            let key = args.pop().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "Map.insert missing key", span.clone())
            })?;
            let cur_entries = match interp.read_place_ref(pref)? {
                Value::Map(entries) => entries,
                other => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("Map.insert expected Map, got `{other}`"),
                        span.clone(),
                    ))
                }
            };
            let existing_idx = map_find_index(interp, &cur_entries, &key)?;
            let old = interp.mutate_place_ref(pref, |m| match m {
                Value::Map(entries) => {
                    if let Some(idx) = existing_idx {
                        let old = std::mem::replace(&mut entries[idx].1, val);
                        Ok(Some(old))
                    } else {
                        entries.push((key, val));
                        Ok(None)
                    }
                }
                _ => Err(Trap::with_span(
                    TrapKind::Custom,
                    "expected Map",
                    span.clone(),
                )),
            })?;
            Ok(EvalOutcome::Return(Value::Option(old.map(Box::new))))
        }
        "remove" => {
            let pref = expect_inout_place(&inout_places, 0, "Map.remove", span)?;
            let key = args.get(1).cloned().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "Map.remove missing key", span.clone())
            })?;
            let cur_entries = match interp.read_place_ref(pref)? {
                Value::Map(entries) => entries,
                other => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("Map.remove expected Map, got `{other}`"),
                        span.clone(),
                    ))
                }
            };
            let existing_idx = map_find_index(interp, &cur_entries, &key)?;
            let removed = if let Some(idx) = existing_idx {
                interp.mutate_place_ref(pref, |m| match m {
                    Value::Map(entries) => Ok(Some(entries.remove(idx).1)),
                    _ => Err(Trap::with_span(
                        TrapKind::Custom,
                        "expected Map",
                        span.clone(),
                    )),
                })?
            } else {
                None
            };
            Ok(EvalOutcome::Return(Value::Option(removed.map(Box::new))))
        }
        "copy" => match args.into_iter().next() {
            Some(v @ Value::Map(_)) => Ok(EvalOutcome::Return(v)),
            other => Err(Trap::with_span(
                TrapKind::Custom,
                format!("Map.copy expected Map, got {other:?}"),
                span.clone(),
            )),
        },
        _ => Err(Trap::with_span(
            TrapKind::Custom,
            format!("unknown Map method `{method}`"),
            span.clone(),
        )),
    }
}

fn eval_shared_builtin(
    interp: &mut Interpreter,
    method: &str,
    mut args: Vec<Value>,
    span: &Span,
) -> Result<EvalOutcome, Trap> {
    match method {
        "new" | "try_new" => {
            let val = args.pop().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "Shared.new missing value", span.clone())
            })?;
            Ok(EvalOutcome::Return(Value::Shared(Box::new(val))))
        }
        "get" => match args.into_iter().next() {
            Some(Value::Shared(inner)) => {
                let pref = interp.alloc_snapshot(*inner);
                Ok(EvalOutcome::Return(Value::PlaceRef(pref)))
            }
            other => Err(Trap::with_span(
                TrapKind::Custom,
                format!("Shared.get expected Shared, got {other:?}"),
                span.clone(),
            )),
        },
        "update" => {
            let closure = args.pop().ok_or_else(|| {
                Trap::with_span(
                    TrapKind::Custom,
                    "Shared.update missing closure",
                    span.clone(),
                )
            })?;
            let shared_val = args.pop().ok_or_else(|| {
                Trap::with_span(
                    TrapKind::Custom,
                    "Shared.update missing Shared",
                    span.clone(),
                )
            })?;
            let Value::Shared(inner) = shared_val else {
                return Err(Trap::with_span(
                    TrapKind::Custom,
                    format!("Shared.update expected Shared, got `{shared_val}`"),
                    span.clone(),
                ));
            };
            let (outcome, updated_args) =
                interp.invoke_closure(closure, vec![*inner], vec![None])?;
            match outcome {
                EvalOutcome::Return(_) => {
                    let updated = updated_args.into_iter().next().ok_or_else(|| {
                        Trap::with_span(
                            TrapKind::Custom,
                            "Shared.update closure missing inout value",
                            span.clone(),
                        )
                    })?;
                    Ok(EvalOutcome::Return(Value::Shared(Box::new(updated))))
                }
                EvalOutcome::Fail(err) => Ok(EvalOutcome::Fail(err)),
            }
        }
        _ => Err(Trap::with_span(
            TrapKind::Custom,
            format!("unknown Shared method `{method}`"),
            span.clone(),
        )),
    }
}

fn value_type_name(v: &Value) -> String {
    match v {
        Value::Unit => "()".into(),
        Value::Bool(_) => "bool".into(),
        Value::Char(_) => "char".into(),
        Value::I8(_) => "i8".into(),
        Value::I16(_) => "i16".into(),
        Value::I32(_) => "i32".into(),
        Value::I64(_) => "i64".into(),
        Value::Isize(_) => "isize".into(),
        Value::U8(_) => "u8".into(),
        Value::U16(_) => "u16".into(),
        Value::U32(_) => "u32".into(),
        Value::U64(_) => "u64".into(),
        Value::Usize(_) => "usize".into(),
        Value::F32(_) => "f32".into(),
        Value::F64(_) => "f64".into(),
        Value::Str(_) => "String".into(),
        Value::Struct { type_name, .. } => type_name.clone(),
        Value::Enum { enum_name, .. } => enum_name.clone(),
        _ => String::new(),
    }
}

fn extract_handle(v: Option<&Value>, span: &Span) -> Result<(u64, usize, u64), Trap> {
    match v {
        Some(Value::Handle {
            store_id,
            index,
            generation,
            ..
        }) => Ok((*store_id, *index, *generation)),
        other => Err(Trap::with_span(
            TrapKind::Custom,
            format!("expected Handle, got {other:?}"),
            span.clone(),
        )),
    }
}

fn eval_store_builtin(
    interp: &mut Interpreter,
    method: &str,
    mut args: Vec<Value>,
    inout_places: Vec<Option<PlaceRef>>,
    span: &Span,
) -> Result<EvalOutcome, Trap> {
    match method {
        "new" => Ok(EvalOutcome::Return(Value::new_store())),
        "len" => {
            let len = args.first().and_then(Value::store_len).ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "Store.len expected Store", span.clone())
            })?;
            Ok(EvalOutcome::Return(Value::Usize(len)))
        }
        "is_empty" => {
            let empty = args
                .first()
                .and_then(Value::store_is_empty)
                .ok_or_else(|| {
                    Trap::with_span(
                        TrapKind::Custom,
                        "Store.is_empty expected Store",
                        span.clone(),
                    )
                })?;
            Ok(EvalOutcome::Return(Value::Bool(empty)))
        }
        "insert" => {
            let pref = expect_inout_place(&inout_places, 0, "Store.insert", span)?;
            let elem = args.pop().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "Store.insert missing value", span.clone())
            })?;
            let type_name = value_type_name(&elem);
            let handle = interp.mutate_place_ref(pref, |v| {
                v.store_insert(type_name, elem).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "Store.insert failed", span.clone())
                })
            })?;
            Ok(EvalOutcome::Return(handle))
        }
        "get" => {
            let store = args
                .first()
                .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing Store", span.clone()))?;
            let (sid, idx, gen) = extract_handle(args.get(1), span)?;
            if let Some(found) = store.store_get(sid, idx, gen).cloned() {
                let pref = interp.alloc_snapshot(found);
                Ok(EvalOutcome::Return(Value::Option(Some(Box::new(
                    Value::PlaceRef(pref),
                )))))
            } else {
                Ok(EvalOutcome::Return(Value::Option(None)))
            }
        }
        "get_mut" => {
            let pref = expect_inout_place(&inout_places, 0, "Store.get_mut", span)?;
            let (sid, idx, gen) = extract_handle(args.get(1), span)?;
            let found = match interp.read_place_ref(pref)? {
                ref store @ Value::Store { .. } => store.store_get(sid, idx, gen).is_some(),
                other => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("Store.get_mut expected Store, got `{other}`"),
                        span.clone(),
                    ))
                }
            };
            if found {
                let mut projs = pref.projections.clone();
                projs.push(RuntimeProj::StoreSlot {
                    index: idx,
                    generation: gen,
                });
                Ok(EvalOutcome::Return(Value::Option(Some(Box::new(
                    Value::PlaceRef(PlaceRef {
                        frame_id: pref.frame_id,
                        local: pref.local,
                        projections: projs,
                        is_mut: true,
                    }),
                )))))
            } else {
                Ok(EvalOutcome::Return(Value::Option(None)))
            }
        }
        "contains" => {
            let store = args
                .first()
                .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing Store", span.clone()))?;
            let (sid, idx, gen) = extract_handle(args.get(1), span)?;
            Ok(EvalOutcome::Return(Value::Bool(
                store.store_contains(sid, idx, gen),
            )))
        }
        "remove" => {
            let pref = expect_inout_place(&inout_places, 0, "Store.remove", span)?;
            let (sid, idx, gen) = extract_handle(args.get(1), span)?;
            let removed = interp.mutate_place_ref(pref, |v| {
                if !matches!(v, Value::Store { .. }) {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        "Store.remove expected Store",
                        span.clone(),
                    ));
                }
                Ok(v.store_remove(sid, idx, gen))
            })?;
            Ok(EvalOutcome::Return(Value::Option(removed.map(Box::new))))
        }
        "handles" => {
            let store = args
                .first()
                .ok_or_else(|| Trap::with_span(TrapKind::Custom, "missing Store", span.clone()))?;
            let type_name = match store {
                Value::Store { slots, .. } => slots
                    .iter()
                    .find_map(|s| s.value.as_ref().map(value_type_name))
                    .unwrap_or_default(),
                other => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("Store.handles expected Store, got `{other}`"),
                        span.clone(),
                    ))
                }
            };
            let handles = store.store_handles(&type_name).unwrap_or_default();
            Ok(EvalOutcome::Return(Value::Vec(handles)))
        }
        _ => Err(Trap::with_span(
            TrapKind::Custom,
            format!("unknown Store method `{method}`"),
            span.clone(),
        )),
    }
}

fn eval_atomic_builtin(
    interp: &mut Interpreter,
    method: &str,
    mut args: Vec<Value>,
    span: &Span,
) -> Result<EvalOutcome, Trap> {
    match method {
        "new" => {
            let v = args.pop().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "Atomic.new missing value", span.clone())
            })?;
            let cell_id = interp.atomics.len();
            interp.atomics.push(v);
            Ok(EvalOutcome::Return(Value::Atomic(cell_id)))
        }
        "load" => match args.first() {
            Some(Value::Atomic(cell_id)) => {
                let v = interp.atomics.get(*cell_id).cloned().ok_or_else(|| {
                    Trap::with_span(
                        TrapKind::Custom,
                        format!("invalid Atomic cell #{cell_id}"),
                        span.clone(),
                    )
                })?;
                Ok(EvalOutcome::Return(v))
            }
            other => Err(Trap::with_span(
                TrapKind::Custom,
                format!("Atomic.load expected Atomic, got {other:?}"),
                span.clone(),
            )),
        },
        "store" => {
            let new_val = args.get(1).cloned().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "Atomic.store missing value", span.clone())
            })?;
            let Some(Value::Atomic(cell_id)) = args.first() else {
                return Err(Trap::with_span(
                    TrapKind::Custom,
                    "Atomic.store expected Atomic",
                    span.clone(),
                ));
            };
            let slot = interp.atomics.get_mut(*cell_id).ok_or_else(|| {
                Trap::with_span(
                    TrapKind::Custom,
                    format!("invalid Atomic cell #{cell_id}"),
                    span.clone(),
                )
            })?;
            *slot = new_val;
            Ok(EvalOutcome::Return(Value::Unit))
        }
        "fetch_add" => {
            let delta = args.get(1).cloned().ok_or_else(|| {
                Trap::with_span(
                    TrapKind::Custom,
                    "Atomic.fetch_add missing delta",
                    span.clone(),
                )
            })?;
            let Some(Value::Atomic(cell_id)) = args.first() else {
                return Err(Trap::with_span(
                    TrapKind::Custom,
                    "Atomic.fetch_add expected Atomic",
                    span.clone(),
                ));
            };
            let old = interp.atomics.get(*cell_id).cloned().ok_or_else(|| {
                Trap::with_span(
                    TrapKind::Custom,
                    format!("invalid Atomic cell #{cell_id}"),
                    span.clone(),
                )
            })?;
            let next = eval_checked_add(&old, &delta, span)?;
            interp.atomics[*cell_id] = next;
            Ok(EvalOutcome::Return(old))
        }
        _ => Err(Trap::with_span(
            TrapKind::Custom,
            format!("unknown Atomic method `{method}`"),
            span.clone(),
        )),
    }
}

pub(crate) fn eval_checked_add(lhs: &Value, rhs: &Value, span: &Span) -> Result<Value, Trap> {
    let overflow = || {
        Trap::with_span(
            TrapKind::Overflow,
            "integer addition overflow",
            span.clone(),
        )
    };
    Ok(match (lhs, rhs) {
        (Value::I8(a), Value::I8(b)) => Value::I8(a.checked_add(*b).ok_or_else(overflow)?),
        (Value::I16(a), Value::I16(b)) => Value::I16(a.checked_add(*b).ok_or_else(overflow)?),
        (Value::I32(a), Value::I32(b)) => Value::I32(a.checked_add(*b).ok_or_else(overflow)?),
        (Value::I64(a), Value::I64(b)) => Value::I64(a.checked_add(*b).ok_or_else(overflow)?),
        (Value::Isize(a), Value::Isize(b)) => Value::Isize(a.checked_add(*b).ok_or_else(overflow)?),
        (Value::U8(a), Value::U8(b)) => Value::U8(a.checked_add(*b).ok_or_else(overflow)?),
        (Value::U16(a), Value::U16(b)) => Value::U16(a.checked_add(*b).ok_or_else(overflow)?),
        (Value::U32(a), Value::U32(b)) => Value::U32(a.checked_add(*b).ok_or_else(overflow)?),
        (Value::U64(a), Value::U64(b)) => Value::U64(a.checked_add(*b).ok_or_else(overflow)?),
        (Value::Usize(a), Value::Usize(b)) => Value::Usize(a.checked_add(*b).ok_or_else(overflow)?),
        (Value::F32(a), Value::F32(b)) => Value::F32(a + b),
        (Value::F64(a), Value::F64(b)) => Value::F64(a + b),
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("cannot add `{lhs}` and `{rhs}`"),
                span.clone(),
            ))
        }
    })
}

fn eval_ui_builtin(method: &str, mut args: Vec<Value>, span: &Span) -> Result<EvalOutcome, Trap> {
    let node = match method {
        "text" => ViewNode::Text {
            content: expect_str(args.first(), span)?,
        },
        "vstack" | "hstack" => {
            let children_val = args.pop().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "missing children", span.clone())
            })?;
            let gap = match args.first() {
                Some(Value::U32(g)) => *g,
                other => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("expected u32 gap, got {other:?}"),
                        span.clone(),
                    ))
                }
            };
            let children = match children_val {
                Value::Vec(vs) => vs
                    .into_iter()
                    .map(|v| match v {
                        Value::View(n) => Ok(n),
                        other => Err(Trap::with_span(
                            TrapKind::Custom,
                            format!("expected View child, got `{other}`"),
                            span.clone(),
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                other => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("expected Vec<View>, got `{other}`"),
                        span.clone(),
                    ))
                }
            };
            if method == "vstack" {
                ViewNode::VStack { gap, children }
            } else {
                ViewNode::HStack { gap, children }
            }
        }
        "button" => {
            let on_click = args.pop().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "missing on_click", span.clone())
            })?;
            let label = expect_str(args.first(), span)?;
            ViewNode::Button {
                label,
                on_click: Box::new(on_click),
            }
        }
        "input" => {
            let on_change = args.pop().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "missing on_change", span.clone())
            })?;
            let value = expect_str(args.first(), span)?;
            ViewNode::Input {
                value,
                on_change: Box::new(on_change),
            }
        }
        "checkbox" => {
            let on_toggle = args.pop().ok_or_else(|| {
                Trap::with_span(TrapKind::Custom, "missing on_toggle", span.clone())
            })?;
            let checked = expect_bool(args.first(), span)?;
            ViewNode::Checkbox {
                checked,
                on_toggle: Box::new(on_toggle),
            }
        }
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("unknown ui.{method}"),
                span.clone(),
            ))
        }
    };
    Ok(EvalOutcome::Return(Value::View(node)))
}

fn expect_inout_place<'a>(
    inout_places: &'a [Option<PlaceRef>],
    idx: usize,
    op: &str,
    span: &Span,
) -> Result<&'a PlaceRef, Trap> {
    inout_places
        .get(idx)
        .and_then(|p| p.as_ref())
        .ok_or_else(|| {
            Trap::with_span(
                TrapKind::Custom,
                format!("{op} requires inout place for argument {idx}"),
                span.clone(),
            )
        })
}

fn expect_bool(v: Option<&Value>, span: &Span) -> Result<bool, Trap> {
    match v {
        Some(Value::Bool(b)) => Ok(*b),
        other => Err(Trap::with_span(
            TrapKind::Custom,
            format!("expected bool, got {other:?}"),
            span.clone(),
        )),
    }
}

fn expect_str(v: Option<&Value>, span: &Span) -> Result<String, Trap> {
    match v {
        Some(Value::Str(s)) => Ok(s.clone()),
        other => Err(Trap::with_span(
            TrapKind::Custom,
            format!("expected str/String, got {other:?}"),
            span.clone(),
        )),
    }
}

fn align_up(offset: usize, align: usize) -> usize {
    let a = align.max(1);
    let rem = offset % a;
    if rem == 0 {
        offset
    } else {
        offset + (a - rem)
    }
}

fn type_name_size_and_align(program: &MirProgram, type_name: &str) -> (usize, usize) {
    let ptr = std::mem::size_of::<usize>();
    match type_name.trim() {
        "()" | "Never" => (0, 1),
        "u8" | "i8" | "bool" => (1, 1),
        "u16" | "i16" => (2, 2),
        "u32" | "i32" | "f32" | "char" => (4, 4),
        "u64" | "i64" | "f64" => (8, 8),
        "usize" | "isize" => (ptr, ptr),
        "str" | "Slice" | "MutSlice" | "StaticSlice" => (2 * ptr, ptr),
        "String" | "Vec" | "Map" | "Shared" | "Store" | "Handle" | "Signal" | "View" | "Ref"
        | "MutRef" | "Ptr" | "MutPtr" | "Mmio" => (ptr, ptr),
        other => {
            let mut visiting = HashSet::new();
            struct_or_enum_size_and_align(program, other, &mut visiting)
        }
    }
}

fn struct_or_enum_size_and_align(
    program: &MirProgram,
    name: &str,
    visiting: &mut HashSet<String>,
) -> (usize, usize) {
    if !visiting.insert(name.to_string()) {
        return (std::mem::size_of::<usize>(), std::mem::align_of::<usize>());
    }
    let res = if let Some(sdef) = program.structs.get(name) {
        let mut offset = 0usize;
        let mut max_align = 1usize;
        for (_, fty) in &sdef.fields {
            let (fs, fa) = ty_size_and_align(program, fty, visiting);
            let fa = fa.max(1);
            offset = align_up(offset, fa) + fs;
            max_align = max_align.max(fa);
        }
        (align_up(offset, max_align), max_align)
    } else if let Some(variants) = program.enums.get(name) {
        if variants.len() <= 256 {
            (1, 1)
        } else {
            (4, 4)
        }
    } else {
        (std::mem::size_of::<usize>(), std::mem::align_of::<usize>())
    };
    visiting.remove(name);
    res
}

fn ty_size_and_align(
    program: &MirProgram,
    ty: &Ty,
    visiting: &mut HashSet<String>,
) -> (usize, usize) {
    let ptr = std::mem::size_of::<usize>();
    match ty {
        Ty::Prim(PrimTy::Unit) | Ty::Prim(PrimTy::Never) => (0, 1),
        Ty::Prim(PrimTy::U8 | PrimTy::I8 | PrimTy::Bool) => (1, 1),
        Ty::Prim(PrimTy::U16 | PrimTy::I16) => (2, 2),
        Ty::Prim(PrimTy::U32 | PrimTy::I32 | PrimTy::F32 | PrimTy::Char) => (4, 4),
        Ty::Prim(PrimTy::U64 | PrimTy::I64 | PrimTy::F64) => (8, 8),
        Ty::Prim(PrimTy::Usize | PrimTy::Isize) => (ptr, ptr),
        Ty::Prim(PrimTy::Str | PrimTy::StaticStr) | Ty::StrLit => (2 * ptr, ptr),
        Ty::Prim(PrimTy::String) => (ptr, ptr),
        Ty::IntVar => (8, 8),
        Ty::FloatVar => (8, 8),
        Ty::Array(elem, len) => {
            let (s, a) = ty_size_and_align(program, elem, visiting);
            (align_up(s, a.max(1)) * len, a.max(1))
        }
        Ty::Tuple(elems) => {
            let mut offset = 0usize;
            let mut max_align = 1usize;
            for et in elems {
                let (es, ea) = ty_size_and_align(program, et, visiting);
                let ea = ea.max(1);
                offset = align_up(offset, ea) + es;
                max_align = max_align.max(ea);
            }
            (align_up(offset, max_align), max_align)
        }
        Ty::Named { name, args } => match name.as_str() {
            "Volatile" | "Atomic" if args.len() == 1 => {
                ty_size_and_align(program, &args[0], visiting)
            }
            "Slice" | "MutSlice" | "StaticSlice" => (2 * ptr, ptr),
            "Ref" | "MutRef" | "Ptr" | "MutPtr" | "Mmio" | "Shared" | "Vec" | "Map" | "Store"
            | "Handle" | "Signal" | "View" => (ptr, ptr),
            "Option" if args.len() == 1 => {
                let (ps, pa) = ty_size_and_align(program, &args[0], visiting);
                let align = pa.max(1);
                (align_up(1, align) + ps, align)
            }
            other => struct_or_enum_size_and_align(program, other, visiting),
        },
        Ty::Range(inner) => {
            let (es, ea) = ty_size_and_align(program, inner, visiting);
            let ea = ea.max(1);
            (align_up(es, ea) * 2, ea)
        }
        Ty::Fn { .. } => (ptr, ptr),
        Ty::TypeParam(_) | Ty::ErrorUnion(_) | Ty::Error => (ptr, ptr),
    }
}
