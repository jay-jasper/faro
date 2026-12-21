use faro_diag::Span;
use faro_syntax::ast::{BinaryOp, ParamMode, UnaryOp};
use faro_types::ty::Ty;
use std::collections::BTreeMap;
use std::fmt;

/// Unique identifier of a MIR function within a [`MirProgram`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MirFnId(pub usize);

impl fmt::Display for MirFnId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "fn#{}", self.0)
    }
}

/// Identifier of a [`BasicBlock`] within a [`MirFn`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub usize);

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bb{}", self.0)
    }
}

/// Identifier of a [`MirLocal`] slot within a [`MirFn`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalId(pub usize);

impl fmt::Display for LocalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "_{}", self.0)
    }
}

/// Kind of contract or loop specification clause lowered to MIR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ContractKind {
    Require,
    Ensure,
    Onfail,
    LoopInvariant,
    LoopDecreases,
}

impl ContractKind {
    /// Returns the Faro source keyword for this contract clause kind.
    pub fn as_str(self) -> &'static str {
        match self {
            ContractKind::Require => "require",
            ContractKind::Ensure => "ensure",
            ContractKind::Onfail => "onfail",
            ContractKind::LoopInvariant => "invariant",
            ContractKind::LoopDecreases => "decreases",
        }
    }
}

impl fmt::Display for ContractKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Complete lowered MIR representation of a Faro workspace.
#[derive(Debug, Clone, PartialEq)]
pub struct MirProgram {
    pub fns: Vec<MirFn>,
    pub fn_by_key: BTreeMap<(String, String), MirFnId>,
    pub pub_fn_by_name: BTreeMap<String, MirFnId>,
    pub structs: BTreeMap<String, MirStructDef>,
    pub enums: BTreeMap<String, Vec<String>>,
    pub enum_payloads: BTreeMap<String, BTreeMap<String, Vec<Ty>>>,
    pub cap_impls: BTreeMap<(String, String), BTreeMap<String, MirFnId>>,
    pub consts: BTreeMap<String, MirFnId>,
    pub statics: Vec<MirStaticDef>,
    pub extern_fns: Vec<MirExternFn>,
    pub tests: Vec<MirFnId>,
    pub entry_main: Option<MirFnId>,
    pub panic_handler: Option<MirFnId>,
    pub comptime_asserts: Vec<MirComptimeSizeAssert>,
}

impl Default for MirProgram {
    fn default() -> Self {
        Self::new()
    }
}

impl MirProgram {
    /// Creates an empty [`MirProgram`].
    pub fn new() -> Self {
        Self {
            fns: Vec::new(),
            fn_by_key: BTreeMap::new(),
            pub_fn_by_name: BTreeMap::new(),
            structs: BTreeMap::new(),
            enums: BTreeMap::new(),
            enum_payloads: BTreeMap::new(),
            cap_impls: BTreeMap::new(),
            consts: BTreeMap::new(),
            statics: Vec::new(),
            extern_fns: Vec::new(),
            tests: Vec::new(),
            entry_main: None,
            panic_handler: None,
            comptime_asserts: Vec::new(),
        }
    }

    /// Allocates a [`MirFnId`], stores `func` in `fns`, registers `@test` entries, and returns its id.
    pub fn alloc_fn(&mut self, mut func: MirFn) -> MirFnId {
        let id = MirFnId(self.fns.len());
        func.id = id;
        if func.is_test {
            self.tests.push(id);
        }
        self.fns.push(func);
        id
    }

    /// Returns a reference to the function with `id`, if present.
    pub fn get_fn(&self, id: MirFnId) -> Option<&MirFn> {
        self.fns.get(id.0)
    }

    /// Returns a mutable reference to the function with `id`, if present.
    pub fn get_fn_mut(&mut self, id: MirFnId) -> Option<&mut MirFn> {
        self.fns.get_mut(id.0)
    }

