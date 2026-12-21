use crate::ir::{MirProgram, MirStructDef};
use crate::value::{Trap, TrapKind, Value, ViewNode};
use faro_diag::Span;
use faro_types::ty::{PrimTy, Ty};
use std::collections::{BTreeMap, HashSet, VecDeque};

/// Observable hardware event recorded by [`MmioBus`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MmioEvent {
    Read {
        addr: usize,
        width: usize,
        value: u64,
    },
    Write {
        addr: usize,
        width: usize,
        value: u64,
    },
    Asm(String),
}

/// Simulated little-endian MMIO bus with scripted register read queues and an event trace.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MmioBus {
    memory: BTreeMap<usize, u8>,
    scripted_reads: BTreeMap<usize, VecDeque<u64>>,
    trace: Vec<MmioEvent>,
}

fn mask_for_width(width: usize) -> u64 {
    match width {
        0 => 0,
        1..=7 => (1u64 << (width * 8)) - 1,
        _ => u64::MAX,
    }
}

impl MmioBus {
    /// Creates an empty [`MmioBus`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Enqueues scripted values returned sequentially by subsequent reads at `addr`.
    pub fn seed_reads(&mut self, addr: usize, values: Vec<u64>) {
        self.scripted_reads.entry(addr).or_default().extend(values);
    }

    /// Reads `width` bytes (1, 2, 4, or 8) at `addr`, consuming a scripted value if present.
    pub fn read(&mut self, addr: usize, width: usize) -> u64 {
        let effective_width = width.min(8);
        let value = if let Some(val) = self
            .scripted_reads
            .get_mut(&addr)
            .and_then(VecDeque::pop_front)
        {
            val & mask_for_width(effective_width)
        } else {
            let mut acc = 0u64;
            for idx in 0..effective_width {
                let byte = self
                    .memory
                    .get(&addr.saturating_add(idx))
                    .copied()
                    .unwrap_or(0);
                acc |= u64::from(byte) << (idx * 8);
            }
            acc
        };
        self.trace.push(MmioEvent::Read { addr, width, value });
        value
    }

    /// Writes `value` (masked to `width` bytes) in little-endian order at `addr`.
    pub fn write(&mut self, addr: usize, width: usize, value: u64) {
        let effective_width = width.min(8);
        let masked = value & mask_for_width(effective_width);
        for idx in 0..effective_width {
            let byte = ((masked >> (idx * 8)) & 0xff) as u8;
            self.memory.insert(addr.saturating_add(idx), byte);
        }
        self.trace.push(MmioEvent::Write {
            addr,
            width,
            value: masked,
        });
    }

    /// Reads a 1-byte register at `addr`.
    pub fn read_u8(&mut self, addr: usize) -> u8 {
        self.read(addr, 1) as u8
    }

    /// Reads a 2-byte little-endian register at `addr`.
    pub fn read_u16(&mut self, addr: usize) -> u16 {
        self.read(addr, 2) as u16
    }

    /// Reads a 4-byte little-endian register at `addr`.
    pub fn read_u32(&mut self, addr: usize) -> u32 {
        self.read(addr, 4) as u32
    }

    /// Reads an 8-byte little-endian register at `addr`.
    pub fn read_u64(&mut self, addr: usize) -> u64 {
        self.read(addr, 8)
    }

    /// Writes a 1-byte register at `addr`.
    pub fn write_u8(&mut self, addr: usize, value: u8) {
        self.write(addr, 1, u64::from(value));
    }

    /// Writes a 2-byte little-endian register at `addr`.
    pub fn write_u16(&mut self, addr: usize, value: u16) {
        self.write(addr, 2, u64::from(value));
    }

    /// Writes a 4-byte little-endian register at `addr`.
    pub fn write_u32(&mut self, addr: usize, value: u32) {
        self.write(addr, 4, u64::from(value));
    }

    /// Writes an 8-byte little-endian register at `addr`.
    pub fn write_u64(&mut self, addr: usize, value: u64) {
        self.write(addr, 8, value);
    }

    /// Records a `Hardware.asm` instruction in the trace.
    pub fn record_asm(&mut self, instr: String) {
        self.trace.push(MmioEvent::Asm(instr));
    }

    /// Returns all recorded MMIO and inline-assembly events in chronological order.
    pub fn trace(&self) -> &[MmioEvent] {
        &self.trace
    }

    /// Clears backing memory, scripted read queues, and recorded trace events.
    pub fn clear(&mut self) {
        self.memory.clear();
        self.scripted_reads.clear();
        self.trace.clear();
    }
}

/// Slot in the generational [`UiRuntime`] signal table.
#[derive(Debug, Clone, PartialEq)]
pub struct SignalSlot {
    pub generation: u64,
    pub type_name: String,
    pub value: Option<Value>,
}

/// Generational reactive `Signal<T>` table for simulated `Ui` capability operations.
#[derive(Debug, Clone, PartialEq)]
pub struct UiRuntime {
    slots: Vec<SignalSlot>,
    next_gen: u64,
}

impl Default for UiRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl UiRuntime {
    /// Creates an empty [`UiRuntime`].
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            next_gen: 1,
        }
    }

    /// Resets all stored signals.
    pub fn clear(&mut self) {
        self.slots.clear();
        self.next_gen = 1;
    }

    /// Allocates a new `Signal<T>` initialized with `value`.
    pub fn create(&mut self, value: Value, type_name: String) -> Value {
        let generation = self.next_gen;
        self.next_gen = self.next_gen.checked_add(1).unwrap_or(1);

        let id = if let Some(vacant) = self
            .slots
            .iter()
            .position(|s| s.value.is_none() && s.generation != u64::MAX)
        {
            self.slots[vacant] = SignalSlot {
                generation,
                type_name: type_name.clone(),
                value: Some(value),
            };
            vacant
        } else {
            let idx = self.slots.len();
            self.slots.push(SignalSlot {
                generation,
                type_name: type_name.clone(),
                value: Some(value),
            });
            idx
        };

        Value::Signal {
            id,
            generation,
            type_name,
        }
    }

    /// Reads the current value of signal `(id, generation)`, trapping `InvalidSignal` if stale or disposed.
    pub fn read(&self, id: usize, generation: u64) -> Result<Value, Trap> {
        self.try_read(id, generation).ok_or_else(|| {
            Trap::new(
                TrapKind::InvalidSignal,
                format!("signal {id}@{generation} is invalid or disposed"),
            )
        })
    }

    /// Reads the current value of signal `(id, generation)`, returning `None` if stale or disposed.
    pub fn try_read(&self, id: usize, generation: u64) -> Option<Value> {
        self.slots
            .get(id)
            .filter(|slot| slot.generation == generation)
            .and_then(|slot| slot.value.clone())
    }

    /// Updates the stored value of signal `(id, generation)`, trapping `InvalidSignal` if stale or disposed.
    pub fn set(&mut self, id: usize, generation: u64, value: Value) -> Result<(), Trap> {
        let slot = self
            .slots
            .get_mut(id)
            .filter(|slot| slot.generation == generation && slot.value.is_some())
            .ok_or_else(|| {
                Trap::new(
                    TrapKind::InvalidSignal,
                    format!("signal {id}@{generation} is invalid or disposed"),
                )
            })?;
        slot.value = Some(value);
        Ok(())
    }

    /// Disposes signal `(id, generation)`, invalidating future reads and writes.
    pub fn dispose(&mut self, id: usize, generation: u64) -> Result<(), Trap> {
        let slot = self
            .slots
            .get_mut(id)
            .filter(|slot| slot.generation == generation && slot.value.is_some())
            .ok_or_else(|| {
                Trap::new(
                    TrapKind::InvalidSignal,
                    format!("signal {id}@{generation} is invalid or already disposed"),
                )
            })?;
        slot.value = None;
        Ok(())
    }
}

/// Pending task queue for a single active `task.scope`.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskScopeEntry {
    pub scope_id: usize,
    pub tasks: Vec<Value>,
}

/// Single-threaded cooperative scheduler supporting nested `task.scope` blocks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TaskScheduler {
    next_scope_id: usize,
    scope_stack: Vec<TaskScopeEntry>,
}

impl TaskScheduler {
    /// Creates an empty [`TaskScheduler`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Clears all pending scopes and resets scope IDs.
    pub fn clear(&mut self) {
        self.next_scope_id = 0;
        self.scope_stack.clear();
    }

    /// Pushes a new scope onto the scheduler stack and returns a `TaskScope` handle value.
    pub fn push_scope(&mut self) -> Value {
        self.next_scope_id = self.next_scope_id.saturating_add(1);
        let scope_id = self.next_scope_id;
        self.scope_stack.push(TaskScopeEntry {
            scope_id,
            tasks: Vec::new(),
        });
        let mut fields = BTreeMap::new();
        fields.insert("scope_id".to_string(), Value::Usize(scope_id));
        Value::Struct {
            type_name: "TaskScope".to_string(),
            fields,
        }
    }

