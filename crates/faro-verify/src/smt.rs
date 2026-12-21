use faro_mir::{
    BasicBlock, BlockId, ContractKind, LocalId, MatchTestKind, MirCallee, MirConst, MirFn, MirFnId,
    MirProgram, MirStmt, Operand, Place, Projection, Rvalue, Terminator,
};
use faro_syntax::ast::{BinaryOp, UnaryOp};
use faro_types::ty::{PrimTy, Ty};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt::Write as _;
use std::io::{ErrorKind, Write};
use std::process::{Command, Stdio};
use std::time::Instant;

const MAX_DAG_PATHS: usize = 512;
const MAX_INLINE_DEPTH: usize = 4;

/// Verification outcome produced by Tier 3 SMT solving for a `@verify` function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SmtStatus {
    Proved,
    Counterexample(String),
    Unknown(String),
    SolverUnavailable,
}

/// Detailed Tier 3 SMT verification report for a single MIR function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmtFnReport {
    pub fn_id: MirFnId,
    pub fn_name: String,
    pub module: String,
    pub status: SmtStatus,
    pub obligations_checked: usize,
    pub smt2_script: String,
    pub elapsed_ms: u64,
}

/// Returns `true` if a `z3` binary can be invoked via `PATH` or `/opt/homebrew/bin/z3`.
pub fn z3_available() -> bool {
    resolve_z3_binary().is_some()
}

