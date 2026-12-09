use crate::ir::{LocalId, MirFnId};
use faro_diag::Span;
use std::collections::BTreeMap;
use std::fmt;

/// A single slot in a generational [`Value::Store`].
#[derive(Debug, Clone, PartialEq)]
pub struct StoreSlot {
    pub generation: u64,
    pub value: Option<Value>,
}

/// Inspectable runtime UI view tree constructed by `ui.*` builtins.
#[derive(Debug, Clone, PartialEq)]
pub enum ViewNode {
    Text {
        content: String,
    },
    VStack {
        gap: u32,
        children: Vec<ViewNode>,
    },
    HStack {
        gap: u32,
        children: Vec<ViewNode>,
    },
    Button {
        label: String,
        on_click: Box<Value>,
    },
    Input {
        value: String,
        on_change: Box<Value>,
    },
    Checkbox {
        checked: bool,
        on_toggle: Box<Value>,
    },
}

/// Evaluated projection step in a live [`PlaceRef`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeProj {
    Field(String),
    Index(usize),
    TupleIndex(usize),
    Deref,
    StoreSlot { index: usize, generation: u64 },
}

/// Live reference pointing to a frame local (plus evaluated projections) for `Ref`/`MutRef`/`MutSlice`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceRef {
    pub frame_id: usize,
    pub local: LocalId,
    pub projections: Vec<RuntimeProj>,
    pub is_mut: bool,
}

/// Runtime value representation for the Faro MIR interpreter.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Unit,
    Bool(bool),
    Char(char),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    Isize(isize),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    Usize(usize),
    F32(f32),
    F64(f64),
    Str(String),
    Tuple(Vec<Value>),
    Array(Vec<Value>),
    Struct {
        type_name: String,
        fields: BTreeMap<String, Value>,
    },
    Enum {
        enum_name: String,
        variant: String,
        fields: Vec<Value>,
    },
    Option(Option<Box<Value>>),
    Result(Result<Box<Value>, Box<Value>>),
    Vec(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Slice {
        elems: Vec<Value>,
        is_mut: bool,
        backing: Option<Box<PlaceRef>>,
        offset: usize,
        len: usize,
    },
    Shared(Box<Value>),
    Store {
        next_gen: u64,
        slots: Vec<StoreSlot>,
    },
    Handle {
        type_name: String,
        index: usize,
        generation: u64,
    },
    Signal {
        id: usize,
        generation: u64,
        type_name: String,
    },
    View(ViewNode),
    Atomic(Box<Value>),
    Mmio {
        type_name: String,
        base_addr: usize,
    },
    Volatile {
        addr: usize,
        width: usize,
        ty_name: String,
    },
    Closure {
        fn_id: MirFnId,
        captures: Vec<(String, Value)>,
    },
    PlaceRef(PlaceRef),
    Range {
        start: i128,
        end: i128,
    },
}

impl Value {
    /// Creates an empty generational `Store` starting at generation `1`.
    pub fn new_store() -> Self {
        Self::Store {
            next_gen: 1,
            slots: Vec::new(),
        }
    }

    /// Creates an immutable snapshot `Slice` from `elems`.
    pub fn slice_from_vec(elems: Vec<Value>) -> Self {
        let len = elems.len();
        Self::Slice {
            elems,
            is_mut: false,
            backing: None,
            offset: 0,
            len,
        }
    }

    /// Returns the active element count if `self` is a `Value::Store`.
    pub fn store_len(&self) -> Option<usize> {
        match self {
            Value::Store { slots, .. } => Some(slots.iter().filter(|s| s.value.is_some()).count()),
            _ => None,
        }
    }

    /// Returns `true` if `self` is an empty `Value::Store`.
    pub fn store_is_empty(&self) -> Option<bool> {
        self.store_len().map(|len| len == 0)
    }

    /// Inserts `value` into a `Value::Store`, reusing a vacant slot if available, and returns a `Handle`.
    pub fn store_insert(&mut self, type_name: impl Into<String>, value: Value) -> Option<Value> {
        let Value::Store { next_gen, slots } = self else {
            return None;
        };
        let generation = *next_gen;
        *next_gen = next_gen.saturating_add(1);

        let index = if let Some(vacant) = slots.iter().position(|s| s.value.is_none()) {
            slots[vacant] = StoreSlot {
                generation,
                value: Some(value),
            };
            vacant
        } else {
            let idx = slots.len();
            slots.push(StoreSlot {
                generation,
                value: Some(value),
            });
            idx
        };

        Some(Value::Handle {
            type_name: type_name.into(),
            index,
            generation,
        })
    }