    /// Extracts the `scope_id` from a `TaskScope` handle value.
    pub fn extract_scope_id(val: &Value) -> Option<usize> {
        match val {
            Value::Struct { type_name, fields } if type_name == "TaskScope" => {
                match fields.get("scope_id") {
                    Some(Value::Usize(id)) => Some(*id),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Enqueues `task` onto the matching active scope (or innermost scope if `scope_id` is `None`).
    pub fn enqueue(&mut self, scope_id: Option<usize>, task: Value) -> Result<(), Trap> {
        let entry = match scope_id {
            Some(id) => self
                .scope_stack
                .iter_mut()
                .rev()
                .find(|entry| entry.scope_id == id)
                .ok_or_else(|| {
                    Trap::new(
                        TrapKind::Custom,
                        format!("TaskScope #{id} is no longer active"),
                    )
                })?,
            None => self.scope_stack.last_mut().ok_or_else(|| {
                Trap::new(
                    TrapKind::Custom,
                    "TaskScope.spawn called outside task.scope",
                )
            })?,
        };
        entry.tasks.push(task);
        Ok(())
    }

    /// Pops and returns the queued tasks for `scope_id`.
    pub fn pop_scope(&mut self, scope_id: usize) -> Vec<Value> {
        if let Some(pos) = self
            .scope_stack
            .iter()
            .rposition(|entry| entry.scope_id == scope_id)
        {
            self.scope_stack.remove(pos).tasks
        } else {
            Vec::new()
        }
    }

    /// Returns the number of currently active `task.scope` frames.
    pub fn active_depth(&self) -> usize {
        self.scope_stack.len()
    }
}

/// Combined simulation runtime state owned by [`crate::interp::Interpreter`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuntimeState {
    pub mmio: MmioBus,
    pub ui: UiRuntime,
    pub clock: u64,
    pub scheduler: TaskScheduler,
}

impl RuntimeState {
    /// Creates a fresh [`RuntimeState`] initialized with `clock`.
    pub fn new(clock: u64) -> Self {
        Self {
            mmio: MmioBus::new(),
            ui: UiRuntime::new(),
            clock,
            scheduler: TaskScheduler::new(),
        }
    }

    /// Resets all runtime subsystems for isolated `@test` execution.
    pub fn reset(&mut self, clock: u64) {
        self.mmio.clear();
        self.ui.clear();
        self.clock = clock;
        self.scheduler.clear();
    }
}

/// Aligns `offset` upward to the next multiple of `align.max(1)`.
pub fn align_up(offset: usize, align: usize) -> usize {
    let a = align.max(1);
    let rem = offset % a;
    if rem == 0 {
        offset
    } else {
        offset + (a - rem)
    }
}

/// Computes deterministic `@repr(C)` field byte offsets for `sdef`.
pub fn repr_c_field_offsets(program: &MirProgram, sdef: &MirStructDef) -> Vec<(String, usize, Ty)> {
    let mut visiting = HashSet::new();
    visiting.insert(sdef.name.clone());
    let mut offset = 0usize;
    let mut out = Vec::with_capacity(sdef.fields.len());
    for (fname, fty) in &sdef.fields {
        let (fs, fa) = ty_size_and_align(program, fty, &mut visiting);
        let field_off = align_up(offset, fa.max(1));
        out.push((fname.clone(), field_off, fty.clone()));
        offset = field_off + fs;
    }
    out
}

/// Computes the byte size and alignment of a named Faro type.
pub fn type_name_size_and_align(program: &MirProgram, type_name: &str) -> (usize, usize) {
    let ptr = std::mem::size_of::<usize>();
    match type_name.trim() {
        "()" | "Never" => (0, 1),
        "u8" | "i8" | "bool" => (1, 1),
        "u16" | "i16" => (2, 2),
        "u32" | "i32" | "f32" | "char" => (4, 4),
        "u64" | "i64" | "f64" => (8, 8),
        "usize" | "isize" => (ptr, ptr),
        "str" | "Slice" | "MutSlice" | "StaticSlice" => (2 * ptr, ptr),
        "String" | "StringBuilder" | "Vec" | "Map" | "Shared" | "Store" | "Handle" | "Signal"
        | "View" | "Ref" | "MutRef" | "Ptr" | "MutPtr" | "Mmio" => (ptr, ptr),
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

/// Computes the byte size and alignment of `ty` under `@repr(C)` field layout rules.
pub fn ty_size_and_align(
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
            "Ref" | "MutRef" | "Ptr" | "MutPtr" | "Mmio" | "Shared" | "Vec" | "StringBuilder"
            | "Map" | "Store" | "Handle" | "Signal" | "View" => (ptr, ptr),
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

fn volatile_elem_ty_name(ty: &Ty) -> String {
    match ty {
        Ty::Prim(PrimTy::U8) => "u8".into(),
        Ty::Prim(PrimTy::I8) => "i8".into(),
        Ty::Prim(PrimTy::U16) => "u16".into(),
        Ty::Prim(PrimTy::I16) => "i16".into(),
        Ty::Prim(PrimTy::U32) => "u32".into(),
        Ty::Prim(PrimTy::I32) => "i32".into(),
        Ty::Prim(PrimTy::U64) => "u64".into(),
        Ty::Prim(PrimTy::I64) => "i64".into(),
        Ty::Prim(PrimTy::Usize) => "usize".into(),
        Ty::Prim(PrimTy::Isize) => "isize".into(),
        Ty::Prim(PrimTy::Bool) => "bool".into(),
        Ty::Prim(PrimTy::Char) => "char".into(),
        other => other.display(),
    }
}

/// Projects a `Volatile<U>` register field on `Mmio<struct_name>` at `base_addr`.
pub fn project_mmio_field(
    program: &MirProgram,
    struct_name: &str,
    base_addr: usize,
    field_name: &str,
) -> Result<Value, Trap> {
    let sdef = program.structs.get(struct_name).ok_or_else(|| {
        Trap::new(
            TrapKind::Custom,
            format!("unknown MMIO register struct `{struct_name}`"),
        )
    })?;
    if !sdef.is_repr_c {
        return Err(Trap::new(
            TrapKind::Custom,
            format!("`Mmio<{struct_name}>` requires `@repr(C)`"),
        ));
    }
    let offsets = repr_c_field_offsets(program, sdef);
    let (_, offset, fty) = offsets
        .into_iter()
        .find(|(name, _, _)| name == field_name)
        .ok_or_else(|| {
            Trap::new(
                TrapKind::Custom,
                format!("missing field `{field_name}` on `{struct_name}`"),
            )
        })?;
    let Ty::Named { name, args } = &fty else {
        return Err(Trap::new(
            TrapKind::Custom,
            format!("non-Volatile field `{struct_name}.{field_name}` cannot be accessed"),
        ));
    };
    if name != "Volatile" || args.len() != 1 {
        return Err(Trap::new(
            TrapKind::Custom,
            format!("non-Volatile field `{struct_name}.{field_name}` cannot be accessed"),
        ));
    }
    let mut visiting = HashSet::new();
    let (width, _) = ty_size_and_align(program, &args[0], &mut visiting);
    Ok(Value::Volatile {
        addr: base_addr.saturating_add(offset),
        width,
        ty_name: volatile_elem_ty_name(&args[0]),
    })
}

/// Converts a raw little-endian register value read from MMIO into a typed Faro [`Value`].
pub fn volatile_raw_to_value(
    raw: u64,
    ty_name: &str,
    width: usize,
    span: &Span,
) -> Result<Value, Trap> {
    let resolved = match ty_name {
        "u8" => Value::U8(raw as u8),
        "i8" => Value::I8(raw as u8 as i8),
        "u16" => Value::U16(raw as u16),
        "i16" => Value::I16(raw as u16 as i16),
        "u32" => Value::U32(raw as u32),
        "i32" => Value::I32(raw as u32 as i32),
        "u64" => Value::U64(raw),
        "i64" => Value::I64(raw as i64),
        "usize" => Value::Usize(raw as usize),
        "isize" => Value::Isize(raw as isize),
        "bool" => Value::Bool(raw != 0),
        "char" => {
            let ch = char::from_u32(raw as u32).ok_or_else(|| {
                Trap::with_span(
                    TrapKind::Custom,
                    format!("invalid char value 0x{raw:x} read from Volatile<char>"),
                    span.clone(),
                )
            })?;
            Value::Char(ch)
        }
        "" => match width {
            1 => Value::U8(raw as u8),
            2 => Value::U16(raw as u16),
            4 => Value::U32(raw as u32),
            8 => Value::U64(raw),
            other => {
                return Err(Trap::with_span(
                    TrapKind::Custom,
                    format!("unsupported Volatile width {other}"),
                    span.clone(),
                ))
            }
        },
        other => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("unsupported Volatile element type `{other}`"),
                span.clone(),
            ))
        }
    };
    Ok(resolved)
}

/// Converts a Faro [`Value`] written to `Volatile<T>` into a raw `u64`.
pub fn value_to_volatile_raw(val: &Value, span: &Span) -> Result<u64, Trap> {
    Ok(match val {
        Value::U8(v) => u64::from(*v),
        Value::I8(v) => u64::from(*v as u8),
        Value::U16(v) => u64::from(*v),
        Value::I16(v) => u64::from(*v as u16),
        Value::U32(v) => u64::from(*v),
        Value::I32(v) => u64::from(*v as u32),
        Value::U64(v) => *v,
        Value::I64(v) => *v as u64,
        Value::Usize(v) => *v as u64,
        Value::Isize(v) => *v as u64,
        Value::Bool(b) => u64::from(*b),
        Value::Char(c) => u64::from(*c as u32),
        other => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("cannot write `{other}` to Volatile register"),
                span.clone(),
            ))
        }
    })
}

