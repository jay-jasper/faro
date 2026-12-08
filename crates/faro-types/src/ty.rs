use faro_syntax::ast::ParamMode;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrimTy {
    U8,
    U16,
    U32,
    U64,
    Usize,
    I8,
    I16,
    I32,
    I64,
    Isize,
    F32,
    F64,
    Bool,
    Char,
    Never,
    StaticStr,
    Str,
    String,
    Unit,
}

impl PrimTy {
    pub fn from_name(s: &str) -> Option<Self> {
        Some(match s {
            "u8" => Self::U8,
            "u16" => Self::U16,
            "u32" => Self::U32,
            "u64" => Self::U64,
            "usize" => Self::Usize,
            "i8" => Self::I8,
            "i16" => Self::I16,
            "i32" => Self::I32,
            "i64" => Self::I64,
            "isize" => Self::Isize,
            "f32" => Self::F32,
            "f64" => Self::F64,
            "bool" => Self::Bool,
            "char" => Self::Char,
            "Never" => Self::Never,
            "str" => Self::Str,
            "String" => Self::String,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::Usize => "usize",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::Isize => "isize",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Bool => "bool",
            Self::Char => "char",
            Self::Never => "Never",
            Self::StaticStr => "static str",
            Self::Str => "str",
            Self::String => "String",
            Self::Unit => "()",
        }
    }

    pub fn is_int(self) -> bool {
        matches!(
            self,
            Self::U8
                | Self::U16
                | Self::U32
                | Self::U64
                | Self::Usize
                | Self::I8
                | Self::I16
                | Self::I32
                | Self::I64
                | Self::Isize
        )
    }

    pub fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }

    pub fn is_numeric(self) -> bool {
        self.is_int() || self.is_float()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetTy {
    pub ty: Ty,
    pub errors: BTreeSet<String>,
}

impl RetTy {
    pub fn pure(ty: Ty) -> Self {
        Self {
            ty,
            errors: BTreeSet::new(),
        }
    }

    pub fn unit() -> Self {
        Self::pure(Ty::Prim(PrimTy::Unit))
    }

    pub fn subst(&self, map: &HashMap<String, Ty>) -> Self {
        Self {
            ty: self.ty.subst(map),
            errors: self.errors.clone(),
        }
    }

    pub fn display(&self) -> String {
        if self.errors.is_empty() {
            self.ty.display()
        } else {
            let errs: Vec<&str> = self.errors.iter().map(String::as_str).collect();
            format!("{} ! {}", self.ty.display(), errs.join(" | "))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    Prim(PrimTy),
    Named {
        name: String,
        args: Vec<Ty>,
    },
    Tuple(Vec<Ty>),
    Array(Box<Ty>, usize),
    Fn {
        params: Vec<(ParamMode, Ty)>,
        ret: Box<RetTy>,
        uses: Vec<String>,
    },
    TypeParam(String),
    Range(Box<Ty>),
    /// Untyped integer literal (e.g. `0`, `0x20`) awaiting contextual numeric type
    IntVar,
    /// Untyped float literal awaiting `f32`/`f64`
    FloatVar,
    /// String literal awaiting `static str`, `str`, or `String`
    StrLit,
    /// Multi-error union bound by `Err(e)` or `onfail`
    ErrorUnion(BTreeSet<String>),
    Error,
}

impl Ty {
    pub fn is_error(&self) -> bool {
        matches!(self, Ty::Error)
    }

    pub fn is_int_like(&self) -> bool {
        matches!(self, Ty::IntVar) || matches!(self, Ty::Prim(p) if p.is_int())
    }

    pub fn is_float_like(&self) -> bool {
        matches!(self, Ty::FloatVar) || matches!(self, Ty::Prim(p) if p.is_float())
    }

    pub fn is_numeric_like(&self) -> bool {
        self.is_int_like() || self.is_float_like()
    }

    pub fn is_never(&self) -> bool {
        matches!(self, Ty::Prim(PrimTy::Never))
    }

    pub fn display(&self) -> String {
        match self {
            Ty::Prim(p) => p.name().to_string(),
            Ty::Named { name, args } => {
                if args.is_empty() {
                    name.clone()
                } else {
                    let rendered: Vec<String> = args.iter().map(Ty::display).collect();
                    format!("{name}<{}>", rendered.join(", "))
                }
            }
            Ty::Tuple(elems) => {
                let rendered: Vec<String> = elems.iter().map(Ty::display).collect();
                format!("({})", rendered.join(", "))
            }
            Ty::Array(elem, len) => format!("[{}; {len}]", elem.display()),
            Ty::Fn { params, ret, uses } => {
                let ps: Vec<String> = params
                    .iter()
                    .map(|(m, t)| match m {
                        ParamMode::Borrow => t.display(),
                        ParamMode::Inout => format!("inout {}", t.display()),
                        ParamMode::Take => format!("take {}", t.display()),
                    })
                    .collect();
                let uses_part = if uses.is_empty() {
                    String::new()
                } else {
                    format!(" uses [{}]", uses.join(", "))
                };
                format!("fn({}) -> {}{}", ps.join(", "), ret.display(), uses_part)
            }
            Ty::TypeParam(name) => name.clone(),
            Ty::Range(inner) => format!("Range<{}>", inner.display()),
            Ty::IntVar => "{integer}".to_string(),
            Ty::FloatVar => "{float}".to_string(),
            Ty::StrLit => "static str".to_string(),
            Ty::ErrorUnion(errs) => {
                let rendered: Vec<&str> = errs.iter().map(String::as_str).collect();
                rendered.join(" | ")
            }
            Ty::Error => "<error>".to_string(),
        }
    }

    pub fn subst(&self, map: &HashMap<String, Ty>) -> Ty {
        match self {
            Ty::TypeParam(name) => map.get(name).cloned().unwrap_or_else(|| self.clone()),
            Ty::Named { name, args } => Ty::Named {
                name: name.clone(),
                args: args.iter().map(|a| a.subst(map)).collect(),
            },
            Ty::Tuple(elems) => Ty::Tuple(elems.iter().map(|e| e.subst(map)).collect()),
            Ty::Array(elem, len) => Ty::Array(Box::new(elem.subst(map)), *len),
            Ty::Fn { params, ret, uses } => Ty::Fn {
                params: params.iter().map(|(m, t)| (*m, t.subst(map))).collect(),
                ret: Box::new(ret.subst(map)),
                uses: uses.clone(),
            },
            Ty::Range(inner) => Ty::Range(Box::new(inner.subst(map))),
            Ty::ErrorUnion(errs) => Ty::ErrorUnion(errs.clone()),
            other => other.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueForm {
    Trivial,
    Shared,
    Owned,
    Unique,
    View,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeProperties {
    pub form: ValueForm,
    pub sendable: bool,
    pub deeply_immutable: bool,
    pub structural_eq: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_primitive_names() {
        for name in [
            "u8", "u16", "u32", "u64", "usize", "i8", "i16", "i32", "i64", "isize", "f32", "f64",
            "bool", "char", "Never", "str", "String",
        ] {
            assert!(PrimTy::from_name(name).is_some(), "missing prim {name}");
        }
        assert!(PrimTy::U64.is_int());
        assert!(PrimTy::F64.is_float());
        assert!(!PrimTy::Bool.is_numeric());
        assert_eq!(PrimTy::from_name("Account"), None);
    }

    #[test]
    fn substitutes_type_parameters_recursively() {
        let mut map = HashMap::new();
        map.insert("T".into(), Ty::Prim(PrimTy::U32));
        let generic = Ty::Named {
            name: "Option".into(),
            args: vec![Ty::Named {
                name: "Ref".into(),
                args: vec![Ty::TypeParam("T".into())],
            }],
        };
        let inst = generic.subst(&map);
        assert_eq!(inst.display(), "Option<Ref<u32>>");
    }

    #[test]
    fn formats_fallible_fn_type() {
        let mut errs = BTreeSet::new();
        errs.insert("DbErr".into());
        errs.insert("ApiErr".into());
        let f = Ty::Fn {
            params: vec![(ParamMode::Inout, Ty::Prim(PrimTy::U64))],
            ret: Box::new(RetTy {
                ty: Ty::Prim(PrimTy::Bool),
                errors: errs,
            }),
            uses: vec!["Clock".into()],
        };
        assert_eq!(
            f.display(),
            "fn(inout u64) -> bool ! ApiErr | DbErr uses [Clock]"
        );
    }
}