    /// Borrows the value stored at `(index, generation)` if the slot is occupied and generation matches.
    pub fn store_get(&self, index: usize, generation: u64) -> Option<&Value> {
        let Value::Store { slots, .. } = self else {
            return None;
        };
        slots
            .get(index)
            .filter(|slot| slot.generation == generation)
            .and_then(|slot| slot.value.as_ref())
    }

    /// Mutably borrows the value stored at `(index, generation)` if occupied and generation matches.
    pub fn store_get_mut(&mut self, index: usize, generation: u64) -> Option<&mut Value> {
        let Value::Store { slots, .. } = self else {
            return None;
        };
        slots
            .get_mut(index)
            .filter(|slot| slot.generation == generation)
            .and_then(|slot| slot.value.as_mut())
    }

    /// Returns `true` iff `(index, generation)` refers to a live slot in this `Store`.
    pub fn store_contains(&self, index: usize, generation: u64) -> bool {
        self.store_get(index, generation).is_some()
    }

    /// Removes and returns the value at `(index, generation)`, invalidating older handles.
    pub fn store_remove(&mut self, index: usize, generation: u64) -> Option<Value> {
        let Value::Store { slots, .. } = self else {
            return None;
        };
        let slot = slots.get_mut(index)?;
        if slot.generation != generation {
            return None;
        }
        slot.value.take()
    }