    /// Canonical key namespace for `impl Trait for Owner` methods in `fn_by_key`.
    pub fn trait_impl_scope(trait_name: &str, owner: &str) -> String {
        format!("{trait_name}::{owner}")
    }

    /// Looks up a function by `(scope, name)` and falls back to public top-level functions.
    pub fn lookup_fn(&self, scope: &str, name: &str) -> Option<MirFnId> {
        self.fn_by_key
            .get(&(scope.to_string(), name.to_string()))
            .copied()
            .or_else(|| self.pub_fn_by_name.get(name).copied())
    }

    /// Looks up an inherent method `owner.method`.
    pub fn lookup_method(&self, owner: &str, method: &str) -> Option<MirFnId> {
        self.fn_by_key
            .get(&(owner.to_string(), method.to_string()))
            .copied()
    }

    /// Looks up a trait method implementation `impl trait_name for owner { fn method ... }`.
    pub fn lookup_trait_method(
        &self,
        trait_name: &str,
        owner: &str,
        method: &str,
    ) -> Option<MirFnId> {
        self.fn_by_key
            .get(&(
                Self::trait_impl_scope(trait_name, owner),
                method.to_string(),
            ))
            .copied()
    }

    /// Looks up a capability operation on `(cap_name, impl_type)`.
    pub fn lookup_cap_op(&self, cap_name: &str, impl_type: &str, op_name: &str) -> Option<MirFnId> {
        self.cap_impls
            .get(&(cap_name.to_string(), impl_type.to_string()))
            .and_then(|ops| ops.get(op_name))
            .copied()
    }
}

/// Struct metadata preserved in MIR for field ordering, invariants, layout, and `unique` discard.
#[derive(Debug, Clone, PartialEq)]
pub struct MirStructDef {
    pub name: String,
    pub module_id: String,
    pub is_pub: bool,
    pub fields: Vec<(String, Ty)>,
    pub is_unique: bool,
    pub is_repr_c: bool,
    pub is_packed: bool,
    pub align: Option<usize>,
    pub invariants: Vec<MirContractClause>,
    pub discard_fn: Option<MirFnId>,
}

/// External C/FFI function declaration preserved in MIR.
#[derive(Debug, Clone, PartialEq)]
pub struct MirExternFn {
    pub name: String,
    pub abi: String,
    pub params: Vec<(String, ParamMode, Ty)>,
    pub ret_ty: Ty,
    pub span: Span,
}

/// Compile-time `size_of` or `align_of` assertion preserved in MIR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirComptimeSizeAssert {
    pub type_name: String,
    pub is_align: bool,
    pub expected: usize,
    pub span: Span,
}

/// Lowered `static` global definition and its zero-arg initializer function.
#[derive(Debug, Clone, PartialEq)]
pub struct MirStaticDef {
    pub name: String,
    pub is_mut: bool,
    pub ty: Ty,
    pub init_fn: MirFnId,
}

/// Alias matching the Task 1 interface specification.
pub type MirStaticInit = MirStaticDef;

/// Lowered `const` definition and its zero-arg initializer function.
#[derive(Debug, Clone, PartialEq)]
pub struct MirConstInit {
    pub name: String,
    pub ty: Ty,
    pub init_fn: MirFnId,
    pub span: Span,
}

/// A single lowered MIR function, method, closure body, contract predicate, or initializer.
#[derive(Debug, Clone, PartialEq)]
pub struct MirFn {
    pub id: MirFnId,
    pub name: String,
    pub module_id: String,
    pub owner: Option<String>,
    pub impl_trait: Option<String>,
    pub is_pub: bool,
    pub is_test: bool,
    pub is_verify: bool,
    pub is_fallible: bool,
    pub is_closure: bool,
    pub export_abi: Option<String>,
    pub section: Option<String>,
    pub is_interrupt: bool,
    pub is_panic_handler: bool,
    pub params: Vec<MirParam>,
    pub ret_ty: Ty,
    pub locals: Vec<MirLocal>,
    pub blocks: Vec<BasicBlock>,
    pub requires: Vec<MirContractClause>,
    pub ensures: Vec<MirContractClause>,
    pub onfails: Vec<MirContractClause>,
    pub old_captures: Vec<MirOldCapture>,
    pub span: Span,
}

