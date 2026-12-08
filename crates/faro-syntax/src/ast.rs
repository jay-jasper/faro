use faro_diag::Span;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    pub name: String,
    pub args: Vec<AttrArg>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttrArg {
    Ident(String),
    Int(String),
    Float(String),
    Str(String),
    Char(String),
    Bool(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub kind: ItemKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemKind {
    Fn(FnDecl),
    Struct(StructDecl),
    Enum(EnumDecl),
    Trait(TraitDecl),
    Impl(ImplDecl),
    Cap(CapDecl),
    TypeAlias(TypeAliasDecl),
    Const(ConstDecl),
    Static(StaticDecl),
    Extern(ExternBlock),
    Use(UseDecl),
    Mod(ModDecl),
    Comptime(Block),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnDecl {
    pub sig: FnSig,
    pub contract: Option<Contract>,
    pub body: Block,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnSig {
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub ret: Option<RetType>,
    pub uses: Vec<TypePath>,
    pub has_uses_clause: bool,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenericParam {
    Type {
        name: String,
        bounds: Vec<TypeBound>,
        span: Span,
    },
    Cap {
        name: String,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeBound {
    pub path: TypePath,
    pub args: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamMode {
    Borrow,
    Inout,
    Take,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Param {
    SelfParam {
        mode: ParamMode,
        span: Span,
    },
    Named {
        mode: ParamMode,
        name: String,
        ty: TypeExpr,
        span: Span,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetType {
    pub ty: TypeExpr,
    pub errors: Vec<TypePath>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    pub clauses: Vec<ContractClause>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContractClause {
    Require(Expr, Span),
    Ensure(Expr, Span),
    Onfail(Expr, Span),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructMod {
    None,
    Unique,
    View,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructDecl {
    pub modifier: StructMod,
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub members: Vec<StructMember>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StructMember {
    Field(FieldDecl),
    Invariant(Expr, Span),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldDecl {
    pub is_pub: bool,
    pub name: String,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumDecl {
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub variants: Vec<EnumVariant>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumVariant {
    pub name: String,
    pub payload: Vec<TypeExpr>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraitDecl {
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub methods: Vec<FnSig>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplDecl {
    pub generics: Vec<GenericParam>,
    pub target_or_trait: TypeExpr,
    pub for_type: Option<TypeExpr>,
    pub uses: Vec<TypePath>,
    pub methods: Vec<ImplMethod>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplMethod {
    pub attrs: Vec<Attr>,
    pub is_pub: bool,
    pub func: FnDecl,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapDecl {
    pub name: String,
    pub body: CapBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapBody {
    Ops(Vec<FnSig>),
    Alias(Vec<TypePath>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypeAliasDecl {
    pub name: String,
    pub generics: Vec<GenericParam>,
    pub ty: TypeExpr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConstDecl {
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StaticDecl {
    pub is_mut: bool,
    pub name: String,
    pub ty: TypeExpr,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternBlock {
    pub abi: String,
    pub sigs: Vec<FnSig>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseDecl {
    pub tree: UseTree,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UseTree {
    pub prefix: Vec<String>,
    pub group: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModDecl {
    pub name: String,
    pub items: Option<Vec<Item>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypePath {
    pub segments: Vec<String>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FnParamType {
    pub mode: ParamMode,
    pub ty: TypeExpr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeExpr {
    Named {
        path: TypePath,
        args: Vec<TypeExpr>,
        span: Span,
    },
    Static {
        inner: Box<TypeExpr>,
        span: Span,
    },
    Tuple {
        elems: Vec<TypeExpr>,
        span: Span,
    },
    Array {
        elem: Box<TypeExpr>,
        len: Box<Expr>,
        span: Span,
    },
    Fn {
        params: Vec<FnParamType>,
        ret: Option<Box<RetType>>,
        uses: Vec<TypePath>,
        span: Span,
    },
    Error(Span),
}

impl TypeExpr {
    pub fn span(&self) -> &Span {
        match self {
            TypeExpr::Named { span, .. }
            | TypeExpr::Static { span, .. }
            | TypeExpr::Tuple { span, .. }
            | TypeExpr::Array { span, .. }
            | TypeExpr::Fn { span, .. }
            | TypeExpr::Error(span) => span,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub stmts: Vec<Stmt>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StmtKind {
    Let {
        is_mut: bool,
        pattern: Pattern,
        ty: Option<TypeExpr>,
        value: Expr,
    },
    Return(Option<Expr>),
    Fail(Expr),
    Break,
    Continue,
    While {
        cond: Expr,
        clauses: Vec<LoopClause>,
        body: Block,
    },
    For {
        is_inout: bool,
        pattern: Pattern,
        iter: Expr,
        body: Block,
    },
    With {
        bindings: Vec<WithBinding>,
        body: Block,
    },
    Assign {
        target: Expr,
        value: Expr,
    },
    Expr(Expr),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopClause {
    Invariant(Expr, Span),
    Decreases(Expr, Span),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WithBinding {
    pub cap_name: String,
    pub is_inout: bool,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnaryOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinaryOp {
    Or,
    And,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Range,
    BitOr,
    BitXor,
    BitAnd,
    Shl,
    Shr,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallArg {
    pub name: Option<String>,
    pub is_inout: bool,
    pub value: Expr,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClosureParam {
    pub is_inout: bool,
    pub name: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchArm {
    pub pattern: Pattern,
    pub body: ArmBody,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArmBody {
    Expr(Expr),
    Fail(Expr),
    Return(Option<Expr>),
    Break,
    Continue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExprKind {
    Ident(String),
    SelfRef,
    Int(String),
    Float(String),
    Str(String),
    Char(String),
    Bool(bool),
    Tuple(Vec<Expr>),
    Array(Vec<Expr>),
    ArrayRepeat {
        elem: Box<Expr>,
        count: Box<Expr>,
    },
    Unary {
        op: UnaryOp,
        expr: Box<Expr>,
    },
    Binary {
        op: BinaryOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
    },
    Field {
        base: Box<Expr>,
        field: String,
    },
    Await(Box<Expr>),
    Try(Box<Expr>),
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
    },
    Call {
        callee: Box<Expr>,
        args: Vec<CallArg>,
    },
    Closure {
        params: Vec<ClosureParam>,
        body: Box<Expr>,
    },
    If {
        cond: Box<Expr>,
        then_block: Block,
        else_branch: Option<Box<Expr>>,
    },
    Match {
        scrutinee: Box<Expr>,
        arms: Vec<MatchArm>,
    },
    Unsafe(Block),
    Comptime(Block),
    Block(Block),
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternKind {
    Ident(String),
    Path(Vec<String>),
    Call {
        path: Vec<String>,
        args: Vec<Pattern>,
    },
    Tuple(Vec<Pattern>),
    Int(String),
    Float(String),
    Str(String),
    Char(String),
    Bool(bool),
    Error,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_expr_span_returns_inner_span() {
        let s = Span::new("t.faro", 0, 3);
        let t = TypeExpr::Named {
            path: TypePath {
                segments: vec!["u64".into()],
                span: s.clone(),
            },
            args: vec![],
            span: s.clone(),
        };
        assert_eq!(t.span(), &s);
    }

    #[test]
    fn type_expr_span_covers_all_variants_and_decls() {
        let s_named = Span::new("t.faro", 0, 3);
        let named = TypeExpr::Named {
            path: TypePath {
                segments: vec!["u64".into()],
                span: s_named.clone(),
            },
            args: vec![],
            span: s_named.clone(),
        };
        assert_eq!(named.span(), &s_named);

        let s_static = Span::new("t.faro", 4, 14);
        let static_ty = TypeExpr::Static {
            inner: Box::new(named.clone()),
            span: s_static.clone(),
        };
        assert_eq!(static_ty.span(), &s_static);

        let s_tuple = Span::new("t.faro", 15, 25);
        let tuple_ty = TypeExpr::Tuple {
            elems: vec![named.clone(), static_ty.clone()],
            span: s_tuple.clone(),
        };
        assert_eq!(tuple_ty.span(), &s_tuple);

        let s_array = Span::new("t.faro", 26, 35);
        let array_ty = TypeExpr::Array {
            elem: Box::new(named.clone()),
            len: Box::new(Expr {
                kind: ExprKind::Int("4".into()),
                span: Span::new("t.faro", 32, 33),
            }),
            span: s_array.clone(),
        };
        assert_eq!(array_ty.span(), &s_array);

        let s_fn = Span::new("t.faro", 36, 60);
        let fn_ty = TypeExpr::Fn {
            params: vec![FnParamType {
                mode: ParamMode::Inout,
                ty: named.clone(),
            }],
            ret: Some(Box::new(RetType {
                ty: named.clone(),
                errors: vec![TypePath {
                    segments: vec!["IoError".into()],
                    span: Span::new("t.faro", 50, 57),
                }],
                span: Span::new("t.faro", 45, 57),
            })),
            uses: vec![TypePath {
                segments: vec!["Log".into()],
                span: Span::new("t.faro", 58, 60),
            }],
            span: s_fn.clone(),
        };
        assert_eq!(fn_ty.span(), &s_fn);

        let s_err = Span::new("t.faro", 61, 65);
        let err_ty = TypeExpr::Error(s_err.clone());
        assert_eq!(err_ty.span(), &s_err);

        let impl_decl = ImplDecl {
            generics: vec![GenericParam::Cap {
                name: "E".into(),
                span: Span::new("t.faro", 70, 75),
            }],
            target_or_trait: named.clone(),
            for_type: Some(tuple_ty),
            uses: vec![TypePath {
                segments: vec!["E".into()],
                span: Span::new("t.faro", 80, 81),
            }],
            methods: vec![ImplMethod {
                attrs: vec![],
                is_pub: true,
                func: FnDecl {
                    sig: FnSig {
                        name: "update".into(),
                        generics: vec![],
                        params: vec![Param::SelfParam {
                            mode: ParamMode::Inout,
                            span: Span::new("t.faro", 90, 100),
                        }],
                        ret: None,
                        uses: vec![],
                        has_uses_clause: true,
                        span: Span::new("t.faro", 85, 105),
                    },
                    contract: None,
                    body: Block {
                        stmts: vec![],
                        span: Span::new("t.faro", 106, 108),
                    },
                    span: Span::new("t.faro", 85, 108),
                },
            }],
            span: Span::new("t.faro", 66, 110),
        };
        assert_eq!(impl_decl.methods.len(), 1);
        assert!(impl_decl.methods[0].func.sig.has_uses_clause);

        let cap_decl = CapDecl {
            name: "NetIo".into(),
            body: CapBody::Alias(vec![
                TypePath {
                    segments: vec!["Net".into()],
                    span: Span::new("t.faro", 115, 118),
                },
                TypePath {
                    segments: vec!["Clock".into()],
                    span: Span::new("t.faro", 120, 125),
                },
            ]),
            span: Span::new("t.faro", 111, 126),
        };
        assert!(matches!(cap_decl.body, CapBody::Alias(ref caps) if caps.len() == 2));

        let mod_decl = ModDecl {
            name: "inner".into(),
            items: Some(vec![Item {
                attrs: vec![],
                is_pub: false,
                kind: ItemKind::Cap(cap_decl),
                span: Span::new("t.faro", 111, 126),
            }]),
            span: Span::new("t.faro", 110, 130),
        };
        assert_eq!(mod_decl.items.as_ref().map(Vec::len), Some(1));
    }
}