    /// Returns handles to all live slots in deterministic index order.
    pub fn store_handles(&self, type_name: &str) -> Option<Vec<Value>> {
        let Value::Store { slots, .. } = self else {
            return None;
        };
        let handles = slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                slot.value.as_ref().map(|_| Value::Handle {
                    type_name: type_name.to_string(),
                    index,
                    generation: slot.generation,
                })
            })
            .collect();
        Some(handles)
    }

    /// Evaluates Faro structural equality (`==`).
    ///
    /// Returns `None` for types where structural equality is undefined in Faro
    /// (floats, closures, `Atomic`, `Mmio`, `View`, `MutRef`, `MutSlice`) or when
    /// comparing incompatible value variants.
    pub fn structural_eq(&self, other: &Value) -> Option<bool> {
        match (self, other) {
            (Value::Unit, Value::Unit) => Some(true),
            (Value::Bool(a), Value::Bool(b)) => Some(a == b),
            (Value::Char(a), Value::Char(b)) => Some(a == b),
            (Value::I8(a), Value::I8(b)) => Some(a == b),
            (Value::I16(a), Value::I16(b)) => Some(a == b),
            (Value::I32(a), Value::I32(b)) => Some(a == b),
            (Value::I64(a), Value::I64(b)) => Some(a == b),
            (Value::Isize(a), Value::Isize(b)) => Some(a == b),
            (Value::U8(a), Value::U8(b)) => Some(a == b),
            (Value::U16(a), Value::U16(b)) => Some(a == b),
            (Value::U32(a), Value::U32(b)) => Some(a == b),
            (Value::U64(a), Value::U64(b)) => Some(a == b),
            (Value::Usize(a), Value::Usize(b)) => Some(a == b),
            (Value::F32(_), Value::F32(_)) | (Value::F64(_), Value::F64(_)) => None,
            (Value::Str(a), Value::Str(b)) => Some(a == b),
            (Value::Tuple(a), Value::Tuple(b))
            | (Value::Array(a), Value::Array(b))
            | (Value::Vec(a), Value::Vec(b)) => eq_slice(a, b),
            (
                Value::Struct {
                    type_name: ta,
                    fields: fa,
                },
                Value::Struct {
                    type_name: tb,
                    fields: fb,
                },
            ) => {
                if ta != tb || fa.len() != fb.len() {
                    return Some(false);
                }
                for (k, va) in fa {
                    let Some(vb) = fb.get(k) else {
                        return Some(false);
                    };
                    if !va.structural_eq(vb)? {
                        return Some(false);
                    }
                }
                Some(true)
            }
            (
                Value::Enum {
                    enum_name: ea,
                    variant: va,
                    fields: fa,
                },
                Value::Enum {
                    enum_name: eb,
                    variant: vb,
                    fields: fb,
                },
            ) => {
                if ea != eb || va != vb {
                    return Some(false);
                }
                eq_slice(fa, fb)
            }
            (Value::Option(a), Value::Option(b)) => match (a, b) {
                (None, None) => Some(true),
                (Some(va), Some(vb)) => va.structural_eq(vb),
                _ => Some(false),
            },
            (Value::Result(a), Value::Result(b)) => match (a, b) {
                (Ok(va), Ok(vb)) | (Err(va), Err(vb)) => va.structural_eq(vb),
                _ => Some(false),
            },
            (Value::Map(a), Value::Map(b)) => {
                if a.len() != b.len() {
                    return Some(false);
                }
                for (ka, va) in a {
                    let mut matched = false;
                    for (kb, vb) in b {
                        if ka.structural_eq(kb)? {
                            if !va.structural_eq(vb)? {
                                return Some(false);
                            }
                            matched = true;
                            break;
                        }
                    }
                    if !matched {
                        return Some(false);
                    }
                }
                Some(true)
            }
            (
                Value::Slice {
                    elems: ea,
                    is_mut: ma,
                    backing: ba,
                    offset: oa,
                    len: la,
                },
                Value::Slice {
                    elems: eb,
                    is_mut: mb,
                    backing: bb,
                    offset: ob,
                    len: lb,
                },
            ) => {
                if *ma || *mb {
                    return None;
                }
                if ba.is_some() || bb.is_some() {
                    return Some(ba == bb && oa == ob && la == lb);
                }
                eq_slice(ea, eb)
            }
            (Value::Shared(a), Value::Shared(b)) => a.structural_eq(b),
            (
                Value::Store {
                    next_gen: ga,
                    slots: sa,
                },
                Value::Store {
                    next_gen: gb,
                    slots: sb,
                },
            ) => {
                if ga != gb || sa.len() != sb.len() {
                    return Some(false);
                }
                for (a, b) in sa.iter().zip(sb.iter()) {
                    if a.generation != b.generation {
                        return Some(false);
                    }
                    match (&a.value, &b.value) {
                        (None, None) => {}
                        (Some(va), Some(vb)) => {
                            if !va.structural_eq(vb)? {
                                return Some(false);
                            }
                        }
                        _ => return Some(false),
                    }
                }
                Some(true)
            }
            (
                Value::Handle {
                    type_name: ta,
                    index: ia,
                    generation: ga,
                },
                Value::Handle {
                    type_name: tb,
                    index: ib,
                    generation: gb,
                },
            ) => Some(ta == tb && ia == ib && ga == gb),
            (
                Value::Signal {
                    id: ia,
                    generation: ga,
                    type_name: ta,
                },
                Value::Signal {
                    id: ib,
                    generation: gb,
                    type_name: tb,
                },
            ) => Some(ia == ib && ga == gb && ta == tb),
            (
                Value::Volatile {
                    addr: aa,
                    width: wa,
                    ty_name: ta,
                },
                Value::Volatile {
                    addr: ab,
                    width: wb,
                    ty_name: tb,
                },
            ) => Some(aa == ab && wa == wb && ta == tb),
            (Value::PlaceRef(a), Value::PlaceRef(b)) => {
                if a.is_mut || b.is_mut {
                    None
                } else {
                    Some(a == b)
                }
            }
            (Value::Range { start: sa, end: ea }, Value::Range { start: sb, end: eb }) => {
                Some(sa == sb && ea == eb)
            }
            (Value::View(_), Value::View(_))
            | (Value::Atomic(_), Value::Atomic(_))
            | (Value::Mmio { .. }, Value::Mmio { .. })
            | (Value::Closure { .. }, Value::Closure { .. }) => None,
            _ => None,
        }
    }
}

fn eq_slice(a: &[Value], b: &[Value]) -> Option<bool> {
    if a.len() != b.len() {
        return Some(false);
    }
    for (va, vb) in a.iter().zip(b.iter()) {
        if !va.structural_eq(vb)? {
            return Some(false);
        }
    }
    Some(true)
}