impl MirFn {
    /// Creates an empty [`MirFn`] with an entry block (`bb0`) terminated by `Unreachable`.
    pub fn new(
        name: impl Into<String>,
        module_id: impl Into<String>,
        ret_ty: Ty,
        span: Span,
    ) -> Self {
        Self {
            id: MirFnId(0),
            name: name.into(),
            module_id: module_id.into(),
            owner: None,
            impl_trait: None,
            is_pub: false,
            is_test: false,
            is_verify: false,
            is_fallible: false,
            is_closure: false,
            export_abi: None,
            section: None,
            is_interrupt: false,
            is_panic_handler: false,
            params: Vec::new(),
            ret_ty,
            locals: Vec::new(),
            blocks: vec![BasicBlock {
                id: BlockId(0),
                stmts: Vec::new(),
                terminator: Terminator::Unreachable,
            }],
            requires: Vec::new(),
            ensures: Vec::new(),
            onfails: Vec::new(),
            old_captures: Vec::new(),
            span,
        }
    }

    /// Returns the entry [`BlockId`] (`bb0`).
    pub fn entry_block(&self) -> BlockId {
        BlockId(0)
    }

    /// Allocates a new local slot and returns its [`LocalId`].
    pub fn alloc_local(
        &mut self,
        name: Option<String>,
        ty: Ty,
        is_mut: bool,
        is_unique: bool,
    ) -> LocalId {
        let id = LocalId(self.locals.len());
        self.locals.push(MirLocal {
            id,
            name,
            ty,
            is_mut,
            is_unique,
        });
        id
    }

    /// Allocates a new basic block with `Terminator::Unreachable` and returns its [`BlockId`].
    pub fn alloc_block(&mut self) -> BlockId {
        let id = BlockId(self.blocks.len());
        self.blocks.push(BasicBlock {
            id,
            stmts: Vec::new(),
            terminator: Terminator::Unreachable,
        });
        id
    }

    /// Appends a statement to basic block `bb`.
    pub fn push_stmt(&mut self, bb: BlockId, stmt: MirStmt) {
        self.blocks[bb.0].stmts.push(stmt);
    }

    /// Sets the terminator of basic block `bb`.
    pub fn set_terminator(&mut self, bb: BlockId, terminator: Terminator) {
        self.blocks[bb.0].terminator = terminator;
    }
}

/// Function parameter descriptor binding a source parameter mode to a local slot.
#[derive(Debug, Clone, PartialEq)]
pub struct MirParam {
    pub local: LocalId,
    pub name: String,
    pub mode: ParamMode,
    pub ty: Ty,
}

/// Local variable or compiler temporary slot within a [`MirFn`].
#[derive(Debug, Clone, PartialEq)]
pub struct MirLocal {
    pub id: LocalId,
    pub name: Option<String>,
    pub ty: Ty,
    pub is_mut: bool,
    pub is_unique: bool,
}

/// Lowered contract or struct invariant predicate backed by a dedicated [`MirFn`].
#[derive(Debug, Clone, PartialEq)]
pub struct MirContractClause {
    pub kind: ContractKind,
    pub index: usize,
    pub label: String,
    pub eval_fn: MirFnId,
    pub span: Span,
}

/// Snapshot expression `old(<expr>)` evaluated at function entry and bound to `slot_name`.
#[derive(Debug, Clone, PartialEq)]
pub struct MirOldCapture {
    pub slot_name: String,
    pub eval_fn: MirFnId,
    pub span: Span,
}