fn resolve_z3_binary() -> Option<&'static str> {
    for candidate in ["z3", "/opt/homebrew/bin/z3"] {
        if let Ok(out) = Command::new(candidate).arg("--version").output() {
            if out.status.success() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Attempts to prove all contracts and safety obligations of `fn_id` using Z3.
pub fn prove_fn_tier3(program: &MirProgram, fn_id: MirFnId, timeout_ms: u64) -> SmtFnReport {
    let start = Instant::now();
    let Some(func) = program.get_fn(fn_id) else {
        return SmtFnReport {
            fn_id,
            fn_name: format!("{fn_id}"),
            module: String::new(),
            status: SmtStatus::Unknown(format!("missing function {fn_id}")),
            obligations_checked: 0,
            smt2_script: String::new(),
            elapsed_ms: start.elapsed().as_millis() as u64,
        };
    };

    let fn_name = match &func.owner {
        Some(owner) => format!("{owner}.{}", func.name),
        None => func.name.clone(),
    };
    let module = func.module_id.clone();

    let (decls, obligations, error_reason) = match build_function_vcs(program, func) {
        Ok((decls, obligations)) => (decls, obligations, None),
        Err(reason) => (Vec::new(), Vec::new(), Some(reason)),
    };

    if let Some(reason) = error_reason {
        return SmtFnReport {
            fn_id,
            fn_name,
            module,
            status: SmtStatus::Unknown(reason),
            obligations_checked: 0,
            smt2_script: String::new(),
            elapsed_ms: start.elapsed().as_millis() as u64,
        };
    }

    let script = render_smt2_script(&decls, &obligations);
    let obligations_checked = obligations.len();

    let Some(z3_bin) = resolve_z3_binary() else {
        return SmtFnReport {
            fn_id,
            fn_name,
            module,
            status: SmtStatus::SolverUnavailable,
            obligations_checked,
            smt2_script: script,
            elapsed_ms: start.elapsed().as_millis() as u64,
        };
    };

    let status = if obligations.is_empty() {
        SmtStatus::Proved
    } else {
        run_z3_obligations(z3_bin, &decls, &obligations, &script, timeout_ms)
    };

    SmtFnReport {
        fn_id,
        fn_name,
        module,
        status,
        obligations_checked,
        smt2_script: script,
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

/// Runs Tier 3 SMT verification on every `@verify` function in `program`.
pub fn prove_workspace_tier3(program: &MirProgram, timeout_ms: u64) -> Vec<SmtFnReport> {
    program
        .fns
        .iter()
        .filter(|f| f.is_verify && !f.is_closure)
        .map(|f| prove_fn_tier3(program, f.id, timeout_ms))
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SmtSort {
    Int,
    Bool,
    Array(Box<SmtSort>, Box<SmtSort>),
}

impl SmtSort {
    fn render(&self) -> String {
        match self {
            SmtSort::Int => "Int".to_string(),
            SmtSort::Bool => "Bool".to_string(),
            SmtSort::Array(k, v) => format!("(Array {} {})", k.render(), v.render()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SmtExpr {
    Bool(bool),
    Int(i128),
    Var(String),
    Not(Box<SmtExpr>),
    And(Vec<SmtExpr>),
    Or(Vec<SmtExpr>),
    Implies(Box<SmtExpr>, Box<SmtExpr>),
    Ite(Box<SmtExpr>, Box<SmtExpr>, Box<SmtExpr>),
    Eq(Box<SmtExpr>, Box<SmtExpr>),
    Ne(Box<SmtExpr>, Box<SmtExpr>),
    Lt(Box<SmtExpr>, Box<SmtExpr>),
    Le(Box<SmtExpr>, Box<SmtExpr>),
    Gt(Box<SmtExpr>, Box<SmtExpr>),
    Ge(Box<SmtExpr>, Box<SmtExpr>),
    Neg(Box<SmtExpr>),
    Add(Box<SmtExpr>, Box<SmtExpr>),
    Sub(Box<SmtExpr>, Box<SmtExpr>),
    Mul(Box<SmtExpr>, Box<SmtExpr>),
    Div(Box<SmtExpr>, Box<SmtExpr>),
    Mod(Box<SmtExpr>, Box<SmtExpr>),
    Select(Box<SmtExpr>, Box<SmtExpr>),
    Store(Box<SmtExpr>, Box<SmtExpr>, Box<SmtExpr>),
    Forall { var: String, body: Box<SmtExpr> },
    Exists { var: String, body: Box<SmtExpr> },
}

impl SmtExpr {
    fn not(inner: SmtExpr) -> SmtExpr {
        match inner {
            SmtExpr::Bool(b) => SmtExpr::Bool(!b),
            SmtExpr::Not(x) => *x,
            other => SmtExpr::Not(Box::new(other)),
        }
    }

    fn and(items: Vec<SmtExpr>) -> SmtExpr {
        let mut flat = Vec::with_capacity(items.len());
        for item in items {
            match item {
                SmtExpr::Bool(true) => {}
                SmtExpr::Bool(false) => return SmtExpr::Bool(false),
                SmtExpr::And(sub) => flat.extend(sub),
                other => flat.push(other),
            }
        }
        match flat.len() {
            0 => SmtExpr::Bool(true),
            1 => flat.pop().expect("len 1"),
            _ => SmtExpr::And(flat),
        }
    }

    fn or(items: Vec<SmtExpr>) -> SmtExpr {
        let mut flat = Vec::with_capacity(items.len());
        for item in items {
            match item {
                SmtExpr::Bool(false) => {}
                SmtExpr::Bool(true) => return SmtExpr::Bool(true),
                SmtExpr::Or(sub) => flat.extend(sub),
                other => flat.push(other),
            }
        }
        match flat.len() {
            0 => SmtExpr::Bool(false),
            1 => flat.pop().expect("len 1"),
            _ => SmtExpr::Or(flat),
        }
    }

    fn implies(lhs: SmtExpr, rhs: SmtExpr) -> SmtExpr {
        match (&lhs, &rhs) {
            (SmtExpr::Bool(false), _) | (_, SmtExpr::Bool(true)) => SmtExpr::Bool(true),
            (SmtExpr::Bool(true), _) => rhs,
            (_, SmtExpr::Bool(false)) => SmtExpr::not(lhs),
            _ => SmtExpr::Implies(Box::new(lhs), Box::new(rhs)),
        }
    }

    fn ite(cond: SmtExpr, then_e: SmtExpr, else_e: SmtExpr) -> SmtExpr {
        match cond {
            SmtExpr::Bool(true) => then_e,
            SmtExpr::Bool(false) => else_e,
            _ if then_e == else_e => then_e,
            _ => SmtExpr::Ite(Box::new(cond), Box::new(then_e), Box::new(else_e)),
        }
    }

    fn uses_nonlinear(&self) -> bool {
        match self {
            SmtExpr::Bool(_) | SmtExpr::Int(_) | SmtExpr::Var(_) => false,
            SmtExpr::Not(x) | SmtExpr::Neg(x) => x.uses_nonlinear(),
            SmtExpr::And(xs) | SmtExpr::Or(xs) => xs.iter().any(Self::uses_nonlinear),
            SmtExpr::Implies(a, b)
            | SmtExpr::Eq(a, b)
            | SmtExpr::Ne(a, b)
            | SmtExpr::Lt(a, b)
            | SmtExpr::Le(a, b)
            | SmtExpr::Gt(a, b)
            | SmtExpr::Ge(a, b)
            | SmtExpr::Add(a, b)
            | SmtExpr::Sub(a, b)
            | SmtExpr::Select(a, b) => a.uses_nonlinear() || b.uses_nonlinear(),
            SmtExpr::Mul(a, b) => {
                (!matches!(**a, SmtExpr::Int(_)) && !matches!(**b, SmtExpr::Int(_)))
                    || a.uses_nonlinear()
                    || b.uses_nonlinear()
            }
            SmtExpr::Div(_, _) | SmtExpr::Mod(_, _) => true,
            SmtExpr::Ite(a, b, c) | SmtExpr::Store(a, b, c) => {
                a.uses_nonlinear() || b.uses_nonlinear() || c.uses_nonlinear()
            }
            SmtExpr::Forall { body, .. } | SmtExpr::Exists { body, .. } => body.uses_nonlinear(),
        }
    }

    fn render(&self) -> String {
        match self {
            SmtExpr::Bool(true) => "true".to_string(),
            SmtExpr::Bool(false) => "false".to_string(),
            SmtExpr::Int(n) => {
                if *n < 0 {
                    format!("(- {})", n.unsigned_abs())
                } else {
                    n.to_string()
                }
            }
            SmtExpr::Var(name) => name.clone(),
            SmtExpr::Not(x) => format!("(not {})", x.render()),
            SmtExpr::And(xs) => render_nary("and", xs, "true"),
            SmtExpr::Or(xs) => render_nary("or", xs, "false"),
            SmtExpr::Implies(a, b) => format!("(=> {} {})", a.render(), b.render()),
            SmtExpr::Ite(c, t, e) => format!("(ite {} {} {})", c.render(), t.render(), e.render()),
            SmtExpr::Eq(a, b) => format!("(= {} {})", a.render(), b.render()),
            SmtExpr::Ne(a, b) => format!("(not (= {} {}))", a.render(), b.render()),
            SmtExpr::Lt(a, b) => format!("(< {} {})", a.render(), b.render()),
            SmtExpr::Le(a, b) => format!("(<= {} {})", a.render(), b.render()),
            SmtExpr::Gt(a, b) => format!("(> {} {})", a.render(), b.render()),
            SmtExpr::Ge(a, b) => format!("(>= {} {})", a.render(), b.render()),
            SmtExpr::Neg(x) => format!("(- {})", x.render()),
            SmtExpr::Add(a, b) => format!("(+ {} {})", a.render(), b.render()),
            SmtExpr::Sub(a, b) => format!("(- {} {})", a.render(), b.render()),
            SmtExpr::Mul(a, b) => format!("(* {} {})", a.render(), b.render()),
            SmtExpr::Div(a, b) => format!("(div {} {})", a.render(), b.render()),
            SmtExpr::Mod(a, b) => format!("(mod {} {})", a.render(), b.render()),
            SmtExpr::Select(a, i) => format!("(select {} {})", a.render(), i.render()),
            SmtExpr::Store(a, i, v) => {
                format!("(store {} {} {})", a.render(), i.render(), v.render())
            }
            SmtExpr::Forall { var, body } => {
                format!("(forall (({var} Int)) {})", body.render())
            }
            SmtExpr::Exists { var, body } => {
                format!("(exists (({var} Int)) {})", body.render())
            }
        }
    }
}

fn render_nary(op: &str, items: &[SmtExpr], empty_val: &str) -> String {
    if items.is_empty() {
        return empty_val.to_string();
    }
    let parts: Vec<String> = items.iter().map(SmtExpr::render).collect();
    format!("({op} {})", parts.join(" "))
}

#[derive(Debug, Clone)]
enum SmtVal {
    Int(SmtExpr),
    Bool(SmtExpr),
    Slice {
        len: SmtExpr,
        arr: SmtExpr,
        elem_is_bool: bool,
    },
    Option {
        is_some: SmtExpr,
        val: Box<SmtVal>,
    },
    Range {
        start: SmtExpr,
        end: SmtExpr,
    },
    Tuple(Vec<SmtVal>),
    Struct {
        type_name: String,
        fields: Vec<(String, SmtVal)>,
    },
    Closure {
        fn_id: MirFnId,
        captures: Vec<(String, SmtVal)>,
    },
    Unit,
}

impl SmtVal {
    fn as_int(&self) -> Result<SmtExpr, String> {
        match self {
            SmtVal::Int(e) => Ok(e.clone()),
            _ => Err("expected integer symbolic value".to_string()),
        }
    }

    fn as_bool(&self) -> Result<SmtExpr, String> {
        match self {
            SmtVal::Bool(e) => Ok(e.clone()),
            _ => Err("expected boolean symbolic value".to_string()),
        }
    }

    fn ite(cond: &SmtExpr, then_v: &SmtVal, else_v: &SmtVal) -> Result<SmtVal, String> {
        match (then_v, else_v) {
            (SmtVal::Int(a), SmtVal::Int(b)) => Ok(SmtVal::Int(SmtExpr::ite(
                cond.clone(),
                a.clone(),
                b.clone(),
            ))),
            (SmtVal::Bool(a), SmtVal::Bool(b)) => Ok(SmtVal::Bool(SmtExpr::ite(
                cond.clone(),
                a.clone(),
                b.clone(),
            ))),
            (
                SmtVal::Slice {
                    len: l1,
                    arr: a1,
                    elem_is_bool: b1,
                },
                SmtVal::Slice {
                    len: l2,
                    arr: a2,
                    elem_is_bool: b2,
                },
            ) if b1 == b2 => Ok(SmtVal::Slice {
                len: SmtExpr::ite(cond.clone(), l1.clone(), l2.clone()),
                arr: SmtExpr::ite(cond.clone(), a1.clone(), a2.clone()),
                elem_is_bool: *b1,
            }),
            (
                SmtVal::Option {
                    is_some: s1,
                    val: v1,
                },
                SmtVal::Option {
                    is_some: s2,
                    val: v2,
                },
            ) => Ok(SmtVal::Option {
                is_some: SmtExpr::ite(cond.clone(), s1.clone(), s2.clone()),
                val: Box::new(SmtVal::ite(cond, v1, v2)?),
            }),
            (SmtVal::Range { start: s1, end: e1 }, SmtVal::Range { start: s2, end: e2 }) => {
                Ok(SmtVal::Range {
                    start: SmtExpr::ite(cond.clone(), s1.clone(), s2.clone()),
                    end: SmtExpr::ite(cond.clone(), e1.clone(), e2.clone()),
                })
            }
            (SmtVal::Tuple(ts1), SmtVal::Tuple(ts2)) if ts1.len() == ts2.len() => {
                let mut merged = Vec::with_capacity(ts1.len());
                for (a, b) in ts1.iter().zip(ts2.iter()) {
                    merged.push(SmtVal::ite(cond, a, b)?);
                }
                Ok(SmtVal::Tuple(merged))
            }
            (
                SmtVal::Struct {
                    type_name: n1,
                    fields: fs1,
                },
                SmtVal::Struct {
                    type_name: n2,
                    fields: fs2,
                },
            ) if n1 == n2 && fs1.len() == fs2.len() => {
                let mut merged = Vec::with_capacity(fs1.len());
                for ((k1, v1), (_, v2)) in fs1.iter().zip(fs2.iter()) {
                    merged.push((k1.clone(), SmtVal::ite(cond, v1, v2)?));
                }
                Ok(SmtVal::Struct {
                    type_name: n1.clone(),
                    fields: merged,
                })
            }
            (SmtVal::Unit, SmtVal::Unit) => Ok(SmtVal::Unit),
            _ => Err("cannot merge incompatible symbolic values".to_string()),
        }
    }

    fn eq_expr(&self, other: &SmtVal) -> Result<SmtExpr, String> {
        match (self, other) {
            (SmtVal::Int(a), SmtVal::Int(b)) | (SmtVal::Bool(a), SmtVal::Bool(b)) => {
                Ok(SmtExpr::Eq(Box::new(a.clone()), Box::new(b.clone())))
            }
            (
                SmtVal::Option {
                    is_some: s1,
                    val: v1,
                },
                SmtVal::Option {
                    is_some: s2,
                    val: v2,
                },
            ) => Ok(SmtExpr::and(vec![
                SmtExpr::Eq(Box::new(s1.clone()), Box::new(s2.clone())),
                SmtExpr::implies(s1.clone(), v1.eq_expr(v2)?),
            ])),
            (SmtVal::Tuple(ts1), SmtVal::Tuple(ts2)) if ts1.len() == ts2.len() => {
                let mut eqs = Vec::with_capacity(ts1.len());
                for (a, b) in ts1.iter().zip(ts2.iter()) {
                    eqs.push(a.eq_expr(b)?);
                }
                Ok(SmtExpr::and(eqs))
            }
            (SmtVal::Unit, SmtVal::Unit) => Ok(SmtExpr::Bool(true)),
            _ => Err("equality on unsupported symbolic value kind".to_string()),
        }
    }
}

#[derive(Debug, Clone)]
enum SmtDecl {
    Const { name: String, sort: SmtSort },
    Axiom(SmtExpr),
}

#[derive(Debug, Clone)]
struct Obligation {
    label: String,
    vc: SmtExpr,
}

type SymEnv = BTreeMap<LocalId, SmtVal>;

struct SmtCtx<'a> {
    program: &'a MirProgram,
    decls: Vec<SmtDecl>,
    obligations: Vec<Obligation>,
    sym_counter: usize,
    quant_counter: usize,
}

impl<'a> SmtCtx<'a> {
    fn new(program: &'a MirProgram) -> Self {
        Self {
            program,
            decls: Vec::new(),
            obligations: Vec::new(),
            sym_counter: 0,
            quant_counter: 0,
        }
    }

    fn fresh_name(&mut self, prefix: &str) -> String {
        let sanitized: String = prefix
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let idx = self.sym_counter;
        self.sym_counter += 1;
        format!("{sanitized}_{idx}")
    }

    fn fresh_quant_var(&mut self) -> String {
        let idx = self.quant_counter;
        self.quant_counter += 1;
        format!("q_j{idx}")
    }

    fn declare_const(&mut self, name: String, sort: SmtSort) -> SmtExpr {
        self.decls.push(SmtDecl::Const {
            name: name.clone(),
            sort,
        });
        SmtExpr::Var(name)
    }

    fn add_axiom(&mut self, expr: SmtExpr) {
        if expr != SmtExpr::Bool(true) {
            self.decls.push(SmtDecl::Axiom(expr));
        }
    }

    fn push_obligation(&mut self, label: impl Into<String>, vc: SmtExpr) {
        self.obligations.push(Obligation {
            label: label.into(),
            vc,
        });
    }

    fn declare_sym_val(&mut self, prefix: &str, ty: &Ty) -> Result<SmtVal, String> {
        let ty = unwrap_ref_ty(ty);
        match ty {
            Ty::Prim(PrimTy::Bool) => {
                let name = self.fresh_name(prefix);
                let v = self.declare_const(name, SmtSort::Bool);
                Ok(SmtVal::Bool(v))
            }
            Ty::Prim(p) if is_signed_int_prim(*p) => {
                let name = self.fresh_name(prefix);
                let v = self.declare_const(name, SmtSort::Int);
                Ok(SmtVal::Int(v))
            }
            Ty::Prim(p) if is_unsigned_int_prim(*p) => {
                let name = self.fresh_name(prefix);
                let v = self.declare_const(name, SmtSort::Int);
                self.add_axiom(SmtExpr::Ge(Box::new(v.clone()), Box::new(SmtExpr::Int(0))));
                Ok(SmtVal::Int(v))
            }
            Ty::IntVar => {
                let name = self.fresh_name(prefix);
                let v = self.declare_const(name, SmtSort::Int);
                Ok(SmtVal::Int(v))
            }
            Ty::Prim(PrimTy::Unit) => Ok(SmtVal::Unit),
            Ty::Named { name, args }
                if matches!(name.as_str(), "Slice" | "MutSlice" | "StaticSlice" | "Vec") =>
            {
                let elem_ty = args
                    .first()
                    .ok_or_else(|| format!("collection `{name}` missing element type"))?;
                let len_name = self.fresh_name(&format!("{prefix}_len"));
                let len = self.declare_const(len_name, SmtSort::Int);
                self.add_axiom(SmtExpr::Ge(
                    Box::new(len.clone()),
                    Box::new(SmtExpr::Int(0)),
                ));
                let (arr, elem_is_bool) = self.declare_backing_array(prefix, elem_ty)?;
                Ok(SmtVal::Slice {
                    len,
                    arr,
                    elem_is_bool,
                })
            }
            Ty::Array(elem_ty, count) => {
                let (arr, elem_is_bool) = self.declare_backing_array(prefix, elem_ty)?;
                Ok(SmtVal::Slice {
                    len: SmtExpr::Int(*count as i128),
                    arr,
                    elem_is_bool,
                })
            }
            Ty::Named { name, args } if name == "Option" => {
                let inner_ty = args
                    .first()
                    .ok_or_else(|| "Option missing inner type".to_string())?;
                let flag_name = self.fresh_name(&format!("{prefix}_is_some"));
                let is_some = self.declare_const(flag_name, SmtSort::Bool);
                let inner = self.declare_sym_val(&format!("{prefix}_val"), inner_ty)?;
                Ok(SmtVal::Option {
                    is_some,
                    val: Box::new(inner),
                })
            }
            Ty::Range(inner) if is_int_ty(inner) => {
                let s_name = self.fresh_name(&format!("{prefix}_start"));
                let e_name = self.fresh_name(&format!("{prefix}_end"));
                let start = self.declare_const(s_name, SmtSort::Int);
                let end = self.declare_const(e_name, SmtSort::Int);
                if is_unsigned_ty(inner) {
                    self.add_axiom(SmtExpr::Ge(
                        Box::new(start.clone()),
                        Box::new(SmtExpr::Int(0)),
                    ));
                    self.add_axiom(SmtExpr::Ge(
                        Box::new(end.clone()),
                        Box::new(SmtExpr::Int(0)),
                    ));
                }
                Ok(SmtVal::Range { start, end })
            }
            Ty::Tuple(elems) => {
                let mut vals = Vec::with_capacity(elems.len());
                for (i, ety) in elems.iter().enumerate() {
                    vals.push(self.declare_sym_val(&format!("{prefix}_{i}"), ety)?);
                }
                Ok(SmtVal::Tuple(vals))
            }
            Ty::Named { name, .. } => {
                let Some(sdef) = self.program.structs.get(name) else {
                    return Err(format!("unsupported type `{}` in Tier 3 SMT", ty.display()));
                };
                if !sdef.invariants.is_empty() {
                    return Err(format!(
                        "struct `{name}` invariants are not yet supported in Tier 3 SMT"
                    ));
                }
                let mut fields = Vec::with_capacity(sdef.fields.len());
                for (fname, fty) in &sdef.fields {
                    let fval = self.declare_sym_val(&format!("{prefix}_{fname}"), fty)?;
                    fields.push((fname.clone(), fval));
                }
                Ok(SmtVal::Struct {
                    type_name: name.clone(),
                    fields,
                })
            }
            other => Err(format!(
                "unsupported type `{}` in Tier 3 SMT",
                other.display()
            )),
        }
    }

    fn declare_backing_array(
        &mut self,
        prefix: &str,
        elem_ty: &Ty,
    ) -> Result<(SmtExpr, bool), String> {
        let elem_ty = unwrap_ref_ty(elem_ty);
        let (elem_sort, elem_is_bool, elem_unsigned) = match elem_ty {
            Ty::Prim(PrimTy::Bool) => (SmtSort::Bool, true, false),
            Ty::Prim(p) if is_signed_int_prim(*p) => (SmtSort::Int, false, false),
            Ty::Prim(p) if is_unsigned_int_prim(*p) => (SmtSort::Int, false, true),
            Ty::IntVar => (SmtSort::Int, false, false),
            other => {
                return Err(format!(
                    "unsupported slice/array element type `{}` in Tier 3 SMT",
                    other.display()
                ));
            }
        };
        let arr_name = self.fresh_name(&format!("{prefix}_arr"));
        let arr = self.declare_const(
            arr_name,
            SmtSort::Array(Box::new(SmtSort::Int), Box::new(elem_sort)),
        );
        if elem_unsigned {
            let k = self.fresh_quant_var();
            self.add_axiom(SmtExpr::Forall {
                var: k.clone(),
                body: Box::new(SmtExpr::Ge(
                    Box::new(SmtExpr::Select(
                        Box::new(arr.clone()),
                        Box::new(SmtExpr::Var(k)),
                    )),
                    Box::new(SmtExpr::Int(0)),
                )),
            });
        }
        Ok((arr, elem_is_bool))
    }

    fn default_smt_val(&self, ty: &Ty) -> Result<SmtVal, String> {
        let ty = unwrap_ref_ty(ty);
        match ty {
            Ty::Prim(PrimTy::Bool) => Ok(SmtVal::Bool(SmtExpr::Bool(false))),
            Ty::Prim(p) if is_signed_int_prim(*p) || is_unsigned_int_prim(*p) => {
                Ok(SmtVal::Int(SmtExpr::Int(0)))
            }
            Ty::IntVar => Ok(SmtVal::Int(SmtExpr::Int(0))),
            Ty::Prim(PrimTy::Unit) => Ok(SmtVal::Unit),
            Ty::Named { name, args } if name == "Option" => {
                let inner_ty = args
                    .first()
                    .ok_or_else(|| "Option missing inner type".to_string())?;
                Ok(SmtVal::Option {
                    is_some: SmtExpr::Bool(false),
                    val: Box::new(self.default_smt_val(inner_ty)?),
                })
            }
            Ty::Tuple(elems) => {
                let vals: Result<Vec<_>, _> =
                    elems.iter().map(|t| self.default_smt_val(t)).collect();
                Ok(SmtVal::Tuple(vals?))
            }
            other => Err(format!(
                "cannot synthesize default value for `{}` in Tier 3 SMT",
                other.display()
            )),
        }
    }
}

fn unwrap_ref_ty(ty: &Ty) -> &Ty {
    match ty {
        Ty::Named { name, args }
            if matches!(name.as_str(), "Ref" | "MutRef") && args.len() == 1 =>
        {
            unwrap_ref_ty(&args[0])
        }
        other => other,
    }
}

fn is_signed_int_prim(p: PrimTy) -> bool {
    matches!(
        p,
        PrimTy::I8 | PrimTy::I16 | PrimTy::I32 | PrimTy::I64 | PrimTy::Isize
    )
}

fn is_unsigned_int_prim(p: PrimTy) -> bool {
    matches!(
        p,
        PrimTy::U8 | PrimTy::U16 | PrimTy::U32 | PrimTy::U64 | PrimTy::Usize | PrimTy::Char
    )
}

fn is_int_ty(ty: &Ty) -> bool {
    matches!(
        unwrap_ref_ty(ty),
        Ty::Prim(p) if is_signed_int_prim(*p) || is_unsigned_int_prim(*p)
    ) || matches!(unwrap_ref_ty(ty), Ty::IntVar)
}

fn is_unsigned_ty(ty: &Ty) -> bool {
    matches!(unwrap_ref_ty(ty), Ty::Prim(p) if is_unsigned_int_prim(*p))
}

fn build_function_vcs(
    program: &MirProgram,
    func: &MirFn,
) -> Result<(Vec<SmtDecl>, Vec<Obligation>), String> {
    if func.is_fallible || !func.onfails.is_empty() {
        return Err("fallible `@verify` functions are not yet supported in Tier 3 SMT".to_string());
    }

    let mut ctx = SmtCtx::new(program);
    let mut entry_env = SymEnv::new();
    let mut entry_params = Vec::with_capacity(func.params.len());

    for param in &func.params {
        let val = ctx.declare_sym_val(&param.name, &param.ty)?;
        entry_env.insert(param.local, val.clone());
        entry_params.push(val);
    }

    let mut old_safety = Vec::new();
    let mut old_env = BTreeMap::new();
    for cap in &func.old_captures {
        let Some(cap_fn) = program.get_fn(cap.eval_fn) else {
            return Err(format!("missing old capture fn {}", cap.eval_fn));
        };
        let val = eval_pure_fn_value(
            &mut ctx,
            cap_fn,
            &entry_params,
            &old_env,
            &SmtExpr::Bool(true),
            true,
            0,
            &mut old_safety,
        )?;
        old_env.insert(cap.slot_name.clone(), val);
    }

    let mut req_exprs = Vec::with_capacity(func.requires.len());
    let mut req_safety = Vec::new();
    for req in &func.requires {
        let Some(req_fn) = program.get_fn(req.eval_fn) else {
            return Err(format!("missing require fn {}", req.eval_fn));
        };
        let prev_reqs = SmtExpr::and(req_exprs.clone());
        req_exprs.push(eval_predicate_fn(
            &mut ctx,
            req_fn,
            &entry_params,
            &old_env,
            &prev_reqs,
            true,
            0,
            &mut req_safety,
        )?);
    }
    let requires_expr = SmtExpr::and(req_exprs);

    for (label, cond, safety_vc) in old_safety {
        ctx.push_obligation(
            format!("old capture {label}"),
            SmtExpr::implies(SmtExpr::and(vec![requires_expr.clone(), cond]), safety_vc),
        );
    }
    for (label, cond, safety_vc) in req_safety {
        ctx.push_obligation(
            format!("require {label}"),
            SmtExpr::implies(cond, safety_vc),
        );
    }

    let cfg = analyze_cfg(func);
    if cfg.headers.is_empty() {
        prove_loop_free(
            &mut ctx,
            func,
            &entry_env,
            &entry_params,
            &old_env,
            &requires_expr,
        )?;
    } else if cfg.headers.len() == 1 {
        let hdr = *cfg.headers.iter().next().expect("single header");
        prove_single_loop(
            &mut ctx,
            func,
            &cfg,
            hdr,
            &entry_env,
            &entry_params,
            &old_env,
            &requires_expr,
        )?;
    } else {
        return Err("multiple loops are not yet supported in Tier 3 SMT".to_string());
    }

    Ok((ctx.decls, ctx.obligations))
}

struct CfgAnalysis {
    reachable: BTreeSet<BlockId>,
    back_edges: BTreeMap<BlockId, Vec<BlockId>>, // header -> sources
    headers: BTreeSet<BlockId>,
}

fn block_successors(bb: &BasicBlock) -> Vec<BlockId> {
    match &bb.terminator {
        Terminator::Goto(t) => vec![*t],
        Terminator::Branch {
            then_bb, else_bb, ..
        } => vec![*then_bb, *else_bb],
        Terminator::Call { next_bb, .. } => vec![*next_bb],
        Terminator::Return(_)
        | Terminator::Fail(_)
        | Terminator::Trap { .. }
        | Terminator::Unreachable => Vec::new(),
    }
}

fn analyze_cfg(func: &MirFn) -> CfgAnalysis {
    let mut reachable = BTreeSet::new();
    let mut queue = VecDeque::new();
    if !func.blocks.is_empty() {
        reachable.insert(BlockId(0));
        queue.push_back(BlockId(0));
    }
    let mut preds: BTreeMap<BlockId, Vec<BlockId>> = BTreeMap::new();
    while let Some(bb_id) = queue.pop_front() {
        for succ in block_successors(&func.blocks[bb_id.0]) {
            preds.entry(succ).or_default().push(bb_id);
            if reachable.insert(succ) {
                queue.push_back(succ);
            }
        }
    }

    let mut dom: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
    for &b in &reachable {
        if b == BlockId(0) {
            dom.insert(b, BTreeSet::from([b]));
        } else {
            dom.insert(b, reachable.clone());
        }
    }

    let mut changed = true;
    while changed {
        changed = false;
        for &b in &reachable {
            if b == BlockId(0) {
                continue;
            }
            let Some(ps) = preds.get(&b) else {
                continue;
            };
            let mut iter = ps.iter().filter(|p| reachable.contains(p));
            let Some(first_p) = iter.next() else {
                continue;
            };
            let mut new_dom = dom[first_p].clone();
            for p in iter {
                new_dom = new_dom.intersection(&dom[p]).copied().collect();
            }
            new_dom.insert(b);
            if new_dom != dom[&b] {
                dom.insert(b, new_dom);
                changed = true;
            }
        }
    }

    let mut back_edges: BTreeMap<BlockId, Vec<BlockId>> = BTreeMap::new();
    let mut headers = BTreeSet::new();
    for &u in &reachable {
        for v in block_successors(&func.blocks[u.0]) {
            if dom.get(&u).is_some_and(|d| d.contains(&v)) {
                back_edges.entry(v).or_default().push(u);
                headers.insert(v);
            }
        }
    }

    CfgAnalysis {
        reachable,
        back_edges,
        headers,
    }
}

#[allow(clippy::too_many_arguments)]
fn push_ensure_obligations(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    entry_params: &[SmtVal],
    ret_val: &SmtVal,
    old_env: &BTreeMap<String, SmtVal>,
    guard: &SmtExpr,
    path_desc: &str,
) -> Result<(), String> {
    for ens in &func.ensures {
        let Some(ens_fn) = ctx.program.get_fn(ens.eval_fn) else {
            return Err(format!("missing ensure fn {}", ens.eval_fn));
        };
        let mut ens_args = entry_params.to_vec();
        ens_args.push(ret_val.clone());
        let mut ens_safety = Vec::new();
        let ens_cond = eval_predicate_fn(
            ctx,
            ens_fn,
            &ens_args,
            old_env,
            guard,
            true,
            0,
            &mut ens_safety,
        )?;
        for (label, cond, safety_vc) in ens_safety {
            ctx.push_obligation(
                format!("ensure `{}` {label} ({path_desc})", ens.label),
                SmtExpr::implies(cond, safety_vc),
            );
        }
        ctx.push_obligation(
            format!("ensure `{}` ({path_desc})", ens.label),
            SmtExpr::implies(guard.clone(), ens_cond),
        );
    }
    Ok(())
}

fn prove_loop_free(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    entry_env: &SymEnv,
    entry_params: &[SmtVal],
    old_env: &BTreeMap<String, SmtVal>,
    requires_expr: &SmtExpr,
) -> Result<(), String> {
    let mut dag_res = DagResult::default();
    let stop = StopCondition::ReturnOnly;
    exec_dag(
        ctx,
        func,
        BlockId(0),
        entry_env.clone(),
        SmtExpr::Bool(true),
        old_env,
        true,
        &stop,
        0,
        &mut dag_res,
    )?;

    for (label, cond, safety_vc) in dag_res.safety {
        ctx.push_obligation(
            label,
            SmtExpr::implies(SmtExpr::and(vec![requires_expr.clone(), cond]), safety_vc),
        );
    }

    for (path_idx, (path_cond, _env, ret_val)) in dag_res.returns.iter().enumerate() {
        let guard = SmtExpr::and(vec![requires_expr.clone(), path_cond.clone()]);
        push_ensure_obligations(
            ctx,
            func,
            entry_params,
            ret_val,
            old_env,
            &guard,
            &format!("path #{path_idx}"),
        )?;
    }

    Ok(())
}

struct LoopDecomp {
    loop_nodes: BTreeSet<BlockId>,
    header_region: BTreeSet<BlockId>,
    hdr_branch_bb: BlockId,
    body_bb: BlockId,
    exit_bb: BlockId,
    body_to_exit_is_then: bool,
}

fn decompose_single_loop(
    func: &MirFn,
    cfg: &CfgAnalysis,
    hdr: BlockId,
) -> Result<LoopDecomp, String> {
    let mut preds: BTreeMap<BlockId, Vec<BlockId>> = BTreeMap::new();
    for &u in &cfg.reachable {
        for v in block_successors(&func.blocks[u.0]) {
            preds.entry(v).or_default().push(u);
        }
    }

    let mut loop_nodes = BTreeSet::from([hdr]);
    let mut work = VecDeque::new();
    if let Some(sources) = cfg.back_edges.get(&hdr) {
        for &src in sources {
            if loop_nodes.insert(src) {
                work.push_back(src);
            }
        }
    }
    while let Some(cur) = work.pop_front() {
        if let Some(ps) = preds.get(&cur) {
            for &p in ps {
                if cfg.reachable.contains(&p) && loop_nodes.insert(p) {
                    work.push_back(p);
                }
            }
        }
    }

    let mut header_region = BTreeSet::from([hdr]);
    let mut hqueue = VecDeque::from([hdr]);
    let mut hdr_branch_info: Option<(BlockId, BlockId, BlockId, bool)> = None;

    while let Some(b) = hqueue.pop_front() {
        match &func.blocks[b.0].terminator {
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                let then_in = loop_nodes.contains(then_bb);
                let else_in = loop_nodes.contains(else_bb);
                if then_in && !else_in {
                    if let Some((prev_b, _, _, _)) = hdr_branch_info {
                        if prev_b != b {
                            return Err("ambiguous loop condition branches".to_string());
                        }
                    }
                    hdr_branch_info = Some((b, *then_bb, *else_bb, true));
                } else if else_in && !then_in {
                    if let Some((prev_b, _, _, _)) = hdr_branch_info {
                        if prev_b != b {
                            return Err("ambiguous loop condition branches".to_string());
                        }
                    }
                    hdr_branch_info = Some((b, *else_bb, *then_bb, false));
                } else if then_in && else_in {
                    if header_region.insert(*then_bb) {
                        hqueue.push_back(*then_bb);
                    }
                    if header_region.insert(*else_bb) {
                        hqueue.push_back(*else_bb);
                    }
                } else {
                    return Err("loop header exits on both branches".to_string());
                }
            }
            Terminator::Goto(next) | Terminator::Call { next_bb: next, .. }
                if loop_nodes.contains(next) && header_region.insert(*next) =>
            {
                hqueue.push_back(*next);
            }
            _ => {}
        }
    }

    let (hdr_branch_bb, body_bb, exit_bb, body_to_exit_is_then) =
        hdr_branch_info.ok_or_else(|| "could not identify loop condition branch".to_string())?;

    Ok(LoopDecomp {
        loop_nodes,
        header_region,
        hdr_branch_bb,
        body_bb,
        exit_bb,
        body_to_exit_is_then,
    })
}

fn collect_loop_modified_locals(func: &MirFn, loop_nodes: &BTreeSet<BlockId>) -> BTreeSet<LocalId> {
    let mut modified = BTreeSet::new();
    for &bb_id in loop_nodes {
        let bb = &func.blocks[bb_id.0];
        for stmt in &bb.stmts {
            if let MirStmt::Assign(place, _) = stmt {
                modified.insert(place.local);
            }
        }
        if let Terminator::Call { args, dst, .. } = &bb.terminator {
            modified.insert(dst.local);
            for arg in args {
                if let Some(p) = &arg.inout_place {
                    modified.insert(p.local);
                }
            }
        }
    }
    modified
}

fn merge_envs(
    paths: &[(SmtExpr, SymEnv)],
    unmodified_locals: &[LocalId],
) -> Result<SymEnv, String> {
    if paths.len() == 1 {
        return Ok(paths[0].1.clone());
    }
    let mut out = SymEnv::new();
    for &local in unmodified_locals {
        let Some(first_val) = paths.last().and_then(|(_, env)| env.get(&local)) else {
            continue;
        };
        let mut acc = first_val.clone();
        for (cond, env) in paths[..paths.len() - 1].iter().rev() {
            if let Some(val) = env.get(&local) {
                acc = SmtVal::ite(cond, val, &acc)?;
            }
        }
        out.insert(local, acc);
    }
    Ok(out)
}

struct HeaderEval {
    invariants: Vec<(String, SmtExpr)>,
    loop_cond: SmtExpr,
    safety: Vec<(String, SmtExpr, SmtExpr)>,
}

fn eval_loop_header(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    decomp: &LoopDecomp,
    hdr: BlockId,
    state: &SymEnv,
    old_env: &BTreeMap<String, SmtVal>,
    check_safety: bool,
) -> Result<HeaderEval, String> {
    let mut dag_res = DagResult::default();
    let stop = StopCondition::AtTerminator {
        target: decomp.hdr_branch_bb,
        allowed: decomp.header_region.clone(),
    };
    exec_dag(
        ctx,
        func,
        hdr,
        state.clone(),
        SmtExpr::Bool(true),
        old_env,
        check_safety,
        &stop,
        0,
        &mut dag_res,
    )?;

    if !dag_res.returns.is_empty() {
        return Err("unexpected return inside loop header".to_string());
    }
    if dag_res.stopped.is_empty() {
        return Err("loop header did not reach condition branch".to_string());
    }

    let mut inv_by_idx: BTreeMap<usize, (String, Vec<SmtExpr>)> = BTreeMap::new();
    for (idx, label, cond, inv_expr) in dag_res.invariants {
        let entry = inv_by_idx.entry(idx).or_insert_with(|| (label, Vec::new()));
        entry.1.push(SmtExpr::implies(cond, inv_expr));
    }
    let invariants = inv_by_idx
        .into_values()
        .map(|(label, clauses)| (label, SmtExpr::and(clauses)))
        .collect();

    let mut cond_branches = Vec::with_capacity(dag_res.stopped.len());
    for (path_cond, env) in dag_res.stopped {
        let cond_op = match &func.blocks[decomp.hdr_branch_bb.0].terminator {
            Terminator::Branch { cond, .. } => cond,
            _ => return Err("expected branch terminator at loop header exit".to_string()),
        };
        let raw_cond = eval_operand(
            ctx,
            func,
            &env,
            old_env,
            cond_op,
            &path_cond,
            check_safety,
            0,
            &mut dag_res.safety,
        )?
        .as_bool()?;
        let loop_continues = if decomp.body_to_exit_is_then {
            raw_cond
        } else {
            SmtExpr::not(raw_cond)
        };
        cond_branches.push(SmtExpr::and(vec![path_cond, loop_continues]));
    }

    Ok(HeaderEval {
        invariants,
        loop_cond: SmtExpr::or(cond_branches),
        safety: dag_res.safety,
    })
}

#[allow(clippy::type_complexity)]
fn eval_decreases_exprs(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    body_bb: BlockId,
    state: &SymEnv,
    old_env: &BTreeMap<String, SmtVal>,
    check_safety: bool,
) -> Result<(Vec<(String, SmtExpr)>, Vec<(String, SmtExpr, SmtExpr)>), String> {
    let mut env = state.clone();
    let mut cur = body_bb;
    let mut visited = BTreeSet::new();
    let mut out = Vec::new();
    let mut safety_out = Vec::new();

    while visited.insert(cur) {
        let bb = &func.blocks[cur.0];
        for stmt in &bb.stmts {
            match stmt {
                MirStmt::ContractCheck {
                    kind: ContractKind::LoopDecreases,
                    label,
                    cond,
                    ..
                } => {
                    let val = eval_operand(
                        ctx,
                        func,
                        &env,
                        old_env,
                        cond,
                        &SmtExpr::Bool(true),
                        check_safety,
                        0,
                        &mut safety_out,
                    )?
                    .as_int()?;
                    out.push((label.clone(), val));
                }
                MirStmt::ContractCheck { .. } | MirStmt::Nop | MirStmt::DiscardUnique { .. } => {}
                MirStmt::Assign(place, rval) => {
                    if !out.is_empty() {
                        return Ok((out, safety_out));
                    }
                    let dst_ty = place_ty(func, place).ok();
                    let val = eval_rvalue(
                        ctx,
                        func,
                        &env,
                        old_env,
                        rval,
                        dst_ty.as_ref(),
                        &SmtExpr::Bool(true),
                        check_safety,
                        0,
                        &mut safety_out,
                    )?;
                    assign_place(
                        ctx,
                        func,
                        &mut env,
                        place,
                        val,
                        &SmtExpr::Bool(true),
                        check_safety,
                        0,
                        &mut safety_out,
                    )?;
                }
                _ => return Ok((out, safety_out)),
            }
        }
        match &bb.terminator {
            Terminator::Goto(next) => cur = *next,
            Terminator::Call {
                callee,
                args,
                dst,
                next_bb,
                ..
            } if out.is_empty() => {
                let res = eval_pure_call(
                    ctx,
                    func,
                    &env,
                    old_env,
                    callee,
                    args,
                    &SmtExpr::Bool(true),
                    check_safety,
                    0,
                    &mut safety_out,
                )?;
                assign_place(
                    ctx,
                    func,
                    &mut env,
                    dst,
                    res,
                    &SmtExpr::Bool(true),
                    check_safety,
                    0,
                    &mut safety_out,
                )?;
                cur = *next_bb;
            }
            _ => break,
        }
    }
    Ok((out, safety_out))
}

#[allow(clippy::too_many_arguments)]
fn prove_single_loop(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    cfg: &CfgAnalysis,
    hdr: BlockId,
    entry_env: &SymEnv,
    entry_params: &[SmtVal],
    old_env: &BTreeMap<String, SmtVal>,
    requires_expr: &SmtExpr,
) -> Result<(), String> {
    let decomp = decompose_single_loop(func, cfg, hdr)?;

    // 1. Symbolically execute pre-loop DAG from bb0 stopping at `hdr`.
    let mut pre_res = DagResult::default();
    let stop_pre = StopCondition::BeforeBlock(hdr);
    exec_dag(
        ctx,
        func,
        BlockId(0),
        entry_env.clone(),
        SmtExpr::Bool(true),
        old_env,
        true,
        &stop_pre,
        0,
        &mut pre_res,
    )?;

    for (label, cond, safety_vc) in pre_res.safety {
        ctx.push_obligation(
            label,
            SmtExpr::implies(SmtExpr::and(vec![requires_expr.clone(), cond]), safety_vc),
        );
    }

    for (path_idx, (path_cond, _env, ret_val)) in pre_res.returns.iter().enumerate() {
        let guard = SmtExpr::and(vec![requires_expr.clone(), path_cond.clone()]);
        push_ensure_obligations(
            ctx,
            func,
            entry_params,
            ret_val,
            old_env,
            &guard,
            &format!("pre-loop path #{path_idx}"),
        )?;
    }

    if pre_res.stopped.is_empty() {
        return Ok(());
    }

    // 2. VC 1 (Loop Entry / Base Case): requires && pre_path => Inv(S_0) and header safety
    for (pre_idx, (pre_cond, s0)) in pre_res.stopped.iter().enumerate() {
        let hdr_s0 = eval_loop_header(ctx, func, &decomp, hdr, s0, old_env, true)?;
        let entry_guard = SmtExpr::and(vec![requires_expr.clone(), pre_cond.clone()]);
        for (label, cond, safety_vc) in hdr_s0.safety {
            ctx.push_obligation(
                format!("loop entry {label} (pre-path #{pre_idx})"),
                SmtExpr::implies(SmtExpr::and(vec![entry_guard.clone(), cond]), safety_vc),
            );
        }
        for (inv_label, inv_expr) in hdr_s0.invariants {
            ctx.push_obligation(
                format!("loop entry invariant `{inv_label}` (pre-path #{pre_idx})"),
                SmtExpr::implies(entry_guard.clone(), inv_expr),
            );
        }
    }

    // 3. Build arbitrary loop-head symbolic state `S_h`.
    let modified = collect_loop_modified_locals(func, &decomp.loop_nodes);
    let unmodified: Vec<LocalId> = func
        .locals
        .iter()
        .map(|l| l.id)
        .filter(|id| !modified.contains(id))
        .collect();
    let mut s_h = merge_envs(&pre_res.stopped, &unmodified)?;
    for &local_id in &modified {
        let local = &func.locals[local_id.0];
        let label = local
            .name
            .clone()
            .unwrap_or_else(|| format!("tmp_{}", local_id.0));
        if let Ok(sym) = ctx.declare_sym_val(&format!("loop_{label}"), &local.ty) {
            s_h.insert(local_id, sym);
        }
    }

    let pre_reach_cond = SmtExpr::or(pre_res.stopped.iter().map(|(c, _)| c.clone()).collect());
    let hdr_sh = eval_loop_header(ctx, func, &decomp, hdr, &s_h, old_env, true)?;
    let inv_sh = SmtExpr::and(hdr_sh.invariants.iter().map(|(_, e)| e.clone()).collect());

    let loop_head_hyp = SmtExpr::and(vec![
        requires_expr.clone(),
        pre_reach_cond.clone(),
        inv_sh.clone(),
    ]);
    for (label, cond, safety_vc) in hdr_sh.safety {
        ctx.push_obligation(
            format!("loop header {label}"),
            SmtExpr::implies(SmtExpr::and(vec![loop_head_hyp.clone(), cond]), safety_vc),
        );
    }

    let loop_body_hyp = SmtExpr::and(vec![
        requires_expr.clone(),
        pre_reach_cond.clone(),
        inv_sh.clone(),
        hdr_sh.loop_cond.clone(),
    ]);
    let loop_exit_hyp = SmtExpr::and(vec![
        requires_expr.clone(),
        pre_reach_cond,
        inv_sh,
        SmtExpr::not(hdr_sh.loop_cond),
    ]);

    let (dec_before, dec_safety) =
        eval_decreases_exprs(ctx, func, decomp.body_bb, &s_h, old_env, true)?;
    for (label, cond, safety_vc) in dec_safety {
        ctx.push_obligation(
            format!("loop decreases {label}"),
            SmtExpr::implies(SmtExpr::and(vec![loop_body_hyp.clone(), cond]), safety_vc),
        );
    }

    // 4. Execute loop body from `body_bb` stopping at back-edges (`Goto(hdr)`) or returns/exits.
    let mut body_res = DagResult::default();
    let stop_body = StopCondition::LoopBody { hdr };
    exec_dag(
        ctx,
        func,
        decomp.body_bb,
        s_h.clone(),
        SmtExpr::Bool(true),
        old_env,
        true,
        &stop_body,
        0,
        &mut body_res,
    )?;

    for (label, cond, safety_vc) in body_res.safety {
        ctx.push_obligation(
            format!("loop body {label}"),
            SmtExpr::implies(SmtExpr::and(vec![loop_body_hyp.clone(), cond]), safety_vc),
        );
    }

    // VC 2: Early returns inside the loop body (and any `break` exits continuing past loop).
    for (path_idx, (body_path, _env, ret_val)) in body_res.returns.iter().enumerate() {
        let guard = SmtExpr::and(vec![loop_body_hyp.clone(), body_path.clone()]);
        push_ensure_obligations(
            ctx,
            func,
            entry_params,
            ret_val,
            old_env,
            &guard,
            &format!("loop return path #{path_idx}"),
        )?;
    }

    // VC 3: Back-edge paths -> preservation of invariants and decreases measure.
    for (path_idx, (body_path, s_next)) in body_res.stopped.iter().enumerate() {
        let step_hyp = SmtExpr::and(vec![loop_body_hyp.clone(), body_path.clone()]);
        let hdr_next = eval_loop_header(ctx, func, &decomp, hdr, s_next, old_env, false)?;
        for (inv_label, inv_expr) in hdr_next.invariants {
            ctx.push_obligation(
                format!("loop preservation `{inv_label}` (path #{path_idx})"),
                SmtExpr::implies(step_hyp.clone(), inv_expr),
            );
        }
        if !dec_before.is_empty() {
            let (dec_after, _) =
                eval_decreases_exprs(ctx, func, decomp.body_bb, s_next, old_env, false)?;
            for ((dec_label, d_before), (_, d_after)) in dec_before.iter().zip(dec_after.iter()) {
                ctx.push_obligation(
                    format!("loop decreases non-negative `{dec_label}` (path #{path_idx})"),
                    SmtExpr::implies(
                        step_hyp.clone(),
                        SmtExpr::Ge(Box::new(d_before.clone()), Box::new(SmtExpr::Int(0))),
                    ),
                );
                ctx.push_obligation(
                    format!("loop decreases strict `{dec_label}` (path #{path_idx})"),
                    SmtExpr::implies(
                        step_hyp.clone(),
                        SmtExpr::Lt(Box::new(d_after.clone()), Box::new(d_before.clone())),
                    ),
                );
            }
        }
    }

    // VC 4: Loop exit via `exit_bb`.
    let mut exit_res = DagResult::default();
    let stop_exit = StopCondition::ReturnOnly;
    exec_dag(
        ctx,
        func,
        decomp.exit_bb,
        s_h,
        SmtExpr::Bool(true),
        old_env,
        true,
        &stop_exit,
        0,
        &mut exit_res,
    )?;

    for (label, cond, safety_vc) in exit_res.safety {
        ctx.push_obligation(
            format!("post-loop {label}"),
            SmtExpr::implies(SmtExpr::and(vec![loop_exit_hyp.clone(), cond]), safety_vc),
        );
    }

    for (path_idx, (exit_path, _env, ret_val)) in exit_res.returns.iter().enumerate() {
        let guard = SmtExpr::and(vec![loop_exit_hyp.clone(), exit_path.clone()]);
        push_ensure_obligations(
            ctx,
            func,
            entry_params,
            ret_val,
            old_env,
            &guard,
            &format!("loop exit path #{path_idx}"),
        )?;
    }

    Ok(())
}

enum StopCondition {
    ReturnOnly,
    BeforeBlock(BlockId),
    AtTerminator {
        target: BlockId,
        allowed: BTreeSet<BlockId>,
    },
    LoopBody {
        hdr: BlockId,
    },
}

#[derive(Default)]
struct DagResult {
    returns: Vec<(SmtExpr, SymEnv, SmtVal)>,
    stopped: Vec<(SmtExpr, SymEnv)>,
    invariants: Vec<(usize, String, SmtExpr, SmtExpr)>,
    safety: Vec<(String, SmtExpr, SmtExpr)>,
}

#[allow(clippy::too_many_arguments)]
fn exec_dag(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    bb_id: BlockId,
    mut env: SymEnv,
    path_cond: SmtExpr,
    old_env: &BTreeMap<String, SmtVal>,
    check_safety: bool,
    stop: &StopCondition,
    inline_depth: usize,
    out: &mut DagResult,
) -> Result<(), String> {
    if path_cond == SmtExpr::Bool(false) {
        return Ok(());
    }
    if out.returns.len() + out.stopped.len() >= MAX_DAG_PATHS {
        return Err("symbolic execution path limit exceeded".to_string());
    }

    match stop {
        StopCondition::BeforeBlock(target) if bb_id == *target => {
            out.stopped.push((path_cond, env));
            return Ok(());
        }
        StopCondition::AtTerminator { allowed, .. } if !allowed.contains(&bb_id) => {
            return Err(format!("header execution left allowed blocks at {bb_id}"));
        }
        _ => {}
    }

    let bb = &func.blocks[bb_id.0];
    for stmt in &bb.stmts {
        match stmt {
            MirStmt::Assign(place, rval) => {
                let dst_ty = place_ty(func, place).ok();
                let val = eval_rvalue(
                    ctx,
                    func,
                    &env,
                    old_env,
                    rval,
                    dst_ty.as_ref(),
                    &path_cond,
                    check_safety,
                    inline_depth,
                    &mut out.safety,
                )?;
                assign_place(
                    ctx,
                    func,
                    &mut env,
                    place,
                    val,
                    &path_cond,
                    check_safety,
                    inline_depth,
                    &mut out.safety,
                )?;
            }
            MirStmt::ContractCheck {
                kind: ContractKind::LoopInvariant,
                index,
                label,
                cond,
                ..
            } => {
                let inv_val = eval_operand(
                    ctx,
                    func,
                    &env,
                    old_env,
                    cond,
                    &path_cond,
                    check_safety,
                    inline_depth,
                    &mut out.safety,
                )?
                .as_bool()?;
                out.invariants
                    .push((*index, label.clone(), path_cond.clone(), inv_val));
            }
            MirStmt::ContractCheck { .. }
            | MirStmt::InvariantCheck { .. }
            | MirStmt::DiscardUnique { .. }
            | MirStmt::Nop => {}
            MirStmt::WriteStatic { .. } | MirStmt::PushCap { .. } | MirStmt::PopCap => {
                return Err("impure MIR statement is not supported in Tier 3 SMT".to_string());
            }
        }
    }

    if let StopCondition::AtTerminator { target, .. } = stop {
        if bb_id == *target {
            out.stopped.push((path_cond, env));
            return Ok(());
        }
    }

    match &bb.terminator {
        Terminator::Goto(next) => match stop {
            StopCondition::LoopBody { hdr } if *next == *hdr => {
                out.stopped.push((path_cond, env));
                Ok(())
            }
            _ => exec_dag(
                ctx,
                func,
                *next,
                env,
                path_cond,
                old_env,
                check_safety,
                stop,
                inline_depth,
                out,
            ),
        },
        Terminator::Branch {
            cond,
            then_bb,
            else_bb,
        } => {
            let cond_expr = eval_operand(
                ctx,
                func,
                &env,
                old_env,
                cond,
                &path_cond,
                check_safety,
                inline_depth,
                &mut out.safety,
            )?
            .as_bool()?;

            if cond_expr == SmtExpr::Bool(true) {
                return follow_edge(
                    ctx,
                    func,
                    *then_bb,
                    env,
                    path_cond,
                    old_env,
                    check_safety,
                    stop,
                    inline_depth,
                    out,
                );
            }
            if cond_expr == SmtExpr::Bool(false) {
                return follow_edge(
                    ctx,
                    func,
                    *else_bb,
                    env,
                    path_cond,
                    old_env,
                    check_safety,
                    stop,
                    inline_depth,
                    out,
                );
            }

            let then_cond = SmtExpr::and(vec![path_cond.clone(), cond_expr.clone()]);
            let else_cond = SmtExpr::and(vec![path_cond, SmtExpr::not(cond_expr)]);
            follow_edge(
                ctx,
                func,
                *then_bb,
                env.clone(),
                then_cond,
                old_env,
                check_safety,
                stop,
                inline_depth,
                out,
            )?;
            follow_edge(
                ctx,
                func,
                *else_bb,
                env,
                else_cond,
                old_env,
                check_safety,
                stop,
                inline_depth,
                out,
            )
        }
        Terminator::Call {
            callee,
            args,
            dst,
            next_bb,
            ..
        } => {
            let res = eval_pure_call(
                ctx,
                func,
                &env,
                old_env,
                callee,
                args,
                &path_cond,
                check_safety,
                inline_depth,
                &mut out.safety,
            )?;
            assign_place(
                ctx,
                func,
                &mut env,
                dst,
                res,
                &path_cond,
                check_safety,
                inline_depth,
                &mut out.safety,
            )?;
            follow_edge(
                ctx,
                func,
                *next_bb,
                env,
                path_cond,
                old_env,
                check_safety,
                stop,
                inline_depth,
                out,
            )
        }
        Terminator::Return(op) => {
            let ret_val = eval_operand(
                ctx,
                func,
                &env,
                old_env,
                op,
                &path_cond,
                check_safety,
                inline_depth,
                &mut out.safety,
            )?;
            out.returns.push((path_cond, env, ret_val));
            Ok(())
        }
        Terminator::Fail(_) => Err("`fail` is not supported in Tier 3 SMT".to_string()),
        Terminator::Trap { kind, message, .. } => {
            if check_safety {
                out.safety.push((
                    format!("trap `{kind}`: {message}"),
                    path_cond,
                    SmtExpr::Bool(false),
                ));
            }
            Ok(())
        }
        Terminator::Unreachable => Ok(()),
    }
}

#[allow(clippy::too_many_arguments)]
fn follow_edge(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    next: BlockId,
    env: SymEnv,
    path_cond: SmtExpr,
    old_env: &BTreeMap<String, SmtVal>,
    check_safety: bool,
    stop: &StopCondition,
    inline_depth: usize,
    out: &mut DagResult,
) -> Result<(), String> {
    if let StopCondition::LoopBody { hdr } = stop {
        if next == *hdr {
            out.stopped.push((path_cond, env));
            return Ok(());
        }
    }
    exec_dag(
        ctx,
        func,
        next,
        env,
        path_cond,
        old_env,
        check_safety,
        stop,
        inline_depth,
        out,
    )
}

#[allow(clippy::too_many_arguments)]
fn eval_predicate_fn(
    ctx: &mut SmtCtx<'_>,
    pred_fn: &MirFn,
    args: &[SmtVal],
    old_env: &BTreeMap<String, SmtVal>,
    path_cond: &SmtExpr,
    check_safety: bool,
    inline_depth: usize,
    safety_out: &mut Vec<(String, SmtExpr, SmtExpr)>,
) -> Result<SmtExpr, String> {
    if pred_fn.params.len() != args.len() {
        return Err(format!(
            "predicate `{}` arity mismatch: expected {}, got {}",
            pred_fn.name,
            pred_fn.params.len(),
            args.len()
        ));
    }
    let mut env = SymEnv::new();
    for (p, val) in pred_fn.params.iter().zip(args.iter()) {
        env.insert(p.local, val.clone());
    }
    let mut res = DagResult::default();
    let stop = StopCondition::ReturnOnly;
    exec_dag(
        ctx,
        pred_fn,
        BlockId(0),
        env,
        SmtExpr::Bool(true),
        old_env,
        check_safety,
        &stop,
        inline_depth,
        &mut res,
    )?;
    let had_safety = !res.safety.is_empty();
    if check_safety {
        for (label, inner_cond, safety_vc) in res.safety {
            safety_out.push((
                label,
                SmtExpr::and(vec![path_cond.clone(), inner_cond]),
                safety_vc,
            ));
        }
    }
    if res.returns.is_empty() {
        if check_safety && had_safety {
            return Ok(SmtExpr::Bool(true));
        }
        return Err(format!("predicate `{}` has no return path", pred_fn.name));
    }
    let mut clauses = Vec::with_capacity(res.returns.len());
    for (ret_cond, _, ret_val) in res.returns {
        clauses.push(SmtExpr::implies(ret_cond, ret_val.as_bool()?));
    }
    Ok(SmtExpr::and(clauses))
}

#[allow(clippy::too_many_arguments)]
fn eval_pure_fn_value(
    ctx: &mut SmtCtx<'_>,
    target_fn: &MirFn,
    args: &[SmtVal],
    old_env: &BTreeMap<String, SmtVal>,
    path_cond: &SmtExpr,
    check_safety: bool,
    inline_depth: usize,
    safety_out: &mut Vec<(String, SmtExpr, SmtExpr)>,
) -> Result<SmtVal, String> {
    if inline_depth >= MAX_INLINE_DEPTH {
        return Err(format!(
            "function `{}` exceeds Tier 3 inlining depth",
            target_fn.name
        ));
    }
    if target_fn.is_fallible || !target_fn.onfails.is_empty() {
        return Err(format!(
            "fallible helper `{}` is not supported in Tier 3 SMT",
            target_fn.name
        ));
    }
    let cfg = analyze_cfg(target_fn);
    if !cfg.headers.is_empty() {
        return Err(format!(
            "cannot inline looping function `{}` in Tier 3 SMT",
            target_fn.name
        ));
    }
    if target_fn.params.len() != args.len() {
        return Err(format!(
            "function `{}` arity mismatch: expected {}, got {}",
            target_fn.name,
            target_fn.params.len(),
            args.len()
        ));
    }

    if check_safety {
        let mut prior_reqs = Vec::with_capacity(target_fn.requires.len());
        for req in &target_fn.requires {
            let Some(req_fn) = ctx.program.get_fn(req.eval_fn) else {
                return Err(format!("missing require fn {}", req.eval_fn));
            };
            let req_guard = SmtExpr::and(vec![path_cond.clone(), SmtExpr::and(prior_reqs.clone())]);
            let req_cond = eval_predicate_fn(
                ctx,
                req_fn,
                args,
                old_env,
                &req_guard,
                true,
                inline_depth + 1,
                safety_out,
            )?;
            safety_out.push((
                format!("precondition `{}` of `{}`", req.label, target_fn.name),
                req_guard,
                req_cond.clone(),
            ));
            prior_reqs.push(req_cond);
        }
    }

    let mut env = SymEnv::new();
    for (p, val) in target_fn.params.iter().zip(args.iter()) {
        env.insert(p.local, val.clone());
    }
    let mut res = DagResult::default();
    let stop = StopCondition::ReturnOnly;
    exec_dag(
        ctx,
        target_fn,
        BlockId(0),
        env,
        SmtExpr::Bool(true),
        old_env,
        check_safety,
        &stop,
        inline_depth + 1,
        &mut res,
    )?;
    let had_safety = !res.safety.is_empty();
    if check_safety {
        for (label, helper_cond, safety_vc) in res.safety {
            safety_out.push((
                format!("inlined `{}` {label}", target_fn.name),
                SmtExpr::and(vec![path_cond.clone(), helper_cond]),
                safety_vc,
            ));
        }
    }
    let Some((_, _, last_val)) = res.returns.pop() else {
        if check_safety && had_safety {
            if let Ok(sym) =
                ctx.declare_sym_val(&format!("trap_{}", target_fn.name), &target_fn.ret_ty)
            {
                return Ok(sym);
            }
        }
        return Err(format!("helper `{}` has no return path", target_fn.name));
    };
    let mut acc = last_val;
    for (cond, _, val) in res.returns.into_iter().rev() {
        acc = SmtVal::ite(&cond, &val, &acc)?;
    }
    Ok(acc)
}

#[allow(clippy::too_many_arguments)]
fn eval_pure_call(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    env: &SymEnv,
    old_env: &BTreeMap<String, SmtVal>,
    callee: &MirCallee,
    args: &[faro_mir::MirArg],
    path_cond: &SmtExpr,
    check_safety: bool,
    inline_depth: usize,
    safety_out: &mut Vec<(String, SmtExpr, SmtExpr)>,
) -> Result<SmtVal, String> {
    let mut eval_args = Vec::with_capacity(args.len());
    for arg in args {
        if arg.inout_place.is_some() {
            return Err("`inout` call arguments are not supported in Tier 3 SMT".to_string());
        }
        eval_args.push(eval_operand(
            ctx,
            func,
            env,
            old_env,
            &arg.operand,
            path_cond,
            check_safety,
            inline_depth,
            safety_out,
        )?);
    }

    match callee {
        MirCallee::Builtin { target, method } => match (target.as_str(), method.as_str()) {
            ("", "forall" | "exists") => {
                let is_forall = method == "forall";
                let Some(SmtVal::Range { start, end }) = eval_args.first() else {
                    return Err(format!("{method}() expects Range first argument"));
                };
                let Some(SmtVal::Closure { fn_id, captures }) = eval_args.get(1) else {
                    return Err(format!("{method}() expects Closure second argument"));
                };
                let Some(pred_fn) = ctx.program.get_fn(*fn_id) else {
                    return Err(format!("missing closure fn {fn_id}"));
                };
                let qvar = ctx.fresh_quant_var();
                let mut call_args: Vec<SmtVal> = captures.iter().map(|(_, v)| v.clone()).collect();
                call_args.push(SmtVal::Int(SmtExpr::Var(qvar.clone())));
                let in_range = SmtExpr::and(vec![
                    SmtExpr::Le(
                        Box::new(start.clone()),
                        Box::new(SmtExpr::Var(qvar.clone())),
                    ),
                    SmtExpr::Lt(Box::new(SmtExpr::Var(qvar.clone())), Box::new(end.clone())),
                ]);
                let mut q_safety = Vec::new();
                let body_pred = eval_predicate_fn(
                    ctx,
                    pred_fn,
                    &call_args,
                    old_env,
                    &SmtExpr::Bool(true),
                    check_safety,
                    inline_depth,
                    &mut q_safety,
                )?;
                if check_safety {
                    for (s_label, s_cond, s_vc) in q_safety {
                        let guarded_body =
                            SmtExpr::implies(SmtExpr::and(vec![in_range.clone(), s_cond]), s_vc);
                        safety_out.push((
                            format!("{method} {s_label}"),
                            path_cond.clone(),
                            SmtExpr::Forall {
                                var: qvar.clone(),
                                body: Box::new(guarded_body),
                            },
                        ));
                    }
                }
                let qexpr = if is_forall {
                    SmtExpr::Forall {
                        var: qvar,
                        body: Box::new(SmtExpr::implies(in_range, body_pred)),
                    }
                } else {
                    SmtExpr::Exists {
                        var: qvar,
                        body: Box::new(SmtExpr::and(vec![in_range, body_pred])),
                    }
                };
                Ok(SmtVal::Bool(qexpr))
            }
            ("Slice" | "MutSlice" | "StaticSlice" | "Vec", "len") => {
                let Some(SmtVal::Slice { len, .. }) = eval_args.first() else {
                    return Err(format!("{target}.len expects slice/vec"));
                };
                Ok(SmtVal::Int(len.clone()))
            }
            ("Slice" | "MutSlice" | "StaticSlice" | "Vec", "is_empty") => {
                let Some(SmtVal::Slice { len, .. }) = eval_args.first() else {
                    return Err(format!("{target}.is_empty expects slice/vec"));
                };
                Ok(SmtVal::Bool(SmtExpr::Eq(
                    Box::new(len.clone()),
                    Box::new(SmtExpr::Int(0)),
                )))
            }
            ("Option", "is_some") => {
                let Some(SmtVal::Option { is_some, .. }) = eval_args.first() else {
                    return Err("Option.is_some expects Option".to_string());
                };
                Ok(SmtVal::Bool(is_some.clone()))
            }
            ("Option", "is_none") => {
                let Some(SmtVal::Option { is_some, .. }) = eval_args.first() else {
                    return Err("Option.is_none expects Option".to_string());
                };
                Ok(SmtVal::Bool(SmtExpr::not(is_some.clone())))
            }
            ("Option", "unwrap_or") => {
                let Some(SmtVal::Option { is_some, val }) = eval_args.first() else {
                    return Err("Option.unwrap_or expects Option".to_string());
                };
                let Some(default_val) = eval_args.get(1) else {
                    return Err("Option.unwrap_or missing default".to_string());
                };
                SmtVal::ite(is_some, val, default_val)
            }
            _ => Err(format!(
                "builtin `{target}.{method}` is not supported in Tier 3 SMT"
            )),
        },
        MirCallee::Fn(fn_id) => {
            let Some(target_fn) = ctx.program.get_fn(*fn_id) else {
                return Err(format!("missing callee fn {fn_id}"));
            };
            eval_pure_fn_value(
                ctx,
                target_fn,
                &eval_args,
                old_env,
                path_cond,
                check_safety,
                inline_depth,
                safety_out,
            )
        }
        MirCallee::Indirect(_) | MirCallee::CapOp { .. } => {
            Err("indirect/capability calls are not supported in Tier 3 SMT".to_string())
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_operand(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    env: &SymEnv,
    old_env: &BTreeMap<String, SmtVal>,
    op: &Operand,
    path_cond: &SmtExpr,
    check_safety: bool,
    inline_depth: usize,
    safety_out: &mut Vec<(String, SmtExpr, SmtExpr)>,
) -> Result<SmtVal, String> {
    match op {
        Operand::Copy(place) | Operand::Move(place) => read_place(
            ctx,
            func,
            env,
            old_env,
            place,
            path_cond,
            check_safety,
            inline_depth,
            safety_out,
        ),
        Operand::Const(c) => match c {
            MirConst::Unit => Ok(SmtVal::Unit),
            MirConst::Bool(b) => Ok(SmtVal::Bool(SmtExpr::Bool(*b))),
            MirConst::Int(n, _) => Ok(SmtVal::Int(SmtExpr::Int(*n))),
            MirConst::Char(ch) => Ok(SmtVal::Int(SmtExpr::Int(i128::from(*ch as u32)))),
            MirConst::Float(_, _) | MirConst::Str(_) | MirConst::FnRef(_) => {
                Err(format!("unsupported constant `{c}` in Tier 3 SMT"))
            }
        },
    }
}

fn place_ty(func: &MirFn, place: &Place) -> Result<Ty, String> {
    let mut ty = unwrap_ref_ty(&func.locals[place.local.0].ty).clone();
    for proj in &place.projections {
        ty = match proj {
            Projection::TupleIndex(idx) => match ty {
                Ty::Tuple(mut elems) if *idx < elems.len() => elems.swap_remove(*idx),
                _ => return Err("tuple index on non-tuple".to_string()),
            },
            Projection::Index(_) => match ty {
                Ty::Array(elem, _) => (*elem).clone(),
                Ty::Named { name, args }
                    if matches!(name.as_str(), "Slice" | "MutSlice" | "StaticSlice" | "Vec") =>
                {
                    args.first().cloned().ok_or("missing slice element type")?
                }
                _ => return Err("index on non-slice".to_string()),
            },
            Projection::Deref => unwrap_ref_ty(&ty).clone(),
            Projection::Field(_) => return Err("field type lookup requires program".to_string()),
        };
    }
    Ok(ty)
}

#[allow(clippy::too_many_arguments)]
fn read_place(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    env: &SymEnv,
    old_env: &BTreeMap<String, SmtVal>,
    place: &Place,
    path_cond: &SmtExpr,
    check_safety: bool,
    inline_depth: usize,
    safety_out: &mut Vec<(String, SmtExpr, SmtExpr)>,
) -> Result<SmtVal, String> {
    let mut cur = env.get(&place.local).cloned().ok_or_else(|| {
        format!(
            "uninitialized local `{}` in `{}` ({place})",
            place.local, func.name
        )
    })?;

    for proj in &place.projections {
        cur = match proj {
            Projection::Deref => cur,
            Projection::TupleIndex(idx) => match cur {
                SmtVal::Tuple(mut elems) if *idx < elems.len() => elems.swap_remove(*idx),
                _ => return Err(format!("invalid tuple index {idx}")),
            },
            Projection::Field(name) => match cur {
                SmtVal::Struct { fields, .. } => fields
                    .into_iter()
                    .find(|(k, _)| k == name)
                    .map(|(_, v)| v)
                    .ok_or_else(|| format!("missing field `{name}`"))?,
                _ => return Err(format!("field access `{name}` on non-struct")),
            },
            Projection::Index(idx_op) => {
                let idx_expr = eval_operand(
                    ctx,
                    func,
                    env,
                    old_env,
                    idx_op,
                    path_cond,
                    check_safety,
                    inline_depth,
                    safety_out,
                )?
                .as_int()?;
                match cur {
                    SmtVal::Slice {
                        len,
                        arr,
                        elem_is_bool,
                    } => {
                        if check_safety {
                            let bounds = SmtExpr::and(vec![
                                SmtExpr::Le(Box::new(SmtExpr::Int(0)), Box::new(idx_expr.clone())),
                                SmtExpr::Lt(Box::new(idx_expr.clone()), Box::new(len)),
                            ]);
                            safety_out.push((
                                format!("index bounds check on `{}`", place.local),
                                path_cond.clone(),
                                bounds,
                            ));
                        }
                        let elem = SmtExpr::Select(Box::new(arr), Box::new(idx_expr));
                        if elem_is_bool {
                            SmtVal::Bool(elem)
                        } else {
                            SmtVal::Int(elem)
                        }
                    }
                    _ => return Err("index projection on non-slice".to_string()),
                }
            }
        };
    }

    Ok(cur)
}

#[allow(clippy::too_many_arguments)]
fn assign_place(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    env: &mut SymEnv,
    place: &Place,
    val: SmtVal,
    path_cond: &SmtExpr,
    check_safety: bool,
    inline_depth: usize,
    safety_out: &mut Vec<(String, SmtExpr, SmtExpr)>,
) -> Result<(), String> {
    if place.projections.is_empty() {
        env.insert(place.local, val);
        return Ok(());
    }
    if place.projections.len() == 1 {
        let cur = env
            .get(&place.local)
            .cloned()
            .ok_or_else(|| format!("uninitialized local `{}` for write", place.local))?;
        let updated = match (&place.projections[0], cur) {
            (
                Projection::Field(name),
                SmtVal::Struct {
                    type_name,
                    mut fields,
                },
            ) => {
                let Some((_, slot)) = fields.iter_mut().find(|(k, _)| k == name) else {
                    return Err(format!("missing field `{name}` on `{type_name}`"));
                };
                *slot = val;
                SmtVal::Struct { type_name, fields }
            }
            (Projection::TupleIndex(idx), SmtVal::Tuple(mut elems)) if *idx < elems.len() => {
                elems[*idx] = val;
                SmtVal::Tuple(elems)
            }
            (
                Projection::Index(idx_op),
                SmtVal::Slice {
                    len,
                    arr,
                    elem_is_bool,
                },
            ) => {
                let idx_expr = eval_operand(
                    ctx,
                    func,
                    env,
                    &BTreeMap::new(),
                    idx_op,
                    path_cond,
                    check_safety,
                    inline_depth,
                    safety_out,
                )?
                .as_int()?;
                if check_safety {
                    let bounds = SmtExpr::and(vec![
                        SmtExpr::Le(Box::new(SmtExpr::Int(0)), Box::new(idx_expr.clone())),
                        SmtExpr::Lt(Box::new(idx_expr.clone()), Box::new(len.clone())),
                    ]);
                    safety_out.push((
                        format!("write index bounds check on `{}`", place.local),
                        path_cond.clone(),
                        bounds,
                    ));
                }
                let val_expr = if elem_is_bool {
                    val.as_bool()?
                } else {
                    val.as_int()?
                };
                SmtVal::Slice {
                    len,
                    arr: SmtExpr::Store(Box::new(arr), Box::new(idx_expr), Box::new(val_expr)),
                    elem_is_bool,
                }
            }
            _ => {
                return Err("projected assignment not supported in Tier 3 SMT".to_string());
            }
        };
        env.insert(place.local, updated);
        return Ok(());
    }
    Err("nested projected assignment not supported in Tier 3 SMT".to_string())
}

#[allow(clippy::too_many_arguments)]
fn eval_rvalue(
    ctx: &mut SmtCtx<'_>,
    func: &MirFn,
    env: &SymEnv,
    old_env: &BTreeMap<String, SmtVal>,
    rval: &Rvalue,
    dst_ty: Option<&Ty>,
    path_cond: &SmtExpr,
    check_safety: bool,
    inline_depth: usize,
    safety_out: &mut Vec<(String, SmtExpr, SmtExpr)>,
) -> Result<SmtVal, String> {
    match rval {
        Rvalue::Use(op) => eval_operand(
            ctx,
            func,
            env,
            old_env,
            op,
            path_cond,
            check_safety,
            inline_depth,
            safety_out,
        ),
        Rvalue::Unary(op, rhs) => {
            let v = eval_operand(
                ctx,
                func,
                env,
                old_env,
                rhs,
                path_cond,
                check_safety,
                inline_depth,
                safety_out,
            )?;
            match op {
                UnaryOp::Neg => Ok(SmtVal::Int(SmtExpr::Neg(Box::new(v.as_int()?)))),
                UnaryOp::Not => Ok(SmtVal::Bool(SmtExpr::not(v.as_bool()?))),
            }
        }
        Rvalue::Binary(op, lhs, rhs) => {
            let l = eval_operand(
                ctx,
                func,
                env,
                old_env,
                lhs,
                path_cond,
                check_safety,
                inline_depth,
                safety_out,
            )?;
            let r = eval_operand(
                ctx,
                func,
                env,
                old_env,
                rhs,
                path_cond,
                check_safety,
                inline_depth,
                safety_out,
            )?;
            match op {
                BinaryOp::Add => Ok(SmtVal::Int(SmtExpr::Add(
                    Box::new(l.as_int()?),
                    Box::new(r.as_int()?),
                ))),
                BinaryOp::Sub => Ok(SmtVal::Int(SmtExpr::Sub(
                    Box::new(l.as_int()?),
                    Box::new(r.as_int()?),
                ))),
                BinaryOp::Mul => Ok(SmtVal::Int(SmtExpr::Mul(
                    Box::new(l.as_int()?),
                    Box::new(r.as_int()?),
                ))),
                BinaryOp::Div | BinaryOp::Rem => {
                    let le = l.as_int()?;
                    let re = r.as_int()?;
                    if check_safety && !matches!(re, SmtExpr::Int(n) if n != 0) {
                        safety_out.push((
                            "division by zero check".to_string(),
                            path_cond.clone(),
                            SmtExpr::Ne(Box::new(re.clone()), Box::new(SmtExpr::Int(0))),
                        ));
                    }
                    let expr = if *op == BinaryOp::Div {
                        SmtExpr::Div(Box::new(le), Box::new(re))
                    } else {
                        SmtExpr::Mod(Box::new(le), Box::new(re))
                    };
                    Ok(SmtVal::Int(expr))
                }
                BinaryOp::Lt => Ok(SmtVal::Bool(SmtExpr::Lt(
                    Box::new(l.as_int()?),
                    Box::new(r.as_int()?),
                ))),
                BinaryOp::Le => Ok(SmtVal::Bool(SmtExpr::Le(
                    Box::new(l.as_int()?),
                    Box::new(r.as_int()?),
                ))),
                BinaryOp::Gt => Ok(SmtVal::Bool(SmtExpr::Gt(
                    Box::new(l.as_int()?),
                    Box::new(r.as_int()?),
                ))),
                BinaryOp::Ge => Ok(SmtVal::Bool(SmtExpr::Ge(
                    Box::new(l.as_int()?),
                    Box::new(r.as_int()?),
                ))),
                BinaryOp::Eq => Ok(SmtVal::Bool(l.eq_expr(&r)?)),
                BinaryOp::Ne => Ok(SmtVal::Bool(SmtExpr::not(l.eq_expr(&r)?))),
                BinaryOp::And => Ok(SmtVal::Bool(SmtExpr::and(vec![l.as_bool()?, r.as_bool()?]))),
                BinaryOp::Or => Ok(SmtVal::Bool(SmtExpr::or(vec![l.as_bool()?, r.as_bool()?]))),
                BinaryOp::Range => Ok(SmtVal::Range {
                    start: l.as_int()?,
                    end: r.as_int()?,
                }),
                BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::BitAnd
                | BinaryOp::Shl
                | BinaryOp::Shr => {
                    Err(format!("bitwise operator `{op:?}` not supported in Tier 3"))
                }
            }
        }
        Rvalue::WrapOption(Some(inner_op)) => {
            let inner = eval_operand(
                ctx,
                func,
                env,
                old_env,
                inner_op,
                path_cond,
                check_safety,
                inline_depth,
                safety_out,
            )?;
            Ok(SmtVal::Option {
                is_some: SmtExpr::Bool(true),
                val: Box::new(inner),
            })
        }
        Rvalue::WrapOption(None) => {
            let inner_ty = match dst_ty {
                Some(Ty::Named { name, args }) if name == "Option" => args.first(),
                _ => None,
            }
            .ok_or_else(|| "Option::None missing destination inner type".to_string())?;
            Ok(SmtVal::Option {
                is_some: SmtExpr::Bool(false),
                val: Box::new(ctx.default_smt_val(inner_ty)?),
            })
        }
        Rvalue::MatchTest { scrutinee, test } => {
            let val = eval_operand(
                ctx,
                func,
                env,
                old_env,
                scrutinee,
                path_cond,
                check_safety,
                inline_depth,
                safety_out,
            )?;
            match (test, val) {
                (MatchTestKind::IsSome, SmtVal::Option { is_some, .. }) => {
                    Ok(SmtVal::Bool(is_some))
                }
                (MatchTestKind::IsNone, SmtVal::Option { is_some, .. }) => {
                    Ok(SmtVal::Bool(SmtExpr::not(is_some)))
                }
                (MatchTestKind::Bool(b), SmtVal::Bool(expr)) => {
                    Ok(SmtVal::Bool(if *b { expr } else { SmtExpr::not(expr) }))
                }
                (MatchTestKind::Int(n), SmtVal::Int(expr)) => Ok(SmtVal::Bool(SmtExpr::Eq(
                    Box::new(expr),
                    Box::new(SmtExpr::Int(*n)),
                ))),
                _ => Err(format!("unsupported match test `{test}` in Tier 3 SMT")),
            }
        }
        Rvalue::ExtractField { base, index } => {
            let val = eval_operand(
                ctx,
                func,
                env,
                old_env,
                base,
                path_cond,
                check_safety,
                inline_depth,
                safety_out,
            )?;
            match val {
                SmtVal::Option { val: inner, .. } if *index == 0 => Ok(*inner),
                SmtVal::Tuple(mut elems) if *index < elems.len() => Ok(elems.swap_remove(*index)),
                SmtVal::Range { start, end } => match *index {
                    0 => Ok(SmtVal::Int(start)),
                    1 => Ok(SmtVal::Int(end)),
                    _ => Err(format!("invalid range extract index {index}")),
                },
                _ => Err(format!("unsupported ExtractField({index}) in Tier 3 SMT")),
            }
        }
        Rvalue::Len(op) => {
            let val = eval_operand(
                ctx,
                func,
                env,
                old_env,
                op,
                path_cond,
                check_safety,
                inline_depth,
                safety_out,
            )?;
            match val {
                SmtVal::Slice { len, .. } => Ok(SmtVal::Int(len)),
                _ => Err("Rvalue::Len on unsupported value in Tier 3 SMT".to_string()),
            }
        }
        Rvalue::Tuple(ops) => {
            let mut vals = Vec::with_capacity(ops.len());
            for op in ops {
                vals.push(eval_operand(
                    ctx,
                    func,
                    env,
                    old_env,
                    op,
                    path_cond,
                    check_safety,
                    inline_depth,
                    safety_out,
                )?);
            }
            Ok(SmtVal::Tuple(vals))
        }
        Rvalue::Struct { type_name, fields } => {
            let mut out_fields = Vec::with_capacity(fields.len());
            for (fname, fop) in fields {
                let fval = eval_operand(
                    ctx,
                    func,
                    env,
                    old_env,
                    fop,
                    path_cond,
                    check_safety,
                    inline_depth,
                    safety_out,
                )?;
                out_fields.push((fname.clone(), fval));
            }
            Ok(SmtVal::Struct {
                type_name: type_name.clone(),
                fields: out_fields,
            })
        }
        Rvalue::Closure { fn_id, captures } => {
            let mut cap_vals = Vec::with_capacity(captures.len());
            for (cname, cop) in captures {
                let cval = eval_operand(
                    ctx,
                    func,
                    env,
                    old_env,
                    cop,
                    path_cond,
                    check_safety,
                    inline_depth,
                    safety_out,
                )?;
                cap_vals.push((cname.clone(), cval));
            }
            Ok(SmtVal::Closure {
                fn_id: *fn_id,
                captures: cap_vals,
            })
        }
        Rvalue::ReadOld(slot) => old_env
            .get(slot)
            .cloned()
            .ok_or_else(|| format!("missing old capture `{slot}`")),
        Rvalue::ReadConst(name) => {
            let Some(&init_fn_id) = ctx.program.consts.get(name) else {
                return Err(format!("missing const `{name}`"));
            };
            let Some(init_fn) = ctx.program.get_fn(init_fn_id) else {
                return Err(format!("missing const init fn `{name}`"));
            };
            eval_pure_fn_value(
                ctx,
                init_fn,
                &[],
                old_env,
                path_cond,
                check_safety,
                inline_depth,
                safety_out,
            )
        }
        other => Err(format!("unsupported rvalue `{other}` in Tier 3 SMT")),
    }
}

fn select_logic(decls: &[SmtDecl], obligations: &[Obligation]) -> &'static str {
    let nonlinear_decl = decls.iter().any(|d| match d {
        SmtDecl::Const { .. } => false,
        SmtDecl::Axiom(e) => e.uses_nonlinear(),
    });
    let nonlinear_vc = obligations.iter().any(|o| o.vc.uses_nonlinear());
    if nonlinear_decl || nonlinear_vc {
        "AUFNIA"
    } else {
        "AUFLIA"
    }
}

fn render_preamble(decls: &[SmtDecl], logic: &str) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "(set-logic {logic})");
    let _ = writeln!(out, "(set-option :produce-models true)");
    for decl in decls {
        match decl {
            SmtDecl::Const { name, sort } => {
                let _ = writeln!(out, "(declare-const {name} {})", sort.render());
            }
            SmtDecl::Axiom(expr) => {
                let _ = writeln!(out, "(assert {})", expr.render());
            }
        }
    }
    out
}

fn render_smt2_script(decls: &[SmtDecl], obligations: &[Obligation]) -> String {
    let logic = select_logic(decls, obligations);
    let mut out = render_preamble(decls, logic);
    for (idx, ob) in obligations.iter().enumerate() {
        let _ = writeln!(out, "; Obligation {idx}: {}", ob.label);
        let _ = writeln!(out, "(push)");
        let _ = writeln!(out, "(assert (not {}))", ob.vc.render());
        let _ = writeln!(out, "(echo \"OBLIGATION_{idx}\")");
        let _ = writeln!(out, "(check-sat)");
        let _ = writeln!(out, "(pop)");
    }
    out
}

fn invoke_z3(z3_bin: &str, script: &str, timeout_ms: u64) -> Result<String, std::io::Error> {
    let mut cmd = Command::new(z3_bin);
    cmd.arg("-in");
    if timeout_ms > 0 {
        cmd.arg(format!("-t:{timeout_ms}"));
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(script.as_bytes())?;
    }
    let output = child.wait_with_output()?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if stdout.trim().is_empty() && !stderr.trim().is_empty() {
        return Ok(stderr);
    }
    if !stderr.trim().is_empty() {
        return Ok(format!("{stdout}\n{stderr}"));
    }
    Ok(stdout)
}

fn run_z3_obligations(
    z3_bin: &str,
    decls: &[SmtDecl],
    obligations: &[Obligation],
    script: &str,
    timeout_ms: u64,
) -> SmtStatus {
    let stdout = match invoke_z3(z3_bin, script, timeout_ms) {
        Ok(s) => s,
        Err(e) if e.kind() == ErrorKind::NotFound => return SmtStatus::SolverUnavailable,
        Err(e) => return SmtStatus::Unknown(format!("failed running z3: {e}")),
    };

    let mut statuses: Vec<Option<String>> = vec![None; obligations.len()];
    let mut current_idx: Option<usize> = None;
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if let Some(rest) = line.strip_prefix("OBLIGATION_") {
            current_idx = rest.parse::<usize>().ok();
            continue;
        }
        if matches!(line, "unsat" | "sat" | "unknown") {
            if let Some(idx) = current_idx.take() {
                if let Some(slot) = statuses.get_mut(idx) {
                    *slot = Some(line.to_string());
                }
            }
        }
    }

    for (idx, st) in statuses.iter().enumerate() {
        match st.as_deref() {
            Some("unsat") => {}
            Some("sat") => {
                let model = fetch_counterexample_model(z3_bin, decls, obligations, idx, timeout_ms);
                let label = &obligations[idx].label;
                return SmtStatus::Counterexample(format!("obligation `{label}` failed:\n{model}"));
            }
            Some("unknown") => {
                let label = &obligations[idx].label;
                return SmtStatus::Unknown(format!("z3 returned unknown for obligation `{label}`"));
            }
            _ => {
                let label = &obligations[idx].label;
                return SmtStatus::Unknown(format!(
                    "unexpected z3 output for obligation `{label}`:\n{}",
                    stdout.trim()
                ));
            }
        }
    }

    SmtStatus::Proved
}

fn fetch_counterexample_model(
    z3_bin: &str,
    decls: &[SmtDecl],
    obligations: &[Obligation],
    idx: usize,
    timeout_ms: u64,
) -> String {
    let logic = select_logic(decls, &obligations[idx..=idx]);
    let mut single = render_preamble(decls, logic);
    let _ = writeln!(single, "(assert (not {}))", obligations[idx].vc.render());
    let _ = writeln!(single, "(check-sat)");
    let _ = writeln!(single, "(get-model)");
    match invoke_z3(z3_bin, &single, timeout_ms) {
        Ok(out) => {
            let trimmed = out.trim();
            trimmed
                .strip_prefix("sat")
                .map(str::trim)
                .unwrap_or(trimmed)
                .to_string()
        }
        Err(e) => format!("(could not extract model: {e})"),
    }
}