fn join_values(items: &[Value]) -> String {
    items
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

impl fmt::Display for ViewNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ViewNode::Text { content } => write!(f, "Text({content:?})"),
            ViewNode::VStack { gap, children } => {
                let kids: Vec<String> = children.iter().map(ToString::to_string).collect();
                write!(f, "VStack(gap: {gap}, [{}])", kids.join(", "))
            }
            ViewNode::HStack { gap, children } => {
                let kids: Vec<String> = children.iter().map(ToString::to_string).collect();
                write!(f, "HStack(gap: {gap}, [{}])", kids.join(", "))
            }
            ViewNode::Button { label, .. } => write!(f, "Button({label:?})"),
            ViewNode::Input { value, .. } => write!(f, "Input({value:?})"),
            ViewNode::Checkbox { checked, .. } => write!(f, "Checkbox({checked})"),
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Unit => f.write_str("()"),
            Value::Bool(b) => write!(f, "{b}"),
            Value::Char(c) => write!(f, "{c:?}"),
            Value::I8(v) => write!(f, "{v}"),
            Value::I16(v) => write!(f, "{v}"),
            Value::I32(v) => write!(f, "{v}"),
            Value::I64(v) => write!(f, "{v}"),
            Value::Isize(v) => write!(f, "{v}"),
            Value::U8(v) => write!(f, "{v}"),
            Value::U16(v) => write!(f, "{v}"),
            Value::U32(v) => write!(f, "{v}"),
            Value::U64(v) => write!(f, "{v}"),
            Value::Usize(v) => write!(f, "{v}"),
            Value::F32(v) => write!(f, "{v}"),
            Value::F64(v) => write!(f, "{v}"),
            Value::Str(s) => write!(f, "{s}"),
            Value::Tuple(elems) => write!(f, "({})", join_values(elems)),
            Value::Array(elems) => write!(f, "[{}]", join_values(elems)),
            Value::Struct { type_name, fields } => {
                let fs: Vec<String> = fields.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                write!(f, "{type_name}({})", fs.join(", "))
            }
            Value::Enum {
                enum_name,
                variant,
                fields,
            } => {
                if fields.is_empty() {
                    write!(f, "{enum_name}.{variant}")
                } else {
                    write!(f, "{enum_name}.{variant}({})", join_values(fields))
                }
            }
            Value::Option(Some(v)) => write!(f, "Some({v})"),
            Value::Option(None) => f.write_str("None"),
            Value::Result(Ok(v)) => write!(f, "Ok({v})"),
            Value::Result(Err(e)) => write!(f, "Err({e})"),
            Value::Vec(elems) => write!(f, "Vec[{}]", join_values(elems)),
            Value::Map(entries) => {
                let es: Vec<String> = entries.iter().map(|(k, v)| format!("{k}: {v}")).collect();
                write!(f, "Map{{{}}}", es.join(", "))
            }
            Value::Slice {
                elems, is_mut, len, ..
            } => {
                let kind = if *is_mut { "MutSlice" } else { "Slice" };
                if elems.is_empty() && *len > 0 {
                    write!(f, "{kind}(len={len})")
                } else {
                    write!(f, "{kind}[{}]", join_values(elems))
                }
            }
            Value::Shared(v) => write!(f, "Shared({v})"),
            Value::Store { slots, .. } => {
                let live = slots.iter().filter(|s| s.value.is_some()).count();
                write!(f, "Store(len={live})")
            }
            Value::Handle {
                type_name,
                index,
                generation,
            } => write!(f, "Handle<{type_name}>({index}@{generation})"),
            Value::Signal {
                id,
                generation,
                type_name,
            } => write!(f, "Signal<{type_name}>({id}@{generation})"),
            Value::View(node) => write!(f, "{node}"),
            Value::Atomic(v) => write!(f, "Atomic({v})"),
            Value::Mmio {
                type_name,
                base_addr,
            } => write!(f, "Mmio<{type_name}>(0x{base_addr:x})"),
            Value::Volatile {
                addr,
                width,
                ty_name,
            } => write!(f, "Volatile<{ty_name}>(0x{addr:x}, width={width})"),
            Value::Closure { fn_id, captures } => {
                write!(f, "<closure {fn_id} captures={}>", captures.len())
            }
            Value::PlaceRef(pref) => {
                let tag = if pref.is_mut { "MutRef" } else { "Ref" };
                write!(f, "{tag}(frame#{}.{})", pref.frame_id, pref.local)
            }
            Value::Range { start, end } => write!(f, "{start}..{end}"),
        }
    }
}

/// Classification of unrecoverable runtime traps in the MIR interpreter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrapKind {
    Overflow,
    DivByZero,
    ShiftOverflow,
    OutOfBounds,
    ContractViolation,
    InvariantViolation,
    AssertionFailed,
    InvalidSignal,
    StepLimitExceeded,
    UnboundCapability,
    Custom,
}