/// A basic block of sequential statements ending in a control-flow [`Terminator`].
#[derive(Debug, Clone, PartialEq)]
pub struct BasicBlock {
    pub id: BlockId,
    pub stmts: Vec<MirStmt>,
    pub terminator: Terminator,
}

/// Memory location rooted at a local slot followed by zero or more [`Projection`]s.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub local: LocalId,
    pub projections: Vec<Projection>,
}

impl Place {
    /// Creates a bare place referencing `local` with no projections.
    pub fn local(local: LocalId) -> Self {
        Self {
            local,
            projections: Vec::new(),
        }
    }

    /// Appends a projection to this place.
    pub fn with_projection(mut self, proj: Projection) -> Self {
        self.projections.push(proj);
        self
    }
}

/// Single step in a [`Place`] projection path.
#[derive(Debug, Clone, PartialEq)]
pub enum Projection {
    Field(String),
    Index(Operand),
    TupleIndex(usize),
    Deref,
}

/// Input value to a MIR operation.
#[derive(Debug, Clone, PartialEq)]
pub enum Operand {
    Copy(Place),
    Move(Place),
    Const(MirConst),
}

/// Constant literal or function reference embedded directly in MIR.
#[derive(Debug, Clone, PartialEq)]
pub enum MirConst {
    Unit,
    Bool(bool),
    Char(char),
    Int(i128, Ty),
    Float(f64, Ty),
    Str(String),
    FnRef(MirFnId),
}

/// Predicate tested by [`Rvalue::MatchTest`] during `match` lowering.
#[derive(Debug, Clone, PartialEq)]
pub enum MatchTestKind {
    Bool(bool),
    Char(char),
    Int(i128),
    Float(f64),
    Str(String),
    IsSome,
    IsNone,
    IsOk,
    IsErr,
    EnumVariant {
        enum_name: Option<String>,
        variant: String,
    },
    TupleLen(usize),
}

/// Right-hand-side expression evaluated to produce a value for [`MirStmt::Assign`].
#[derive(Debug, Clone, PartialEq)]
pub enum Rvalue {
    Use(Operand),
    Unary(UnaryOp, Operand),
    Binary(BinaryOp, Operand, Operand),
    Tuple(Vec<Operand>),
    Array(Vec<Operand>),
    ArrayRepeat {
        elem: Operand,
        count: Operand,
    },
    Struct {
        type_name: String,
        fields: Vec<(String, Operand)>,
    },
    Enum {
        enum_name: String,
        variant: String,
        fields: Vec<Operand>,
    },
    WrapOption(Option<Operand>),
    WrapResult {
        is_ok: bool,
        value: Operand,
    },
    Closure {
        fn_id: MirFnId,
        captures: Vec<(String, Operand)>,
    },
    PlaceRef {
        place: Place,
        is_mut: bool,
    },
    ReadStatic(String),
    ReadConst(String),
    ReadOld(String),
    Len(Operand),
    Discriminant(Operand),
    ExtractField {
        base: Operand,
        index: usize,
    },
    MatchTest {
        scrutinee: Operand,
        test: MatchTestKind,
    },
}

/// Call target for [`Terminator::Call`].
#[derive(Debug, Clone, PartialEq)]
pub enum MirCallee {
    Fn(MirFnId),
    Indirect(Operand),
    CapOp { cap_name: String, op_name: String },
    Builtin { target: String, method: String },
}

/// Call argument pairing the evaluated operand with an optional `inout` write-back place.
#[derive(Debug, Clone, PartialEq)]
pub struct MirArg {
    pub operand: Operand,
    pub inout_place: Option<Place>,
}