pub(crate) fn find_button_handler<'a>(node: &'a ViewNode, target_label: &str) -> Option<&'a Value> {
    match node {
        ViewNode::Button { label, on_click } if label == target_label => Some(on_click),
        ViewNode::VStack { children, .. } | ViewNode::HStack { children, .. } => children
            .iter()
            .find_map(|child| find_button_handler(child, target_label)),
        _ => None,
    }
}

fn find_indexed_view_handler<'a>(
    node: &'a ViewNode,
    target_index: usize,
    seen: &mut usize,
    extract: fn(&ViewNode) -> Option<&Value>,
) -> Option<&'a Value> {
    if let Some(handler) = extract(node) {
        if *seen == target_index {
            return Some(handler);
        }
        *seen += 1;
        return None;
    }
    match node {
        ViewNode::VStack { children, .. } | ViewNode::HStack { children, .. } => children
            .iter()
            .find_map(|child| find_indexed_view_handler(child, target_index, seen, extract)),
        _ => None,
    }
}

pub(crate) fn find_input_handler(node: &ViewNode, target_index: usize) -> Option<&Value> {
    let mut seen = 0;
    find_indexed_view_handler(node, target_index, &mut seen, |n| match n {
        ViewNode::Input { on_change, .. } => Some(on_change),
        _ => None,
    })
}