impl TrapKind {
    /// Returns a stable diagnostic tag for this trap kind.
    pub fn as_str(self) -> &'static str {
        match self {
            TrapKind::Overflow => "Overflow",
            TrapKind::DivByZero => "DivByZero",
            TrapKind::ShiftOverflow => "ShiftOverflow",
            TrapKind::OutOfBounds => "OutOfBounds",
            TrapKind::ContractViolation => "ContractViolation",
            TrapKind::InvariantViolation => "InvariantViolation",
            TrapKind::AssertionFailed => "AssertionFailed",
            TrapKind::InvalidSignal => "InvalidSignal",
            TrapKind::StepLimitExceeded => "StepLimitExceeded",
            TrapKind::UnboundCapability => "UnboundCapability",
            TrapKind::Custom => "Custom",
        }
    }
}

impl fmt::Display for TrapKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Runtime trap raised during MIR interpretation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trap {
    pub kind: TrapKind,
    pub message: String,
    pub span: Option<Span>,
}

impl Trap {
    /// Creates a trap without a source span.
    pub fn new(kind: TrapKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            span: None,
        }
    }

    /// Creates a trap annotated with a source span.
    pub fn with_span(kind: TrapKind, message: impl Into<String>, span: Span) -> Self {
        Self {
            kind,
            message: message.into(),
            span: Some(span),
        }
    }
}

impl fmt::Display for Trap {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.span {
            Some(span) => write!(
                f,
                "trap[{}] at {}:{}-{}: {}",
                self.kind, span.file, span.start, span.end, self.message
            ),
            None => write!(f, "trap[{}]: {}", self.kind, self.message),
        }
    }
}

impl std::error::Error for Trap {}

/// Controls which runtime contract/invariant checks are enforced by the interpreter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContractMode {
    #[default]
    All,
    PubOnly,
    None,
}

impl ContractMode {
    /// Parses CLI flag values (`"all"`, `"pub"`, `"none"`).
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "all" => Some(Self::All),
            "pub" => Some(Self::PubOnly),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

/// Normal or fallible completion of a MIR function invocation.
#[derive(Debug, Clone, PartialEq)]
pub enum EvalOutcome {
    Return(Value),
    Fail(Value),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_generational_insert_get_remove_and_reuse() {
        let mut store = Value::new_store();
        assert_eq!(store.store_len(), Some(0));
        assert_eq!(store.store_is_empty(), Some(true));

        let h1 = store
            .store_insert("Node", Value::I64(10))
            .expect("insert into store");
        let h2 = store
            .store_insert("Node", Value::I64(20))
            .expect("insert into store");

        let (idx1, gen1) = match &h1 {
            Value::Handle {
                index, generation, ..
            } => (*index, *generation),
            other => panic!("expected Handle, got {other:?}"),
        };
        let (idx2, gen2) = match &h2 {
            Value::Handle {
                index, generation, ..
            } => (*index, *generation),
            other => panic!("expected Handle, got {other:?}"),
        };

        assert_eq!(store.store_len(), Some(2));
        assert_eq!(store.store_is_empty(), Some(false));
        assert_eq!(store.store_get(idx1, gen1), Some(&Value::I64(10)));
        assert!(store.store_contains(idx2, gen2));

        if let Some(slot) = store.store_get_mut(idx1, gen1) {
            *slot = Value::I64(99);
        }
        assert_eq!(store.store_get(idx1, gen1), Some(&Value::I64(99)));

        // Removing h1 invalidates it and frees slot idx1.
        assert_eq!(store.store_remove(idx1, gen1), Some(Value::I64(99)));
        assert_eq!(store.store_remove(idx1, gen1), None);
        assert!(!store.store_contains(idx1, gen1));
        assert_eq!(store.store_get(idx1, gen1), None);
        assert_eq!(store.store_len(), Some(1));

        // Inserting again reuses slot idx1 with a strictly newer generation.
        let h3 = store
            .store_insert("Node", Value::I64(30))
            .expect("reinsert into store");
        let (idx3, gen3) = match &h3 {
            Value::Handle {
                index, generation, ..
            } => (*index, *generation),
            other => panic!("expected Handle, got {other:?}"),
        };
        assert_eq!(idx3, idx1);
        assert_ne!(gen3, gen1);
        assert_eq!(store.store_get(idx1, gen1), None);
        assert_eq!(store.store_get(idx3, gen3), Some(&Value::I64(30)));

        let handles = store.store_handles("Node").expect("handles");
        assert_eq!(handles, vec![h3, h2]);
    }