/// Straight-line statement inside a [`BasicBlock`].
#[derive(Debug, Clone, PartialEq)]
pub enum MirStmt {
    Assign(Place, Rvalue),
    WriteStatic {
        name: String,
        value: Operand,
    },
    PushCap {
        cap_name: String,
        value: Operand,
        inout_place: Option<Place>,
        span: Span,
    },
    PopCap,
    ContractCheck {
        kind: ContractKind,
        index: usize,
        label: String,
        cond: Operand,
        loop_header: Option<BlockId>,
        span: Span,
    },
    InvariantCheck {
        type_name: String,
        value: Operand,
        is_ctor: bool,
        span: Span,
    },
    DiscardUnique {
        local: LocalId,
        span: Span,
    },
    Nop,
}

/// Control-flow terminator of a [`BasicBlock`].
#[derive(Debug, Clone, PartialEq)]
pub enum Terminator {
    Goto(BlockId),
    Branch {
        cond: Operand,
        then_bb: BlockId,
        else_bb: BlockId,
    },
    Return(Operand),
    Fail(Operand),
    Call {
        callee: MirCallee,
        args: Vec<MirArg>,
        dst: Place,
        next_bb: BlockId,
        unwind_fail_bb: Option<BlockId>,
        span: Span,
    },
    Trap {
        kind: String,
        message: String,
        span: Span,
    },
    Unreachable,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Wrap derefs cleanly from inside out so `(*_1).x` is readable.
        let mut rendered = self.local.to_string();
        for proj in &self.projections {
            match proj {
                Projection::Field(name) => rendered = format!("{rendered}.{name}"),
                Projection::Index(op) => rendered = format!("{rendered}[{op}]"),
                Projection::TupleIndex(idx) => rendered = format!("{rendered}.{idx}"),
                Projection::Deref => rendered = format!("(*{rendered})"),
            }
        }
        f.write_str(&rendered)
    }
}

impl fmt::Display for MirConst {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MirConst::Unit => f.write_str("()"),
            MirConst::Bool(b) => write!(f, "{b}"),
            MirConst::Char(c) => write!(f, "{c:?}"),
            MirConst::Int(v, ty) => write!(f, "{v}: {}", ty.display()),
            MirConst::Float(v, ty) => write!(f, "{v}: {}", ty.display()),
            MirConst::Str(s) => write!(f, "{s:?}"),
            MirConst::FnRef(id) => write!(f, "{id}"),
        }
    }
}

impl fmt::Display for Operand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Operand::Copy(p) => write!(f, "copy {p}"),
            Operand::Move(p) => write!(f, "move {p}"),
            Operand::Const(c) => write!(f, "const {c}"),
        }
    }
}

fn unary_op_str(op: UnaryOp) -> &'static str {
    match op {
        UnaryOp::Neg => "-",
        UnaryOp::Not => "!",
    }
}

fn binary_op_str(op: BinaryOp) -> &'static str {
    match op {
        BinaryOp::Or => "||",
        BinaryOp::And => "&&",
        BinaryOp::Eq => "==",
        BinaryOp::Ne => "!=",
        BinaryOp::Lt => "<",
        BinaryOp::Le => "<=",
        BinaryOp::Gt => ">",
        BinaryOp::Ge => ">=",
        BinaryOp::Range => "..",
        BinaryOp::BitOr => "|",
        BinaryOp::BitXor => "^",
        BinaryOp::BitAnd => "&",
        BinaryOp::Shl => "<<",
        BinaryOp::Shr => ">>",
        BinaryOp::Add => "+",
        BinaryOp::Sub => "-",
        BinaryOp::Mul => "*",
        BinaryOp::Div => "/",
        BinaryOp::Rem => "%",
    }
}