pub(crate) fn find_checkbox_handler(node: &ViewNode, target_index: usize) -> Option<&Value> {
    let mut seen = 0;
    find_indexed_view_handler(node, target_index, &mut seen, |n| match n {
        ViewNode::Checkbox { on_toggle, .. } => Some(on_toggle),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interp::{Interpreter, RuntimeConfig};
    use crate::ir::{
        MirArg, MirCallee, MirConst, MirFn, MirFnId, MirParam, MirProgram, MirStmt, Operand, Place,
        Projection, Rvalue, Terminator,
    };
    use crate::lower::lower_workspace;
    use crate::value::EvalOutcome;
    use faro_check::{check_workspace_detailed, SourceFile};
    use faro_syntax::ast::{BinaryOp, ParamMode};

    fn compile_program(name: &str, src: &str) -> MirProgram {
        let checked = check_workspace_detailed(&[SourceFile {
            name: name.to_string(),
            content: src.to_string(),
        }]);
        assert!(
            checked.diagnostics.is_empty(),
            "frontend diagnostics on {name}: {:#?}",
            checked.diagnostics
        );
        lower_workspace(&checked).expect("lowering should succeed")
    }

    #[test]
    fn mmio_bus_scripted_reads_endianness_and_trace() {
        let mut bus = MmioBus::new();
        bus.seed_reads(0x1000_0005, vec![0x00, 0x00, 0x20]);
        assert_eq!(bus.read_u8(0x1000_0005), 0x00);
        assert_eq!(bus.read_u8(0x1000_0005), 0x00);
        assert_eq!(bus.read_u8(0x1000_0005), 0x20);
        // Queue exhausted -> falls back to little-endian memory (0).
        assert_eq!(bus.read_u8(0x1000_0005), 0x00);

        bus.write_u32(0x2000, 0x1234_5678);
        assert_eq!(bus.read_u8(0x2000), 0x78);
        assert_eq!(bus.read_u8(0x2001), 0x56);
        assert_eq!(bus.read_u16(0x2002), 0x1234);
        assert_eq!(bus.read_u32(0x2000), 0x1234_5678);

        bus.record_asm("wfi".into());
        assert_eq!(bus.trace().last(), Some(&MmioEvent::Asm("wfi".to_string())));
        assert_eq!(
            bus.trace()[4],
            MmioEvent::Write {
                addr: 0x2000,
                width: 4,
                value: 0x1234_5678,
            }
        );
    }

    #[test]
    fn repr_c_alignment_and_field_projection() {
        let mut prog = MirProgram::new();
        prog.structs.insert(
            "MixedRegs".into(),
            MirStructDef {
                name: "MixedRegs".into(),
                module_id: "test".into(),
                is_pub: true,
                fields: vec![
                    (
                        "ctrl".into(),
                        Ty::Named {
                            name: "Volatile".into(),
                            args: vec![Ty::Prim(PrimTy::U8)],
                        },
                    ),
                    (
                        "data".into(),
                        Ty::Named {
                            name: "Volatile".into(),
                            args: vec![Ty::Prim(PrimTy::U32)],
                        },
                    ),
                    (
                        "status".into(),
                        Ty::Named {
                            name: "Volatile".into(),
                            args: vec![Ty::Prim(PrimTy::U16)],
                        },
                    ),
                ],
                is_unique: false,
                is_repr_c: true,
                is_packed: false,
                align: None,
                invariants: vec![],
                discard_fn: None,
            },
        );
        assert_eq!(
            project_mmio_field(&prog, "MixedRegs", 0x4000_0000, "ctrl").unwrap(),
            Value::Volatile {
                addr: 0x4000_0000,
                width: 1,
                ty_name: "u8".into(),
            }
        );
        assert_eq!(
            project_mmio_field(&prog, "MixedRegs", 0x4000_0000, "data").unwrap(),
            Value::Volatile {
                addr: 0x4000_0004,
                width: 4,
                ty_name: "u32".into(),
            }
        );
        assert_eq!(
            project_mmio_field(&prog, "MixedRegs", 0x4000_0000, "status").unwrap(),
            Value::Volatile {
                addr: 0x4000_0008,
                width: 2,
                ty_name: "u16".into(),
            }
        );
        assert_eq!(type_name_size_and_align(&prog, "MixedRegs"), (12, 4));
    }

    #[test]
    fn ui_runtime_signal_lifecycle_and_invalid_signal_trap() {
        let mut ui = UiRuntime::new();
        let sig = ui.create(Value::I32(10), "i32".into());
        let Value::Signal { id, generation, .. } = sig else {
            panic!("expected Signal, got {sig:?}");
        };
        assert_eq!(ui.read(id, generation).unwrap(), Value::I32(10));
        assert_eq!(ui.try_read(id, generation), Some(Value::I32(10)));

        ui.set(id, generation, Value::I32(42)).unwrap();
        assert_eq!(ui.read(id, generation).unwrap(), Value::I32(42));

        ui.dispose(id, generation).unwrap();
        assert_eq!(ui.try_read(id, generation), None);
        let trap = ui.read(id, generation).unwrap_err();
        assert_eq!(trap.kind, TrapKind::InvalidSignal);
        assert_eq!(
            ui.set(id, generation, Value::I32(99)).unwrap_err().kind,
            TrapKind::InvalidSignal
        );

        // Slot reuse allocates a new generation so stale handles still trap.
        let sig2 = ui.create(Value::I32(7), "i32".into());
        let Value::Signal {
            id: id2,
            generation: gen2,
            ..
        } = sig2
        else {
            panic!("expected Signal");
        };
        assert_ne!(generation, gen2);
        assert_eq!(ui.read(id2, gen2).unwrap(), Value::I32(7));
        assert_eq!(
            ui.read(id, generation).unwrap_err().kind,
            TrapKind::InvalidSignal
        );
    }

    #[test]
    fn task_scheduler_nested_scopes() {
        let mut sched = TaskScheduler::new();
        let outer = sched.push_scope();
        let outer_id = TaskScheduler::extract_scope_id(&outer).expect("scope_id");
        assert_eq!(sched.active_depth(), 1);

        let t1 = Value::Closure {
            fn_id: MirFnId(1),
            captures: Vec::new(),
        };
        let t2 = Value::Closure {
            fn_id: MirFnId(2),
            captures: Vec::new(),
        };
        sched.enqueue(Some(outer_id), t1.clone()).unwrap();

        let inner = sched.push_scope();
        let inner_id = TaskScheduler::extract_scope_id(&inner).expect("inner scope_id");
        assert_eq!(sched.active_depth(), 2);
        sched.enqueue(Some(inner_id), t2.clone()).unwrap();

        assert_eq!(sched.pop_scope(inner_id), vec![t2]);
        assert_eq!(sched.active_depth(), 1);
        assert_eq!(sched.pop_scope(outer_id), vec![t1]);
        assert_eq!(sched.active_depth(), 0);
        assert!(sched.enqueue(Some(outer_id), Value::Unit).is_err());
    }

    #[test]
    fn end_to_end_uart_mmio_polling_write_trace_and_asm() {
        let uart_src = include_str!("../../../spec/examples/valid/06_kernel_uart.faro");
        let driver_src = format!(
            r#"{uart_src}

pub fn run_uart_once() -> Ns16550 uses [Hardware] {{
    let regs: Mmio<Ns16550Regs> = unsafe {{ Hardware.map(0x1000_0000) }}
    let mut uart0 = Ns16550.new(regs)
    with {{ Uart: inout uart0 }} {{
        console_print("hi")
    }}
    unsafe {{ Hardware.asm("wfi") }}
    return uart0
}}
"#
        );
        let prog = compile_program("06_kernel_uart.faro", &driver_src);
        let mut interp = Interpreter::new(prog, RuntimeConfig::default());
        // LSR is at offset 5 (0x1000_0005): first poll returns 0x00 (busy),
        // then 0x20 (TX ready) for 'h', then 0x20 for 'i'.
        interp
            .mmio_mut()
            .seed_reads(0x1000_0005, vec![0x00, 0x20, 0x20]);

        let res = interp.call_fn_by_name("run_uart_once", vec![]).unwrap();
        assert!(matches!(
            res,
            EvalOutcome::Return(Value::Struct { ref type_name, .. }) if type_name == "Ns16550"
        ));
        assert_eq!(
            interp.mmio().trace(),
            &[
                MmioEvent::Read {
                    addr: 0x1000_0005,
                    width: 1,
                    value: 0x00,
                },
                MmioEvent::Read {
                    addr: 0x1000_0005,
                    width: 1,
                    value: 0x20,
                },
                MmioEvent::Write {
                    addr: 0x1000_0000,
                    width: 1,
                    value: u64::from(b'h'),
                },
                MmioEvent::Read {
                    addr: 0x1000_0005,
                    width: 1,
                    value: 0x20,
                },
                MmioEvent::Write {
                    addr: 0x1000_0000,
                    width: 1,
                    value: u64::from(b'i'),
                },
                MmioEvent::Asm("wfi".to_string()),
            ]
        );
    }

    #[test]
    fn end_to_end_ui_signal_lifecycle_and_view_callbacks() {
        let counter_src = include_str!("../../../spec/examples/valid/08_ui_counter_view.faro");
        let full_src = format!(
            r#"{counter_src}

pub fn make_controls(
    count: Signal<i32>,
    name: Signal<String>,
    enabled: Signal<bool>,
) -> View uses [Alloc, Ui] {{
    let cview = counter_view(count)
    return ui.vstack(gap: 8, children: [
        cview,
        ui.input(value: Ui.read(name), on_change: |s| Ui.set(name, s)),
        ui.checkbox(checked: Ui.read(enabled), on_toggle: |b| Ui.set(enabled, b)),
    ])
}}

pub fn test_ui_flow() -> (i32, Option<i32>) uses [Alloc, Ui] {{
    let init: i32 = 10
    let sig: Signal<i32> = Ui.signal(init)
    let v15: i32 = 15
    Ui.set(sig, v15)
    Ui.update(sig, |v| v + 5)
    let cur = Ui.read(sig)
    Ui.dispose(sig)
    let after = Ui.try_read(sig)
    return (cur, after)
}}

pub fn read_disposed_traps() -> i32 uses [Alloc, Ui] {{
    let init: i32 = 1
    let sig: Signal<i32> = Ui.signal(init)
    Ui.dispose(sig)
    return Ui.read(sig)
}}
"#
        );
        let prog = compile_program("08_ui_counter_view.faro", &full_src);
        let mut interp = Interpreter::new(prog, RuntimeConfig::default());

        let flow = interp.call_fn_by_name("test_ui_flow", vec![]).unwrap();
        assert_eq!(
            flow,
            EvalOutcome::Return(Value::Tuple(vec![Value::I32(20), Value::Option(None)]))
        );
        assert_eq!(
            interp
                .call_fn_by_name("read_disposed_traps", vec![])
                .unwrap_err()
                .kind,
            TrapKind::InvalidSignal
        );

        // Drive counter_view + input + checkbox through View callbacks.
        let count_sig = interp.ui_mut().create(Value::I32(0), "i32".into());
        let name_sig = interp
            .ui_mut()
            .create(Value::Str("init".into()), "String".into());
        let enabled_sig = interp.ui_mut().create(Value::Bool(false), "bool".into());

        let EvalOutcome::Return(Value::View(view)) = interp
            .call_fn_by_name(
                "make_controls",
                vec![count_sig.clone(), name_sig.clone(), enabled_sig.clone()],
            )
            .unwrap()
        else {
            panic!("expected View");
        };

        assert!(interp.fire_button_click(&view, "Increment").unwrap());
        assert!(interp.fire_button_click(&view, "Increment").unwrap());
        assert!(!interp.fire_button_click(&view, "NonExistent").unwrap());
        assert!(interp
            .fire_input_change(&view, 0, "faro".to_string())
            .unwrap());
        assert!(interp.fire_checkbox_toggle(&view, 0, true).unwrap());

        let Value::Signal {
            id: cid,
            generation: cgen,
            ..
        } = count_sig
        else {
            unreachable!()
        };
        let Value::Signal {
            id: nid,
            generation: ngen,
            ..
        } = name_sig
        else {
            unreachable!()
        };
        let Value::Signal {
            id: eid,
            generation: egen,
            ..
        } = enabled_sig
        else {
            unreachable!()
        };
        assert_eq!(interp.ui().read(cid, cgen).unwrap(), Value::I32(2));
        assert_eq!(
            interp.ui().read(nid, ngen).unwrap(),
            Value::Str("faro".into())
        );
        assert_eq!(interp.ui().read(eid, egen).unwrap(), Value::Bool(true));
    }

    #[test]
    fn task_scope_runs_spawned_tasks_and_cancels_on_error_with_unique_discard() {
        let sp = Span::new("test.faro", 0, 0);
        let base_src = r#"
pub enum TaskErr { Boom }
pub static mut DISCARD_LOG: Vec<u64> = Vec.new()
pub unique struct Guard {
    pub id: u64,
}
impl Guard {
    pub fn discard(take self) uses [Global, RawMem, Alloc] {
        unsafe {
            DISCARD_LOG.push(self.id)
        }
    }
}
pub fn take_guard(take g: Guard) -> u64 uses [Global, RawMem, Alloc] {
    let out = g.id
    g.discard()
    return out
}
pub fn get_discard_log() -> Vec<u64> uses [Global, RawMem, Alloc] {
    unsafe {
        return DISCARD_LOG.copy()
    }
}
"#;
        let mut prog = compile_program("task_test.faro", base_src);

        // 1. Success path: outer fn `run_scope_ok() -> i64` with local `total = 10`
        // task_a(mut_ref_total) adds 5, task_b(mut_ref_total) adds 7.
        let mut task_a = MirFn::new(
            "task_a",
            "task_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        task_a.is_closure = true;
        let ta_cap = task_a.alloc_local(
            Some("total".into()),
            Ty::Named {
                name: "MutRef".into(),
                args: vec![Ty::Prim(PrimTy::I64)],
            },
            true,
            false,
        );
        task_a.params.push(MirParam {
            local: ta_cap,
            name: "total".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Named {
                name: "MutRef".into(),
                args: vec![Ty::Prim(PrimTy::I64)],
            },
        });
        let ta_cur = task_a.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
        let ta_next = task_a.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
        task_a.push_stmt(
            task_a.entry_block(),
            MirStmt::Assign(
                Place::local(ta_cur),
                Rvalue::Use(Operand::Copy(
                    Place::local(ta_cap).with_projection(Projection::Deref),
                )),
            ),
        );
        task_a.push_stmt(
            task_a.entry_block(),
            MirStmt::Assign(
                Place::local(ta_next),
                Rvalue::Binary(
                    BinaryOp::Add,
                    Operand::Copy(Place::local(ta_cur)),
                    Operand::Const(MirConst::Int(5, Ty::Prim(PrimTy::I64))),
                ),
            ),
        );
        task_a.push_stmt(
            task_a.entry_block(),
            MirStmt::Assign(
                Place::local(ta_cap).with_projection(Projection::Deref),
                Rvalue::Use(Operand::Move(Place::local(ta_next))),
            ),
        );
        task_a.set_terminator(
            task_a.entry_block(),
            Terminator::Return(Operand::Const(MirConst::Unit)),
        );
        let task_a_id = prog.alloc_fn(task_a);

        let mut task_b = MirFn::new(
            "task_b",
            "task_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        task_b.is_closure = true;
        let tb_cap = task_b.alloc_local(
            Some("total".into()),
            Ty::Named {
                name: "MutRef".into(),
                args: vec![Ty::Prim(PrimTy::I64)],
            },
            true,
            false,
        );
        task_b.params.push(MirParam {
            local: tb_cap,
            name: "total".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Named {
                name: "MutRef".into(),
                args: vec![Ty::Prim(PrimTy::I64)],
            },
        });
        let tb_cur = task_b.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
        let tb_next = task_b.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
        task_b.push_stmt(
            task_b.entry_block(),
            MirStmt::Assign(
                Place::local(tb_cur),
                Rvalue::Use(Operand::Copy(
                    Place::local(tb_cap).with_projection(Projection::Deref),
                )),
            ),
        );
        task_b.push_stmt(
            task_b.entry_block(),
            MirStmt::Assign(
                Place::local(tb_next),
                Rvalue::Binary(
                    BinaryOp::Add,
                    Operand::Copy(Place::local(tb_cur)),
                    Operand::Const(MirConst::Int(7, Ty::Prim(PrimTy::I64))),
                ),
            ),
        );
        task_b.push_stmt(
            task_b.entry_block(),
            MirStmt::Assign(
                Place::local(tb_cap).with_projection(Projection::Deref),
                Rvalue::Use(Operand::Move(Place::local(tb_next))),
            ),
        );
        task_b.set_terminator(
            task_b.entry_block(),
            Terminator::Return(Operand::Const(MirConst::Unit)),
        );
        let task_b_id = prog.alloc_fn(task_b);

        let mut scope_body_ok = MirFn::new(
            "scope_body_ok",
            "task_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        scope_body_ok.is_closure = true;
        let sb_cap = scope_body_ok.alloc_local(
            Some("total_ref".into()),
            Ty::Named {
                name: "MutRef".into(),
                args: vec![Ty::Prim(PrimTy::I64)],
            },
            false,
            false,
        );
        let sb_scope = scope_body_ok.alloc_local(
            Some("s".into()),
            Ty::Named {
                name: "TaskScope".into(),
                args: vec![],
            },
            false,
            false,
        );
        scope_body_ok.params.push(MirParam {
            local: sb_cap,
            name: "total_ref".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Named {
                name: "MutRef".into(),
                args: vec![Ty::Prim(PrimTy::I64)],
            },
        });
        scope_body_ok.params.push(MirParam {
            local: sb_scope,
            name: "s".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Named {
                name: "TaskScope".into(),
                args: vec![],
            },
        });
        let sb_ca = scope_body_ok.alloc_local(None, Ty::Error, false, false);
        let sb_cb = scope_body_ok.alloc_local(None, Ty::Error, false, false);
        let sb_dst1 = scope_body_ok.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let sb_dst2 = scope_body_ok.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        scope_body_ok.push_stmt(
            scope_body_ok.entry_block(),
            MirStmt::Assign(
                Place::local(sb_ca),
                Rvalue::Closure {
                    fn_id: task_a_id,
                    captures: vec![("total".into(), Operand::Copy(Place::local(sb_cap)))],
                },
            ),
        );
        scope_body_ok.push_stmt(
            scope_body_ok.entry_block(),
            MirStmt::Assign(
                Place::local(sb_cb),
                Rvalue::Closure {
                    fn_id: task_b_id,
                    captures: vec![("total".into(), Operand::Copy(Place::local(sb_cap)))],
                },
            ),
        );
        let bb_spawn2 = scope_body_ok.alloc_block();
        let bb_ret = scope_body_ok.alloc_block();
        scope_body_ok.set_terminator(
            scope_body_ok.entry_block(),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "TaskScope".into(),
                    method: "spawn".into(),
                },
                args: vec![
                    MirArg {
                        operand: Operand::Copy(Place::local(sb_scope)),
                        inout_place: None,
                    },
                    MirArg {
                        operand: Operand::Move(Place::local(sb_ca)),
                        inout_place: None,
                    },
                ],
                dst: Place::local(sb_dst1),
                next_bb: bb_spawn2,
                unwind_fail_bb: None,
                span: sp.clone(),
            },
        );
        scope_body_ok.set_terminator(
            bb_spawn2,
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "TaskScope".into(),
                    method: "spawn_parallel".into(),
                },
                args: vec![
                    MirArg {
                        operand: Operand::Copy(Place::local(sb_scope)),
                        inout_place: None,
                    },
                    MirArg {
                        operand: Operand::Move(Place::local(sb_cb)),
                        inout_place: None,
                    },
                ],
                dst: Place::local(sb_dst2),
                next_bb: bb_ret,
                unwind_fail_bb: None,
                span: sp.clone(),
            },
        );
        scope_body_ok.set_terminator(bb_ret, Terminator::Return(Operand::Const(MirConst::Unit)));
        let scope_body_ok_id = prog.alloc_fn(scope_body_ok);

        let mut run_scope_ok = MirFn::new(
            "run_scope_ok",
            "task_test.faro",
            Ty::Prim(PrimTy::I64),
            sp.clone(),
        );
        run_scope_ok.is_pub = true;
        let r_total =
            run_scope_ok.alloc_local(Some("total".into()), Ty::Prim(PrimTy::I64), true, false);
        let r_ref = run_scope_ok.alloc_local(
            None,
            Ty::Named {
                name: "MutRef".into(),
                args: vec![Ty::Prim(PrimTy::I64)],
            },
            false,
            false,
        );
        let r_closure = run_scope_ok.alloc_local(None, Ty::Error, false, false);
        let r_dst = run_scope_ok.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        run_scope_ok.push_stmt(
            run_scope_ok.entry_block(),
            MirStmt::Assign(
                Place::local(r_total),
                Rvalue::Use(Operand::Const(MirConst::Int(10, Ty::Prim(PrimTy::I64)))),
            ),
        );
        run_scope_ok.push_stmt(
            run_scope_ok.entry_block(),
            MirStmt::Assign(
                Place::local(r_ref),
                Rvalue::PlaceRef {
                    place: Place::local(r_total),
                    is_mut: true,
                },
            ),
        );
        run_scope_ok.push_stmt(
            run_scope_ok.entry_block(),
            MirStmt::Assign(
                Place::local(r_closure),
                Rvalue::Closure {
                    fn_id: scope_body_ok_id,
                    captures: vec![("total_ref".into(), Operand::Move(Place::local(r_ref)))],
                },
            ),
        );
        let r_done = run_scope_ok.alloc_block();
        run_scope_ok.set_terminator(
            run_scope_ok.entry_block(),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "task".into(),
                    method: "scope".into(),
                },
                args: vec![MirArg {
                    operand: Operand::Move(Place::local(r_closure)),
                    inout_place: None,
                }],
                dst: Place::local(r_dst),
                next_bb: r_done,
                unwind_fail_bb: None,
                span: sp.clone(),
            },
        );
        run_scope_ok.set_terminator(
            r_done,
            Terminator::Return(Operand::Copy(Place::local(r_total))),
        );
        let run_scope_ok_id = prog.alloc_fn(run_scope_ok);
        prog.pub_fn_by_name
            .insert("run_scope_ok".into(), run_scope_ok_id);

        // 2. Error cancellation path: task_fail fails with TaskErr.Boom;
        // task_guarded(Guard(10)) and task_guarded(Guard(20)) are never started
        // and must be discarded in reverse order [20, 10]!
        let mut task_fail = MirFn::new(
            "task_fail",
            "task_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        task_fail.is_closure = true;
        task_fail.is_fallible = true;
        let tf_err = task_fail.alloc_local(
            None,
            Ty::Named {
                name: "TaskErr".into(),
                args: vec![],
            },
            false,
            false,
        );
        task_fail.push_stmt(
            task_fail.entry_block(),
            MirStmt::Assign(
                Place::local(tf_err),
                Rvalue::Enum {
                    enum_name: "TaskErr".into(),
                    variant: "Boom".into(),
                    fields: vec![],
                },
            ),
        );
        task_fail.set_terminator(
            task_fail.entry_block(),
            Terminator::Fail(Operand::Move(Place::local(tf_err))),
        );
        let task_fail_id = prog.alloc_fn(task_fail);

        let mut task_guarded = MirFn::new(
            "task_guarded",
            "task_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        task_guarded.is_closure = true;
        let tg_cap = task_guarded.alloc_local(
            Some("g".into()),
            Ty::Named {
                name: "Guard".into(),
                args: vec![],
            },
            false,
            true,
        );
        task_guarded.params.push(MirParam {
            local: tg_cap,
            name: "g".into(),
            mode: ParamMode::Take,
            ty: Ty::Named {
                name: "Guard".into(),
                args: vec![],
            },
        });
        task_guarded.set_terminator(
            task_guarded.entry_block(),
            Terminator::Return(Operand::Const(MirConst::Unit)),
        );
        let task_guarded_id = prog.alloc_fn(task_guarded);

        let mut scope_body_fail = MirFn::new(
            "scope_body_fail",
            "task_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        scope_body_fail.is_closure = true;
        let sf_scope = scope_body_fail.alloc_local(
            Some("s".into()),
            Ty::Named {
                name: "TaskScope".into(),
                args: vec![],
            },
            false,
            false,
        );
        scope_body_fail.params.push(MirParam {
            local: sf_scope,
            name: "s".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Named {
                name: "TaskScope".into(),
                args: vec![],
            },
        });
        let sf_g10 = scope_body_fail.alloc_local(None, Ty::Error, false, true);
        let sf_g20 = scope_body_fail.alloc_local(None, Ty::Error, false, true);
        let sf_cf = scope_body_fail.alloc_local(None, Ty::Error, false, false);
        let sf_c1 = scope_body_fail.alloc_local(None, Ty::Error, false, false);
        let sf_c2 = scope_body_fail.alloc_local(None, Ty::Error, false, false);
        let sf_d1 = scope_body_fail.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let sf_d2 = scope_body_fail.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let sf_d3 = scope_body_fail.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);

        scope_body_fail.push_stmt(
            scope_body_fail.entry_block(),
            MirStmt::Assign(
                Place::local(sf_g10),
                Rvalue::Struct {
                    type_name: "Guard".into(),
                    fields: vec![(
                        "id".into(),
                        Operand::Const(MirConst::Int(10, Ty::Prim(PrimTy::U64))),
                    )],
                },
            ),
        );
        scope_body_fail.push_stmt(
            scope_body_fail.entry_block(),
            MirStmt::Assign(
                Place::local(sf_g20),
                Rvalue::Struct {
                    type_name: "Guard".into(),
                    fields: vec![(
                        "id".into(),
                        Operand::Const(MirConst::Int(20, Ty::Prim(PrimTy::U64))),
                    )],
                },
            ),
        );
        scope_body_fail.push_stmt(
            scope_body_fail.entry_block(),
            MirStmt::Assign(
                Place::local(sf_cf),
                Rvalue::Closure {
                    fn_id: task_fail_id,
                    captures: vec![],
                },
            ),
        );
        scope_body_fail.push_stmt(
            scope_body_fail.entry_block(),
            MirStmt::Assign(
                Place::local(sf_c1),
                Rvalue::Closure {
                    fn_id: task_guarded_id,
                    captures: vec![("g".into(), Operand::Move(Place::local(sf_g10)))],
                },
            ),
        );
        scope_body_fail.push_stmt(
            scope_body_fail.entry_block(),
            MirStmt::Assign(
                Place::local(sf_c2),
                Rvalue::Closure {
                    fn_id: task_guarded_id,
                    captures: vec![("g".into(), Operand::Move(Place::local(sf_g20)))],
                },
            ),
        );
        let sfb2 = scope_body_fail.alloc_block();
        let sfb3 = scope_body_fail.alloc_block();
        let sfb_ret = scope_body_fail.alloc_block();
        scope_body_fail.set_terminator(
            scope_body_fail.entry_block(),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "TaskScope".into(),
                    method: "spawn".into(),
                },
                args: vec![
                    MirArg {
                        operand: Operand::Copy(Place::local(sf_scope)),
                        inout_place: None,
                    },
                    MirArg {
                        operand: Operand::Move(Place::local(sf_cf)),
                        inout_place: None,
                    },
                ],
                dst: Place::local(sf_d1),
                next_bb: sfb2,
                unwind_fail_bb: None,
                span: sp.clone(),
            },
        );
        scope_body_fail.set_terminator(
            sfb2,
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "TaskScope".into(),
                    method: "spawn".into(),
                },
                args: vec![
                    MirArg {
                        operand: Operand::Copy(Place::local(sf_scope)),
                        inout_place: None,
                    },
                    MirArg {
                        operand: Operand::Move(Place::local(sf_c1)),
                        inout_place: None,
                    },
                ],
                dst: Place::local(sf_d2),
                next_bb: sfb3,
                unwind_fail_bb: None,
                span: sp.clone(),
            },
        );
        scope_body_fail.set_terminator(
            sfb3,
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "TaskScope".into(),
                    method: "spawn_parallel".into(),
                },
                args: vec![
                    MirArg {
                        operand: Operand::Copy(Place::local(sf_scope)),
                        inout_place: None,
                    },
                    MirArg {
                        operand: Operand::Move(Place::local(sf_c2)),
                        inout_place: None,
                    },
                ],
                dst: Place::local(sf_d3),
                next_bb: sfb_ret,
                unwind_fail_bb: None,
                span: sp.clone(),
            },
        );
        scope_body_fail.set_terminator(sfb_ret, Terminator::Return(Operand::Const(MirConst::Unit)));
        let scope_body_fail_id = prog.alloc_fn(scope_body_fail);

        let mut run_scope_fail = MirFn::new(
            "run_scope_fail",
            "task_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        run_scope_fail.is_pub = true;
        run_scope_fail.is_fallible = true;
        let rf_cl = run_scope_fail.alloc_local(None, Ty::Error, false, false);
        let rf_dst = run_scope_fail.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        run_scope_fail.push_stmt(
            run_scope_fail.entry_block(),
            MirStmt::Assign(
                Place::local(rf_cl),
                Rvalue::Closure {
                    fn_id: scope_body_fail_id,
                    captures: vec![],
                },
            ),
        );
        let rf_ok = run_scope_fail.alloc_block();
        let rf_err = run_scope_fail.alloc_block();
        run_scope_fail.set_terminator(
            run_scope_fail.entry_block(),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "task".into(),
                    method: "scope".into(),
                },
                args: vec![MirArg {
                    operand: Operand::Move(Place::local(rf_cl)),
                    inout_place: None,
                }],
                dst: Place::local(rf_dst),
                next_bb: rf_ok,
                unwind_fail_bb: Some(rf_err),
                span: sp,
            },
        );
        run_scope_fail.set_terminator(rf_ok, Terminator::Return(Operand::Const(MirConst::Unit)));
        run_scope_fail.set_terminator(
            rf_err,
            Terminator::Fail(Operand::Move(Place::local(rf_dst))),
        );
        let run_scope_fail_id = prog.alloc_fn(run_scope_fail);
        prog.pub_fn_by_name
            .insert("run_scope_fail".into(), run_scope_fail_id);

        let mut interp = Interpreter::new(prog, RuntimeConfig::default());
        assert_eq!(
            interp.call_fn_by_name("run_scope_ok", vec![]).unwrap(),
            EvalOutcome::Return(Value::I64(22))
        );
        assert_eq!(
            interp.call_fn_by_name("run_scope_fail", vec![]).unwrap(),
            EvalOutcome::Fail(Value::Enum {
                enum_name: "TaskErr".into(),
                variant: "Boom".into(),
                fields: vec![],
            })
        );
        assert_eq!(
            interp.call_fn_by_name("get_discard_log", vec![]).unwrap(),
            EvalOutcome::Return(Value::Vec(vec![Value::U64(20), Value::U64(10)]))
        );
    }

    #[test]
    fn task_scope_body_failure_and_result_err_cancel_queued_tasks() {
        let sp = Span::new("test.faro", 0, 0);
        let base_src = r#"
pub enum TaskErr { BodyBoom, TaskResultBoom }
pub static mut LOG: Vec<u64> = Vec.new()
pub unique struct Guard {
    pub id: u64,
}
impl Guard {
    pub fn discard(take self) uses [Global, RawMem, Alloc] {
        unsafe {
            LOG.push(self.id)
        }
    }
}
pub fn take_guard(take g: Guard) -> u64 uses [Global, RawMem, Alloc] {
    let out = g.id
    g.discard()
    return out
}
pub fn take_log() -> Vec<u64> uses [Global, RawMem, Alloc] {
    unsafe {
        let out = LOG.copy()
        LOG.clear()
        return out
    }
}
"#;
        let mut prog = compile_program("cancel_test.faro", base_src);

        let mut task_guarded = MirFn::new(
            "task_guarded",
            "cancel_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        task_guarded.is_closure = true;
        let tg_cap = task_guarded.alloc_local(
            Some("g".into()),
            Ty::Named {
                name: "Guard".into(),
                args: vec![],
            },
            false,
            true,
        );
        task_guarded.params.push(MirParam {
            local: tg_cap,
            name: "g".into(),
            mode: ParamMode::Take,
            ty: Ty::Named {
                name: "Guard".into(),
                args: vec![],
            },
        });
        task_guarded.set_terminator(
            task_guarded.entry_block(),
            Terminator::Return(Operand::Const(MirConst::Unit)),
        );
        let task_guarded_id = prog.alloc_fn(task_guarded);

        // Case A: body closure spawns Guard(1) and Guard(2) then fails with BodyBoom.
        let mut body_fails = MirFn::new(
            "body_fails",
            "cancel_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        body_fails.is_closure = true;
        body_fails.is_fallible = true;
        let bf_scope = body_fails.alloc_local(
            Some("s".into()),
            Ty::Named {
                name: "TaskScope".into(),
                args: vec![],
            },
            false,
            false,
        );
        body_fails.params.push(MirParam {
            local: bf_scope,
            name: "s".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Named {
                name: "TaskScope".into(),
                args: vec![],
            },
        });
        let bf_g1 = body_fails.alloc_local(None, Ty::Error, false, true);
        let bf_g2 = body_fails.alloc_local(None, Ty::Error, false, true);
        let bf_c1 = body_fails.alloc_local(None, Ty::Error, false, false);
        let bf_c2 = body_fails.alloc_local(None, Ty::Error, false, false);
        let bf_d1 = body_fails.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let bf_d2 = body_fails.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let bf_err = body_fails.alloc_local(None, Ty::Error, false, false);

        body_fails.push_stmt(
            body_fails.entry_block(),
            MirStmt::Assign(
                Place::local(bf_g1),
                Rvalue::Struct {
                    type_name: "Guard".into(),
                    fields: vec![(
                        "id".into(),
                        Operand::Const(MirConst::Int(1, Ty::Prim(PrimTy::U64))),
                    )],
                },
            ),
        );
        body_fails.push_stmt(
            body_fails.entry_block(),
            MirStmt::Assign(
                Place::local(bf_g2),
                Rvalue::Struct {
                    type_name: "Guard".into(),
                    fields: vec![(
                        "id".into(),
                        Operand::Const(MirConst::Int(2, Ty::Prim(PrimTy::U64))),
                    )],
                },
            ),
        );
        body_fails.push_stmt(
            body_fails.entry_block(),
            MirStmt::Assign(
                Place::local(bf_c1),
                Rvalue::Closure {
                    fn_id: task_guarded_id,
                    captures: vec![("g".into(), Operand::Move(Place::local(bf_g1)))],
                },
            ),
        );
        body_fails.push_stmt(
            body_fails.entry_block(),
            MirStmt::Assign(
                Place::local(bf_c2),
                Rvalue::Closure {
                    fn_id: task_guarded_id,
                    captures: vec![("g".into(), Operand::Move(Place::local(bf_g2)))],
                },
            ),
        );
        let bfb2 = body_fails.alloc_block();
        let bfb_fail = body_fails.alloc_block();
        body_fails.set_terminator(
            body_fails.entry_block(),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "TaskScope".into(),
                    method: "spawn".into(),
                },
                args: vec![
                    MirArg {
                        operand: Operand::Copy(Place::local(bf_scope)),
                        inout_place: None,
                    },
                    MirArg {
                        operand: Operand::Move(Place::local(bf_c1)),
                        inout_place: None,
                    },
                ],
                dst: Place::local(bf_d1),
                next_bb: bfb2,
                unwind_fail_bb: None,
                span: sp.clone(),
            },
        );
        body_fails.set_terminator(
            bfb2,
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "TaskScope".into(),
                    method: "spawn".into(),
                },
                args: vec![
                    MirArg {
                        operand: Operand::Copy(Place::local(bf_scope)),
                        inout_place: None,
                    },
                    MirArg {
                        operand: Operand::Move(Place::local(bf_c2)),
                        inout_place: None,
                    },
                ],
                dst: Place::local(bf_d2),
                next_bb: bfb_fail,
                unwind_fail_bb: None,
                span: sp.clone(),
            },
        );
        body_fails.push_stmt(
            bfb_fail,
            MirStmt::Assign(
                Place::local(bf_err),
                Rvalue::Enum {
                    enum_name: "TaskErr".into(),
                    variant: "BodyBoom".into(),
                    fields: vec![],
                },
            ),
        );
        body_fails.set_terminator(
            bfb_fail,
            Terminator::Fail(Operand::Move(Place::local(bf_err))),
        );
        let body_fails_id = prog.alloc_fn(body_fails);

        let mut run_body_fails = MirFn::new(
            "run_body_fails",
            "cancel_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        run_body_fails.is_pub = true;
        run_body_fails.is_fallible = true;
        let rbf_cl = run_body_fails.alloc_local(None, Ty::Error, false, false);
        let rbf_dst = run_body_fails.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        run_body_fails.push_stmt(
            run_body_fails.entry_block(),
            MirStmt::Assign(
                Place::local(rbf_cl),
                Rvalue::Closure {
                    fn_id: body_fails_id,
                    captures: vec![],
                },
            ),
        );
        let rbf_ok = run_body_fails.alloc_block();
        let rbf_err = run_body_fails.alloc_block();
        run_body_fails.set_terminator(
            run_body_fails.entry_block(),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "task".into(),
                    method: "scope".into(),
                },
                args: vec![MirArg {
                    operand: Operand::Move(Place::local(rbf_cl)),
                    inout_place: None,
                }],
                dst: Place::local(rbf_dst),
                next_bb: rbf_ok,
                unwind_fail_bb: Some(rbf_err),
                span: sp.clone(),
            },
        );
        run_body_fails.set_terminator(rbf_ok, Terminator::Return(Operand::Const(MirConst::Unit)));
        run_body_fails.set_terminator(
            rbf_err,
            Terminator::Fail(Operand::Move(Place::local(rbf_dst))),
        );
        let run_body_fails_id = prog.alloc_fn(run_body_fails);
        prog.pub_fn_by_name
            .insert("run_body_fails".into(), run_body_fails_id);

        // Case B: task_result_err returns Value::Result(Err(TaskErr.TaskResultBoom)),
        // cancelling queued task holding Guard(7).
        let mut task_result_err = MirFn::new(
            "task_result_err",
            "cancel_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        task_result_err.is_closure = true;
        let tre_inner = task_result_err.alloc_local(None, Ty::Error, false, false);
        let tre_res = task_result_err.alloc_local(None, Ty::Error, false, false);
        task_result_err.push_stmt(
            task_result_err.entry_block(),
            MirStmt::Assign(
                Place::local(tre_inner),
                Rvalue::Enum {
                    enum_name: "TaskErr".into(),
                    variant: "TaskResultBoom".into(),
                    fields: vec![],
                },
            ),
        );
        task_result_err.push_stmt(
            task_result_err.entry_block(),
            MirStmt::Assign(
                Place::local(tre_res),
                Rvalue::WrapResult {
                    is_ok: false,
                    value: Operand::Move(Place::local(tre_inner)),
                },
            ),
        );
        task_result_err.set_terminator(
            task_result_err.entry_block(),
            Terminator::Return(Operand::Move(Place::local(tre_res))),
        );
        let task_result_err_id = prog.alloc_fn(task_result_err);

        let mut body_res_err = MirFn::new(
            "body_res_err",
            "cancel_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        body_res_err.is_closure = true;
        let bre_scope = body_res_err.alloc_local(
            Some("s".into()),
            Ty::Named {
                name: "TaskScope".into(),
                args: vec![],
            },
            false,
            false,
        );
        body_res_err.params.push(MirParam {
            local: bre_scope,
            name: "s".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Named {
                name: "TaskScope".into(),
                args: vec![],
            },
        });
        let bre_g7 = body_res_err.alloc_local(None, Ty::Error, false, true);
        let bre_cf = body_res_err.alloc_local(None, Ty::Error, false, false);
        let bre_cg = body_res_err.alloc_local(None, Ty::Error, false, false);
        let bre_d1 = body_res_err.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        let bre_d2 = body_res_err.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        body_res_err.push_stmt(
            body_res_err.entry_block(),
            MirStmt::Assign(
                Place::local(bre_g7),
                Rvalue::Struct {
                    type_name: "Guard".into(),
                    fields: vec![(
                        "id".into(),
                        Operand::Const(MirConst::Int(7, Ty::Prim(PrimTy::U64))),
                    )],
                },
            ),
        );
        body_res_err.push_stmt(
            body_res_err.entry_block(),
            MirStmt::Assign(
                Place::local(bre_cf),
                Rvalue::Closure {
                    fn_id: task_result_err_id,
                    captures: vec![],
                },
            ),
        );
        body_res_err.push_stmt(
            body_res_err.entry_block(),
            MirStmt::Assign(
                Place::local(bre_cg),
                Rvalue::Closure {
                    fn_id: task_guarded_id,
                    captures: vec![("g".into(), Operand::Move(Place::local(bre_g7)))],
                },
            ),
        );
        let bre_b2 = body_res_err.alloc_block();
        let bre_ret = body_res_err.alloc_block();
        body_res_err.set_terminator(
            body_res_err.entry_block(),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "TaskScope".into(),
                    method: "spawn".into(),
                },
                args: vec![
                    MirArg {
                        operand: Operand::Copy(Place::local(bre_scope)),
                        inout_place: None,
                    },
                    MirArg {
                        operand: Operand::Move(Place::local(bre_cf)),
                        inout_place: None,
                    },
                ],
                dst: Place::local(bre_d1),
                next_bb: bre_b2,
                unwind_fail_bb: None,
                span: sp.clone(),
            },
        );
        body_res_err.set_terminator(
            bre_b2,
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "TaskScope".into(),
                    method: "spawn".into(),
                },
                args: vec![
                    MirArg {
                        operand: Operand::Copy(Place::local(bre_scope)),
                        inout_place: None,
                    },
                    MirArg {
                        operand: Operand::Move(Place::local(bre_cg)),
                        inout_place: None,
                    },
                ],
                dst: Place::local(bre_d2),
                next_bb: bre_ret,
                unwind_fail_bb: None,
                span: sp.clone(),
            },
        );
        body_res_err.set_terminator(bre_ret, Terminator::Return(Operand::Const(MirConst::Unit)));
        let body_res_err_id = prog.alloc_fn(body_res_err);

        let mut run_res_err = MirFn::new(
            "run_res_err",
            "cancel_test.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        run_res_err.is_pub = true;
        run_res_err.is_fallible = true;
        let rre_cl = run_res_err.alloc_local(None, Ty::Error, false, false);
        let rre_dst = run_res_err.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        run_res_err.push_stmt(
            run_res_err.entry_block(),
            MirStmt::Assign(
                Place::local(rre_cl),
                Rvalue::Closure {
                    fn_id: body_res_err_id,
                    captures: vec![],
                },
            ),
        );
        let rre_ok = run_res_err.alloc_block();
        let rre_err = run_res_err.alloc_block();
        run_res_err.set_terminator(
            run_res_err.entry_block(),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "task".into(),
                    method: "scope".into(),
                },
                args: vec![MirArg {
                    operand: Operand::Move(Place::local(rre_cl)),
                    inout_place: None,
                }],
                dst: Place::local(rre_dst),
                next_bb: rre_ok,
                unwind_fail_bb: Some(rre_err),
                span: sp,
            },
        );
        run_res_err.set_terminator(rre_ok, Terminator::Return(Operand::Const(MirConst::Unit)));
        run_res_err.set_terminator(
            rre_err,
            Terminator::Fail(Operand::Move(Place::local(rre_dst))),
        );
        let run_res_err_id = prog.alloc_fn(run_res_err);
        prog.pub_fn_by_name
            .insert("run_res_err".into(), run_res_err_id);

        let mut interp = Interpreter::new(prog, RuntimeConfig::default());
        assert_eq!(
            interp.call_fn_by_name("run_body_fails", vec![]).unwrap(),
            EvalOutcome::Fail(Value::Enum {
                enum_name: "TaskErr".into(),
                variant: "BodyBoom".into(),
                fields: vec![],
            })
        );
        assert_eq!(
            interp.call_fn_by_name("take_log", vec![]).unwrap(),
            EvalOutcome::Return(Value::Vec(vec![Value::U64(2), Value::U64(1)]))
        );

        assert_eq!(
            interp.call_fn_by_name("run_res_err", vec![]).unwrap(),
            EvalOutcome::Fail(Value::Enum {
                enum_name: "TaskErr".into(),
                variant: "TaskResultBoom".into(),
                fields: vec![],
            })
        );
        assert_eq!(
            interp.call_fn_by_name("take_log", vec![]).unwrap(),
            EvalOutcome::Return(Value::Vec(vec![Value::U64(7)]))
        );
    }

    #[test]
    fn run_tests_resets_mmio_ui_and_scheduler_between_tests() {
        let prog = compile_program(
            "iso.faro",
            r#"
@repr(C)
pub struct Reg {
    pub data: Volatile<u8>,
}

pub fn touch_hw_and_ui() -> (Mmio<Reg>, Signal<i64>) uses [Hardware, Ui, Alloc] {
    let regs: Mmio<Reg> = unsafe { Hardware.map(0x2000) }
    regs.data.write(0x55)
    let s: Signal<i64> = Ui.signal(99)
    return (regs, s)
}

@test
fn test_first() {
    let _ = 1
}

@test
fn test_second() {
    let _ = 2
}
"#,
        );
        let mut interp = Interpreter::new(prog, RuntimeConfig::default());
        let EvalOutcome::Return(Value::Tuple(items)) =
            interp.call_fn_by_name("touch_hw_and_ui", vec![]).unwrap()
        else {
            panic!("expected Tuple");
        };
        let Value::Signal { id, generation, .. } = items[1] else {
            panic!("expected Signal");
        };
        assert_eq!(interp.mmio().trace().len(), 1);
        assert_eq!(interp.ui().read(id, generation).unwrap(), Value::I64(99));

        let report = interp.run_tests(None);
        assert!(report.ok);
        assert_eq!(report.passed, 2);
        assert!(interp.mmio().trace().is_empty());
        assert_eq!(
            interp.ui().read(id, generation).unwrap_err().kind,
            TrapKind::InvalidSignal
        );
    }

    #[test]
    fn task_scope_preserves_non_unit_body_outcome() {
        let sp = Span::new("task_ret.faro", 0, 0);
        let mut prog = compile_program("task_ret.faro", "pub static mut RAN: bool = false");

        let mut task_fn = MirFn::new(
            "spawned_ok",
            "task_ret.faro",
            Ty::Prim(PrimTy::Unit),
            sp.clone(),
        );
        task_fn.is_closure = true;
        task_fn.set_terminator(
            task_fn.entry_block(),
            Terminator::Return(Operand::Const(MirConst::Unit)),
        );
        let task_fn_id = prog.alloc_fn(task_fn);

        let mut body_fn = MirFn::new(
            "body_non_unit",
            "task_ret.faro",
            Ty::Prim(PrimTy::I64),
            sp.clone(),
        );
        body_fn.is_closure = true;
        let scope_param = body_fn.alloc_local(
            Some("scope".into()),
            Ty::Named {
                name: "TaskScope".into(),
                args: vec![],
            },
            false,
            false,
        );
        body_fn.params.push(MirParam {
            local: scope_param,
            name: "scope".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Named {
                name: "TaskScope".into(),
                args: vec![],
            },
        });
        let clos_local = body_fn.alloc_local(None, Ty::Error, false, false);
        let spawn_dst = body_fn.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
        body_fn.push_stmt(
            body_fn.entry_block(),
            MirStmt::Assign(
                Place::local(clos_local),
                Rvalue::Closure {
                    fn_id: task_fn_id,
                    captures: vec![],
                },
            ),
        );
        let ret_bb = body_fn.alloc_block();
        body_fn.set_terminator(
            body_fn.entry_block(),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "TaskScope".into(),
                    method: "spawn".into(),
                },
                args: vec![
                    MirArg {
                        operand: Operand::Copy(Place::local(scope_param)),
                        inout_place: None,
                    },
                    MirArg {
                        operand: Operand::Move(Place::local(clos_local)),
                        inout_place: None,
                    },
                ],
                dst: Place::local(spawn_dst),
                next_bb: ret_bb,
                unwind_fail_bb: None,
                span: sp.clone(),
            },
        );
        body_fn.set_terminator(
            ret_bb,
            Terminator::Return(Operand::Const(MirConst::Int(42, Ty::Prim(PrimTy::I64)))),
        );
        let body_fn_id = prog.alloc_fn(body_fn);

        let mut runner = MirFn::new("run", "task_ret.faro", Ty::Prim(PrimTy::I64), sp.clone());
        let body_clos = runner.alloc_local(None, Ty::Error, false, false);
        let res_local = runner.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
        runner.push_stmt(
            runner.entry_block(),
            MirStmt::Assign(
                Place::local(body_clos),
                Rvalue::Closure {
                    fn_id: body_fn_id,
                    captures: vec![],
                },
            ),
        );
        let exit_bb = runner.alloc_block();
        runner.set_terminator(
            runner.entry_block(),
            Terminator::Call {
                callee: MirCallee::Builtin {
                    target: "task".into(),
                    method: "scope".into(),
                },
                args: vec![MirArg {
                    operand: Operand::Move(Place::local(body_clos)),
                    inout_place: None,
                }],
                dst: Place::local(res_local),
                next_bb: exit_bb,
                unwind_fail_bb: None,
                span: sp,
            },
        );
        runner.set_terminator(
            exit_bb,
            Terminator::Return(Operand::Move(Place::local(res_local))),
        );
        prog.alloc_fn(runner);

        let mut interp = Interpreter::new(prog, RuntimeConfig::default());
        assert_eq!(
            interp.call_fn_by_name("run", vec![]).unwrap(),
            EvalOutcome::Return(Value::I64(42))
        );
    }
}