    #[test]
    fn structural_eq_semantics() {
        assert_eq!(Value::I64(42).structural_eq(&Value::I64(42)), Some(true));
        assert_eq!(Value::I64(42).structural_eq(&Value::I64(43)), Some(false));
        assert_eq!(
            Value::Str("faro".into()).structural_eq(&Value::Str("faro".into())),
            Some(true)
        );
        assert_eq!(
            Value::Tuple(vec![Value::Bool(true), Value::U8(7)])
                .structural_eq(&Value::Tuple(vec![Value::Bool(true), Value::U8(7)])),
            Some(true)
        );
        assert_eq!(
            Value::Option(Some(Box::new(Value::I32(5)))).structural_eq(&Value::Option(None)),
            Some(false)
        );
        assert_eq!(
            Value::Result(Ok(Box::new(Value::Unit)))
                .structural_eq(&Value::Result(Ok(Box::new(Value::Unit)))),
            Some(true)
        );
        assert_eq!(
            Value::Result(Ok(Box::new(Value::Unit)))
                .structural_eq(&Value::Result(Err(Box::new(Value::Str("e".into()))))),
            Some(false)
        );

        let mut fields_a = BTreeMap::new();
        fields_a.insert("x".into(), Value::I64(1));
        fields_a.insert("y".into(), Value::I64(2));
        let mut fields_b = BTreeMap::new();
        fields_b.insert("x".into(), Value::I64(1));
        fields_b.insert("y".into(), Value::I64(2));
        let sa = Value::Struct {
            type_name: "Point".into(),
            fields: fields_a,
        };
        let sb = Value::Struct {
            type_name: "Point".into(),
            fields: fields_b,
        };
        assert_eq!(sa.structural_eq(&sb), Some(true));

        let ha = Value::Handle {
            type_name: "Node".into(),
            index: 0,
            generation: 1,
        };
        let hb = Value::Handle {
            type_name: "Node".into(),
            index: 0,
            generation: 2,
        };
        assert_eq!(ha.structural_eq(&ha), Some(true));
        assert_eq!(ha.structural_eq(&hb), Some(false));

        // Maps compare independent of insertion order.
        let m1 = Value::Map(vec![
            (Value::Str("a".into()), Value::I64(1)),
            (Value::Str("b".into()), Value::I64(2)),
        ]);
        let m2 = Value::Map(vec![
            (Value::Str("b".into()), Value::I64(2)),
            (Value::Str("a".into()), Value::I64(1)),
        ]);
        assert_eq!(m1.structural_eq(&m2), Some(true));

        // Floats, closures, and mutable views disallow structural equality.
        assert_eq!(Value::F64(1.0).structural_eq(&Value::F64(1.0)), None);
        assert_eq!(Value::F32(1.0).structural_eq(&Value::F32(1.0)), None);
        assert_eq!(
            Value::Closure {
                fn_id: MirFnId(0),
                captures: vec![],
            }
            .structural_eq(&Value::Closure {
                fn_id: MirFnId(0),
                captures: vec![],
            }),
            None
        );
        assert_eq!(
            Value::PlaceRef(PlaceRef {
                frame_id: 1,
                local: LocalId(0),
                projections: vec![],
                is_mut: true,
            })
            .structural_eq(&Value::PlaceRef(PlaceRef {
                frame_id: 1,
                local: LocalId(0),
                projections: vec![],
                is_mut: true,
            })),
            None
        );
    }

    #[test]
    fn trap_and_value_display_formatting() {
        let t1 = Trap::new(TrapKind::DivByZero, "division by zero");
        assert_eq!(t1.to_string(), "trap[DivByZero]: division by zero");

        let t2 = Trap::with_span(
            TrapKind::ContractViolation,
            "ensure failed",
            Span::new("ledger.faro", 10, 25),
        );
        assert_eq!(
            t2.to_string(),
            "trap[ContractViolation] at ledger.faro:10-25: ensure failed"
        );

        let view = Value::View(ViewNode::VStack {
            gap: 8,
            children: vec![
                ViewNode::Text {
                    content: "Count: 1".into(),
                },
                ViewNode::Button {
                    label: "+1".into(),
                    on_click: Box::new(Value::Closure {
                        fn_id: MirFnId(2),
                        captures: vec![],
                    }),
                },
            ],
        });
        assert_eq!(
            view.to_string(),
            r#"VStack(gap: 8, [Text("Count: 1"), Button("+1")])"#
        );

        assert_eq!(ContractMode::parse("all"), Some(ContractMode::All));
        assert_eq!(ContractMode::parse("pub"), Some(ContractMode::PubOnly));
        assert_eq!(ContractMode::parse("none"), Some(ContractMode::None));
        assert_eq!(ContractMode::parse("other"), None);
    }
}