fn join_display<T: fmt::Display>(items: &[T]) -> String {
    items
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

impl fmt::Display for MatchTestKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MatchTestKind::Bool(b) => write!(f, "bool({b})"),
            MatchTestKind::Char(c) => write!(f, "char({c:?})"),
            MatchTestKind::Int(i) => write!(f, "int({i})"),
            MatchTestKind::Float(v) => write!(f, "float({v})"),
            MatchTestKind::Str(s) => write!(f, "str({s:?})"),
            MatchTestKind::IsSome => f.write_str("is_some"),
            MatchTestKind::IsNone => f.write_str("is_none"),
            MatchTestKind::IsOk => f.write_str("is_ok"),
            MatchTestKind::IsErr => f.write_str("is_err"),
            MatchTestKind::EnumVariant { enum_name, variant } => match enum_name {
                Some(e) => write!(f, "is_variant({e}.{variant})"),
                None => write!(f, "is_variant({variant})"),
            },
            MatchTestKind::TupleLen(n) => write!(f, "tuple_len({n})"),
        }
    }
}

impl fmt::Display for Rvalue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Rvalue::Use(op) => write!(f, "{op}"),
            Rvalue::Unary(op, rhs) => write!(f, "{}{rhs}", unary_op_str(*op)),
            Rvalue::Binary(op, lhs, rhs) => write!(f, "{lhs} {} {rhs}", binary_op_str(*op)),
            Rvalue::Tuple(elems) => write!(f, "({})", join_display(elems)),
            Rvalue::Array(elems) => write!(f, "[{}]", join_display(elems)),
            Rvalue::ArrayRepeat { elem, count } => write!(f, "[{elem}; {count}]"),
            Rvalue::Struct { type_name, fields } => {
                let fs: Vec<String> = fields.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                write!(f, "{type_name}({})", fs.join(", "))
            }
            Rvalue::Enum {
                enum_name,
                variant,
                fields,
            } => {
                if fields.is_empty() {
                    write!(f, "{enum_name}.{variant}")
                } else {
                    write!(f, "{enum_name}.{variant}({})", join_display(fields))
                }
            }
            Rvalue::WrapOption(Some(v)) => write!(f, "Some({v})"),
            Rvalue::WrapOption(None) => f.write_str("None"),
            Rvalue::WrapResult { is_ok, value } => {
                let tag = if *is_ok { "Ok" } else { "Err" };
                write!(f, "{tag}({value})")
            }
            Rvalue::Closure { fn_id, captures } => {
                let cs: Vec<String> = captures.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                write!(f, "closure({fn_id}, [{}])", cs.join(", "))
            }
            Rvalue::PlaceRef { place, is_mut } => {
                let kind = if *is_mut { "&mut" } else { "&" };
                write!(f, "{kind} {place}")
            }
            Rvalue::ReadStatic(name) => write!(f, "read_static({name})"),
            Rvalue::ReadConst(name) => write!(f, "read_const({name})"),
            Rvalue::ReadOld(slot) => write!(f, "old({slot})"),
            Rvalue::Len(op) => write!(f, "len({op})"),
            Rvalue::Discriminant(op) => write!(f, "discriminant({op})"),
            Rvalue::ExtractField { base, index } => write!(f, "extract({base}, {index})"),
            Rvalue::MatchTest { scrutinee, test } => write!(f, "match_test({scrutinee}, {test})"),
        }
    }
}

impl fmt::Display for MirCallee {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MirCallee::Fn(id) => write!(f, "{id}"),
            MirCallee::Indirect(op) => write!(f, "({op})"),
            MirCallee::CapOp { cap_name, op_name } => write!(f, "cap {cap_name}.{op_name}"),
            MirCallee::Builtin { target, method } => {
                if target.is_empty() {
                    write!(f, "builtin::{method}")
                } else {
                    write!(f, "builtin::{target}.{method}")
                }
            }
        }
    }
}

impl fmt::Display for MirArg {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.inout_place {
            Some(place) => write!(f, "inout({place}) {}", self.operand),
            None => write!(f, "{}", self.operand),
        }
    }
}

impl fmt::Display for MirStmt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MirStmt::Assign(place, rval) => write!(f, "{place} = {rval};"),
            MirStmt::WriteStatic { name, value } => write!(f, "write_static({name}, {value});"),
            MirStmt::PushCap {
                cap_name,
                value,
                inout_place,
                ..
            } => match inout_place {
                Some(p) => write!(f, "push_cap({cap_name}: inout({p}) {value});"),
                None => write!(f, "push_cap({cap_name}: {value});"),
            },
            MirStmt::PopCap => f.write_str("pop_cap;"),
            MirStmt::ContractCheck {
                kind,
                index,
                label,
                cond,
                ..
            } => write!(f, "contract_check({kind}#{index} {label:?}, {cond});"),
            MirStmt::InvariantCheck {
                type_name, value, ..
            } => write!(f, "invariant_check({type_name}, {value});"),
            MirStmt::DiscardUnique { local, .. } => write!(f, "discard_unique({local});"),
            MirStmt::Nop => f.write_str("nop;"),
        }
    }
}

impl fmt::Display for Terminator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Terminator::Goto(bb) => write!(f, "goto -> {bb};"),
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } => write!(f, "if {cond} -> {then_bb} else -> {else_bb};"),
            Terminator::Return(op) => write!(f, "return {op};"),
            Terminator::Fail(op) => write!(f, "fail {op};"),
            Terminator::Call {
                callee,
                args,
                dst,
                next_bb,
                unwind_fail_bb,
                ..
            } => {
                write!(
                    f,
                    "{dst} = call {callee}({}) -> {next_bb}",
                    join_display(args)
                )?;
                if let Some(unwind) = unwind_fail_bb {
                    write!(f, " unwind -> {unwind}")?;
                }
                f.write_str(";")
            }
            Terminator::Trap { kind, message, .. } => write!(f, "trap({kind}: {message:?});"),
            Terminator::Unreachable => f.write_str("unreachable;"),
        }
    }
}

impl fmt::Display for BasicBlock {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "  {}:", self.id)?;
        for stmt in &self.stmts {
            writeln!(f, "    {stmt}")?;
        }
        writeln!(f, "    {}", self.terminator)
    }
}

impl fmt::Display for MirFn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let params: Vec<String> = self
            .params
            .iter()
            .map(|p| {
                let mode = match p.mode {
                    ParamMode::Borrow => "",
                    ParamMode::Inout => "inout ",
                    ParamMode::Take => "take ",
                };
                format!("{mode}{}: {}", p.local, p.ty.display())
            })
            .collect();
        writeln!(
            f,
            "fn {}({}) -> {} {{ // {}",
            self.id,
            params.join(", "),
            self.ret_ty.display(),
            self.name
        )?;
        for local in &self.locals {
            let mut_tag = if local.is_mut { "mut " } else { "" };
            let uniq_tag = if local.is_unique { "unique " } else { "" };
            let label = local.name.as_deref().unwrap_or("_tmp");
            writeln!(
                f,
                "  let {mut_tag}{uniq_tag}{}: {} ({label});",
                local.id,
                local.ty.display()
            )?;
        }
        for bb in &self.blocks {
            write!(f, "{bb}")?;
        }
        writeln!(f, "}}")
    }
}

impl fmt::Display for MirProgram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for func in &self.fns {
            writeln!(f, "{func}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use faro_types::ty::PrimTy;

    #[test]
    fn program_alloc_and_lookup_helpers() {
        let mut prog = MirProgram::new();
        let span = Span::new("test.faro", 0, 10);

        let mut f_main = MirFn::new("main", "main.faro", Ty::Prim(PrimTy::I64), span.clone());
        f_main.is_pub = true;
        let main_id = prog.alloc_fn(f_main);
        prog.entry_main = Some(main_id);
        prog.fn_by_key
            .insert(("main.faro".into(), "main".into()), main_id);
        prog.pub_fn_by_name.insert("main".into(), main_id);

        let mut f_method = MirFn::new("len", "vec.faro", Ty::Prim(PrimTy::Usize), span.clone());
        f_method.owner = Some("Buf".into());
        let method_id = prog.alloc_fn(f_method);
        prog.fn_by_key
            .insert(("Buf".into(), "len".into()), method_id);

        let mut f_trait = MirFn::new("eq", "point.faro", Ty::Prim(PrimTy::Bool), span.clone());
        f_trait.owner = Some("Point".into());
        f_trait.impl_trait = Some("Eq".into());
        let trait_id = prog.alloc_fn(f_trait);
        prog.fn_by_key.insert(
            (MirProgram::trait_impl_scope("Eq", "Point"), "eq".into()),
            trait_id,
        );

        let mut f_cap = MirFn::new("now", "clock.faro", Ty::Prim(PrimTy::U64), span.clone());
        f_cap.is_test = true;
        let cap_id = prog.alloc_fn(f_cap);
        prog.cap_impls
            .entry(("Clock".into(), "FakeClock".into()))
            .or_default()
            .insert("now".into(), cap_id);

        assert_eq!(prog.lookup_fn("other.faro", "main"), Some(main_id));
        assert_eq!(prog.lookup_method("Buf", "len"), Some(method_id));
        assert_eq!(
            prog.lookup_trait_method("Eq", "Point", "eq"),
            Some(trait_id)
        );
        assert_eq!(
            prog.lookup_cap_op("Clock", "FakeClock", "now"),
            Some(cap_id)
        );
        assert_eq!(prog.tests, vec![cap_id]);
        assert_eq!(prog.get_fn(main_id).map(|f| f.id), Some(main_id));
    }

    #[test]
    fn mir_fn_cfg_builder_and_display() {
        let span = Span::new("demo.faro", 0, 20);
        let mut func = MirFn::new("add_one", "demo.faro", Ty::Prim(PrimTy::I64), span.clone());
        let p0 = func.alloc_local(Some("x".into()), Ty::Prim(PrimTy::I64), false, false);
        let ret = func.alloc_local(Some("_ret".into()), Ty::Prim(PrimTy::I64), true, false);
        func.params.push(MirParam {
            local: p0,
            name: "x".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Prim(PrimTy::I64),
        });

        let entry = func.entry_block();
        let next = func.alloc_block();
        func.push_stmt(
            entry,
            MirStmt::Assign(
                Place::local(ret),
                Rvalue::Binary(
                    BinaryOp::Add,
                    Operand::Copy(Place::local(p0)),
                    Operand::Const(MirConst::Int(1, Ty::Prim(PrimTy::I64))),
                ),
            ),
        );
        func.set_terminator(entry, Terminator::Goto(next));
        func.set_terminator(next, Terminator::Return(Operand::Move(Place::local(ret))));

        let mut prog = MirProgram::new();
        prog.alloc_fn(func);
        let rendered = prog.to_string();

        assert!(rendered.contains("fn fn#0(_0: i64) -> i64"));
        assert!(rendered.contains("bb0:"));
        assert!(rendered.contains("_1 = copy _0 + const 1: i64;"));
        assert!(rendered.contains("goto -> bb1;"));
        assert!(rendered.contains("return move _1;"));
    }

    #[test]
    fn place_and_contract_kind_formatting() {
        let place = Place::local(LocalId(2))
            .with_projection(Projection::Deref)
            .with_projection(Projection::Field("balance".into()))
            .with_projection(Projection::Index(Operand::Const(MirConst::Int(
                0,
                Ty::Prim(PrimTy::Usize),
            ))));
        assert_eq!(place.to_string(), "(*_2).balance[const 0: usize]");
        assert_eq!(ContractKind::Require.to_string(), "require");
        assert_eq!(ContractKind::Ensure.to_string(), "ensure");
        assert_eq!(ContractKind::Onfail.to_string(), "onfail");
        assert_eq!(ContractKind::LoopInvariant.to_string(), "invariant");
        assert_eq!(ContractKind::LoopDecreases.to_string(), "decreases");
    }
}
