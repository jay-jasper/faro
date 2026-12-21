//! Native zero-dependency WebAssembly 1.0 binary emitter for Faro MIR.

use faro_mir::{
    BasicBlock, MirCallee, MirConst, MirFn, MirFnId, MirProgram, MirStmt, Operand, Place, Rvalue,
    Terminator,
};
use faro_syntax::ast::{BinaryOp, UnaryOp};
use faro_types::ty::{PrimTy, Ty};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;

/// Alias for [`MirProgram`] when referring to a lowered MIR compilation unit.
pub type MirModule = MirProgram;

/// Error returned when a [`MirProgram`] cannot be lowered to WebAssembly 1.0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WasmError {
    pub message: String,
}

impl WasmError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for WasmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WasmError {}

/// Encodes an unsigned 32-bit integer in canonical unsigned LEB128 format.
pub fn encode_u32_leb128(mut value: u32, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

/// Encodes a signed 32-bit integer in canonical signed LEB128 format.
pub fn encode_i32_leb128(mut value: i32, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        let done = (value == 0 && (byte & 0x40) == 0) || (value == -1 && (byte & 0x40) != 0);
        if done {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

/// Encodes a signed 64-bit integer in canonical signed LEB128 format.
pub fn encode_i64_leb128(mut value: i64, out: &mut Vec<u8>) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        let done = (value == 0 && (byte & 0x40) == 0) || (value == -1 && (byte & 0x40) != 0);
        if done {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ValType {
    I32 = 0x7F,
    I64 = 0x7E,
    F32 = 0x7D,
    F64 = 0x7C,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FuncSig {
    params: Vec<ValType>,
    results: Vec<ValType>,
}

const WASM_MAGIC_HEADER: [u8; 8] = [0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
const SEC_TYPE: u8 = 0x01;
const SEC_FUNCTION: u8 = 0x03;
const SEC_MEMORY: u8 = 0x05;
const SEC_EXPORT: u8 = 0x07;
const SEC_CODE: u8 = 0x0A;

const BLOCK_VOID: u8 = 0x40;

const OP_UNREACHABLE: u8 = 0x00;
const OP_BLOCK: u8 = 0x02;
const OP_LOOP: u8 = 0x03;
const OP_IF: u8 = 0x04;
const OP_ELSE: u8 = 0x05;
const OP_END: u8 = 0x0B;
const OP_BR: u8 = 0x0C;
const OP_BR_TABLE: u8 = 0x0E;
const OP_RETURN: u8 = 0x0F;
const OP_CALL: u8 = 0x10;
const OP_LOCAL_GET: u8 = 0x20;
const OP_LOCAL_SET: u8 = 0x21;

const OP_I32_CONST: u8 = 0x41;
const OP_I64_CONST: u8 = 0x42;
const OP_F32_CONST: u8 = 0x43;
const OP_F64_CONST: u8 = 0x44;

const OP_I32_EQZ: u8 = 0x45;
const OP_I32_EQ: u8 = 0x46;
const OP_I32_NE: u8 = 0x47;
const OP_I32_LT_S: u8 = 0x48;
const OP_I32_LT_U: u8 = 0x49;
const OP_I32_GT_S: u8 = 0x4A;
const OP_I32_GT_U: u8 = 0x4B;
const OP_I32_LE_S: u8 = 0x4C;
const OP_I32_LE_U: u8 = 0x4D;
const OP_I32_GE_S: u8 = 0x4E;
const OP_I32_GE_U: u8 = 0x4F;

const OP_I64_EQ: u8 = 0x51;
const OP_I64_NE: u8 = 0x52;
const OP_I64_LT_S: u8 = 0x53;
const OP_I64_LT_U: u8 = 0x54;
const OP_I64_GT_S: u8 = 0x55;
const OP_I64_GT_U: u8 = 0x56;
const OP_I64_LE_S: u8 = 0x57;
const OP_I64_LE_U: u8 = 0x58;
const OP_I64_GE_S: u8 = 0x59;
const OP_I64_GE_U: u8 = 0x5A;

const OP_F32_EQ: u8 = 0x5B;
const OP_F32_NE: u8 = 0x5C;
const OP_F32_LT: u8 = 0x5D;
const OP_F32_GT: u8 = 0x5E;
const OP_F32_LE: u8 = 0x5F;
const OP_F32_GE: u8 = 0x60;

const OP_F64_EQ: u8 = 0x61;
const OP_F64_NE: u8 = 0x62;
const OP_F64_LT: u8 = 0x63;
const OP_F64_GT: u8 = 0x64;
const OP_F64_LE: u8 = 0x65;
const OP_F64_GE: u8 = 0x66;

const OP_I32_ADD: u8 = 0x6A;
const OP_I32_SUB: u8 = 0x6B;
const OP_I32_MUL: u8 = 0x6C;
const OP_I32_DIV_S: u8 = 0x6D;
const OP_I32_DIV_U: u8 = 0x6E;
const OP_I32_REM_S: u8 = 0x6F;
const OP_I32_REM_U: u8 = 0x70;
const OP_I32_AND: u8 = 0x71;
const OP_I32_OR: u8 = 0x72;
const OP_I32_XOR: u8 = 0x73;
const OP_I32_SHL: u8 = 0x74;
const OP_I32_SHR_S: u8 = 0x75;
const OP_I32_SHR_U: u8 = 0x76;

const OP_I64_ADD: u8 = 0x7C;
const OP_I64_SUB: u8 = 0x7D;
const OP_I64_MUL: u8 = 0x7E;
const OP_I64_DIV_S: u8 = 0x7F;
const OP_I64_DIV_U: u8 = 0x80;
const OP_I64_REM_S: u8 = 0x81;
const OP_I64_REM_U: u8 = 0x82;
const OP_I64_AND: u8 = 0x83;
const OP_I64_OR: u8 = 0x84;
const OP_I64_XOR: u8 = 0x85;
const OP_I64_SHL: u8 = 0x86;
const OP_I64_SHR_S: u8 = 0x87;
const OP_I64_SHR_U: u8 = 0x88;

const OP_F32_ABS: u8 = 0x8B;
const OP_F32_NEG: u8 = 0x8C;
const OP_F32_ADD: u8 = 0x92;
const OP_F32_SUB: u8 = 0x93;
const OP_F32_MUL: u8 = 0x94;
const OP_F32_DIV: u8 = 0x95;

const OP_F64_ABS: u8 = 0x99;
const OP_F64_NEG: u8 = 0x9A;
const OP_F64_ADD: u8 = 0xA0;
const OP_F64_SUB: u8 = 0xA1;
const OP_F64_MUL: u8 = 0xA2;
const OP_F64_DIV: u8 = 0xA3;

const OP_I32_WRAP_I64: u8 = 0xA7;
const OP_I32_TRUNC_F32_S: u8 = 0xA8;
const OP_I32_TRUNC_F32_U: u8 = 0xA9;
const OP_I32_TRUNC_F64_S: u8 = 0xAA;
const OP_I32_TRUNC_F64_U: u8 = 0xAB;
const OP_I64_EXTEND_I32_S: u8 = 0xAC;
const OP_I64_EXTEND_I32_U: u8 = 0xAD;
const OP_I64_TRUNC_F32_S: u8 = 0xAE;
const OP_I64_TRUNC_F32_U: u8 = 0xAF;
const OP_I64_TRUNC_F64_S: u8 = 0xB0;
const OP_I64_TRUNC_F64_U: u8 = 0xB1;
const OP_F32_CONVERT_I32_S: u8 = 0xB2;
const OP_F32_CONVERT_I32_U: u8 = 0xB3;
const OP_F32_CONVERT_I64_S: u8 = 0xB4;
const OP_F32_CONVERT_I64_U: u8 = 0xB5;
const OP_F32_DEMOTE_F64: u8 = 0xB6;
const OP_F64_CONVERT_I32_S: u8 = 0xB7;
const OP_F64_CONVERT_I32_U: u8 = 0xB8;
const OP_F64_CONVERT_I64_S: u8 = 0xB9;
const OP_F64_CONVERT_I64_U: u8 = 0xBA;
const OP_F64_PROMOTE_F32: u8 = 0xBB;

/// Emits a valid WebAssembly 1.0 binary module from a lowered [`MirProgram`].
pub fn emit_wasm_module(mir: &MirProgram) -> Result<Vec<u8>, WasmError> {
    let emitted_ids = select_emitted_fns(mir);
    let mut fn_index_map = HashMap::with_capacity(emitted_ids.len());
    for (wasm_idx, mir_id) in emitted_ids.iter().enumerate() {
        fn_index_map.insert(*mir_id, wasm_idx as u32);
    }

    let mut type_table: Vec<FuncSig> = Vec::new();
    let mut type_index_map: HashMap<FuncSig, u32> = HashMap::new();
    let mut fn_type_indices: Vec<u32> = Vec::with_capacity(emitted_ids.len());
    let mut code_bodies: Vec<Vec<u8>> = Vec::with_capacity(emitted_ids.len());

    for mir_id in &emitted_ids {
        let func = mir
            .get_fn(*mir_id)
            .ok_or_else(|| WasmError::new(format!("missing MIR function {mir_id}")))?;
        let sig = fn_sig(func)?;
        let type_idx = if let Some(&idx) = type_index_map.get(&sig) {
            idx
        } else {
            let idx = type_table.len() as u32;
            type_table.push(sig.clone());
            type_index_map.insert(sig, idx);
            idx
        };
        fn_type_indices.push(type_idx);
        let body = compile_function(mir, func, &fn_index_map)?;
        code_bodies.push(body);
    }

    let mut out = Vec::with_capacity(256);
    out.extend_from_slice(&WASM_MAGIC_HEADER);

    write_type_section(&type_table, &mut out);
    write_function_section(&fn_type_indices, &mut out);
    write_memory_section(&mut out);
    write_export_section(mir, &emitted_ids, &fn_index_map, &mut out);
    write_code_section(&code_bodies, &mut out);

    Ok(out)
}

fn is_ignored_stub(func: &MirFn) -> bool {
    func.is_test
        || func.is_verify
        || func.is_closure
        || func.module_id == "<prelude>"
        || func.module_id.starts_with("<prelude>::")
        || func.name.contains("::require#")
        || func.name.contains("::ensure#")
        || func.name.contains("::onfail#")
        || func.name.contains("::invariant#")
        || func.name.starts_with("__const_")
        || func.name.starts_with("__static_")
}

fn select_emitted_fns(mir: &MirProgram) -> Vec<MirFnId> {
    let mut roots: Vec<MirFnId> = mir
        .fns
        .iter()
        .filter(|f| {
            !is_ignored_stub(f)
                && f.owner.is_none()
                && (f.is_pub || f.export_abi.is_some() || f.name == "main")
        })
        .map(|f| f.id)
        .collect();

    if roots.is_empty() {
        roots = mir
            .fns
            .iter()
            .filter(|f| !is_ignored_stub(f))
            .map(|f| f.id)
            .collect();
    }

    let mut selected = BTreeSet::new();
    let mut queue = VecDeque::new();
    for id in roots {
        if selected.insert(id) {
            queue.push_back(id);
        }
    }

    while let Some(id) = queue.pop_front() {
        let Some(func) = mir.get_fn(id) else {
            continue;
        };
        for clause in &func.requires {
            if let Some(eval_fn) = mir.get_fn(clause.eval_fn) {
                if eval_fn.params.len() == func.params.len()
                    && fn_sig(eval_fn).is_ok()
                    && selected.insert(clause.eval_fn)
                {
                    queue.push_back(clause.eval_fn);
                }
            }
        }
        for bb in &func.blocks {
            for stmt in &bb.stmts {
                if let MirStmt::Assign(_, Rvalue::ReadConst(name)) = stmt {
                    if let Some(&init_id) = mir.consts.get(name) {
                        if selected.insert(init_id) {
                            queue.push_back(init_id);
                        }
                    }
                }
            }
            if let Terminator::Call {
                callee: MirCallee::Fn(callee_id),
                ..
            } = &bb.terminator
            {
                if selected.insert(*callee_id) {
                    queue.push_back(*callee_id);
                }
            }
        }
    }

    selected.into_iter().collect()
}

fn ty_to_valtype(ty: &Ty) -> Result<Option<ValType>, WasmError> {
    match ty {
        Ty::Prim(prim) => prim_to_valtype(*prim),
        Ty::IntVar => Ok(Some(ValType::I64)),
        Ty::FloatVar => Ok(Some(ValType::F64)),
        other => Err(WasmError::new(format!(
            "unsupported type `{}` in WebAssembly backend",
            other.display()
        ))),
    }
}

fn prim_to_valtype(prim: PrimTy) -> Result<Option<ValType>, WasmError> {
    match prim {
        PrimTy::I8
        | PrimTy::I16
        | PrimTy::I32
        | PrimTy::U8
        | PrimTy::U16
        | PrimTy::U32
        | PrimTy::Bool
        | PrimTy::Char => Ok(Some(ValType::I32)),
        PrimTy::I64 | PrimTy::U64 | PrimTy::Isize | PrimTy::Usize => Ok(Some(ValType::I64)),
        PrimTy::F32 => Ok(Some(ValType::F32)),
        PrimTy::F64 => Ok(Some(ValType::F64)),
        PrimTy::Unit | PrimTy::Never => Ok(None),
        PrimTy::StaticStr | PrimTy::Str | PrimTy::String => Err(WasmError::new(format!(
            "unsupported string type `{}` in WebAssembly backend",
            prim.name()
        ))),
    }
}

fn is_signed_prim(prim: PrimTy) -> bool {
    matches!(
        prim,
        PrimTy::I8 | PrimTy::I16 | PrimTy::I32 | PrimTy::I64 | PrimTy::Isize
    )
}

fn fn_sig(func: &MirFn) -> Result<FuncSig, WasmError> {
    if func.is_fallible {
        return Err(WasmError::new(format!(
            "fallible function `{}` is not supported in WebAssembly backend",
            func.name
        )));
    }
    let mut params = Vec::with_capacity(func.params.len());
    for param in &func.params {
        if let Some(vt) = ty_to_valtype(&param.ty)? {
            params.push(vt);
        }
    }
    let results = match ty_to_valtype(&func.ret_ty)? {
        Some(vt) => vec![vt],
        None => Vec::new(),
    };
    Ok(FuncSig { params, results })
}

fn write_section(section_id: u8, payload: &[u8], out: &mut Vec<u8>) {
    out.push(section_id);
    encode_u32_leb128(payload.len() as u32, out);
    out.extend_from_slice(payload);
}

fn write_type_section(types: &[FuncSig], out: &mut Vec<u8>) {
    let mut payload = Vec::new();
    encode_u32_leb128(types.len() as u32, &mut payload);
    for sig in types {
        payload.push(0x60);
        encode_u32_leb128(sig.params.len() as u32, &mut payload);
        for vt in &sig.params {
            payload.push(*vt as u8);
        }
        encode_u32_leb128(sig.results.len() as u32, &mut payload);
        for vt in &sig.results {
            payload.push(*vt as u8);
        }
    }
    write_section(SEC_TYPE, &payload, out);
}

fn write_function_section(fn_type_indices: &[u32], out: &mut Vec<u8>) {
    let mut payload = Vec::new();
    encode_u32_leb128(fn_type_indices.len() as u32, &mut payload);
    for &idx in fn_type_indices {
        encode_u32_leb128(idx, &mut payload);
    }
    write_section(SEC_FUNCTION, &payload, out);
}

fn write_memory_section(out: &mut Vec<u8>) {
    // 1 linear memory with minimum 1 page (64 KiB) and no declared maximum.
    let payload = [0x01, 0x00, 0x01];
    write_section(SEC_MEMORY, &payload, out);
}

fn clean_export_name(func: &MirFn) -> String {
    let base = func
        .name
        .rsplit_once("::")
        .map_or(func.name.as_str(), |(_, tail)| tail);
    match &func.owner {
        Some(owner) => format!("{owner}_{base}"),
        None => base.to_string(),
    }
}

fn write_export_section(
    mir: &MirProgram,
    emitted_ids: &[MirFnId],
    fn_index_map: &HashMap<MirFnId, u32>,
    out: &mut Vec<u8>,
) {
    let mut exports: Vec<(String, u8, u32)> = vec![("memory".to_string(), 0x02, 0)];
    let mut seen_names = HashSet::new();
    seen_names.insert("memory".to_string());

    for mir_id in emitted_ids {
        let Some(func) = mir.get_fn(*mir_id) else {
            continue;
        };
        if is_ignored_stub(func) {
            continue;
        }
        if func.is_pub || func.export_abi.is_some() {
            let name = clean_export_name(func);
            if seen_names.insert(name.clone()) {
                exports.push((name, 0x00, fn_index_map[mir_id]));
            }
        }
    }

    let mut payload = Vec::new();
    encode_u32_leb128(exports.len() as u32, &mut payload);
    for (name, desc, idx) in exports {
        encode_u32_leb128(name.len() as u32, &mut payload);
        payload.extend_from_slice(name.as_bytes());
        payload.push(desc);
        encode_u32_leb128(idx, &mut payload);
    }
    write_section(SEC_EXPORT, &payload, out);
}

fn write_code_section(bodies: &[Vec<u8>], out: &mut Vec<u8>) {
    let mut payload = Vec::new();
    encode_u32_leb128(bodies.len() as u32, &mut payload);
    for body in bodies {
        encode_u32_leb128(body.len() as u32, &mut payload);
        payload.extend_from_slice(body);
    }
    write_section(SEC_CODE, &payload, out);
}

struct LocalLayout {
    mir_to_wasm: Vec<Option<u32>>,
    non_param_types: Vec<ValType>,
    pc_local: u32,
}

fn build_local_layout(func: &MirFn) -> Result<LocalLayout, WasmError> {
    let mut mir_to_wasm = vec![None; func.locals.len()];
    let mut param_locals = HashSet::new();
    let mut next_idx = 0u32;

    for param in &func.params {
        param_locals.insert(param.local.0);
        if ty_to_valtype(&param.ty)?.is_some() {
            mir_to_wasm[param.local.0] = Some(next_idx);
            next_idx += 1;
        }
    }

    let mut non_param_types = Vec::new();
    for local in &func.locals {
        if param_locals.contains(&local.id.0) {
            continue;
        }
        if let Some(vt) = ty_to_valtype(&local.ty)? {
            mir_to_wasm[local.id.0] = Some(next_idx);
            non_param_types.push(vt);
            next_idx += 1;
        }
    }

    let pc_local = next_idx;
    non_param_types.push(ValType::I32);

    Ok(LocalLayout {
        mir_to_wasm,
        non_param_types,
        pc_local,
    })
}

fn encode_local_decls(local_types: &[ValType], out: &mut Vec<u8>) {
    let mut groups: Vec<(u32, ValType)> = Vec::new();
    for &vt in local_types {
        if let Some((count, last_vt)) = groups.last_mut() {
            if *last_vt == vt {
                *count += 1;
                continue;
            }
        }
        groups.push((1, vt));
    }
    encode_u32_leb128(groups.len() as u32, out);
    for (count, vt) in groups {
        encode_u32_leb128(count, out);
        out.push(vt as u8);
    }
}

struct FnCompiler<'a> {
    mir: &'a MirProgram,
    func: &'a MirFn,
    fn_index_map: &'a HashMap<MirFnId, u32>,
    locals: LocalLayout,
    ret_valtype: Option<ValType>,
    code: Vec<u8>,
}

fn compile_function(
    mir: &MirProgram,
    func: &MirFn,
    fn_index_map: &HashMap<MirFnId, u32>,
) -> Result<Vec<u8>, WasmError> {
    let locals = build_local_layout(func)?;
    let ret_valtype = ty_to_valtype(&func.ret_ty)?;
    let mut compiler = FnCompiler {
        mir,
        func,
        fn_index_map,
        locals,
        ret_valtype,
        code: Vec::new(),
    };
    compiler.emit_body()?;

    let mut body = Vec::new();
    encode_local_decls(&compiler.locals.non_param_types, &mut body);
    body.extend_from_slice(&compiler.code);
    body.push(OP_END);
    Ok(body)
}

impl<'a> FnCompiler<'a> {
    fn emit_body(&mut self) -> Result<(), WasmError> {
        self.emit_requires_prologue()?;

        let num_blocks = self.func.blocks.len();
        if num_blocks == 0 {
            self.code.push(OP_UNREACHABLE);
            return Ok(());
        }

        // Structured CFG state-machine loop:
        // block $exit {
        //   loop $dispatch {
        //     block $bb_{N-1} { ... block $bb_0 {
        //       local.get $__pc; br_table 0 1 ... (N-1) $exit
        //     } <bb_0> } ... <bb_{N-1}> }
        //     unreachable
        //   }
        // }
        // unreachable
        self.code.push(OP_BLOCK);
        self.code.push(BLOCK_VOID);
        self.code.push(OP_LOOP);
        self.code.push(BLOCK_VOID);

        for _ in 0..num_blocks {
            self.code.push(OP_BLOCK);
            self.code.push(BLOCK_VOID);
        }

        self.code.push(OP_LOCAL_GET);
        encode_u32_leb128(self.locals.pc_local, &mut self.code);
        self.code.push(OP_BR_TABLE);
        encode_u32_leb128(num_blocks as u32, &mut self.code);
        for target in 0..num_blocks {
            encode_u32_leb128(target as u32, &mut self.code);
        }
        // Default branch targets $exit (outermost block: N blocks + $dispatch = N + 1).
        encode_u32_leb128((num_blocks + 1) as u32, &mut self.code);

        for (block_idx, bb) in self.func.blocks.iter().enumerate() {
            self.code.push(OP_END);
            let dispatch_depth = (num_blocks - 1 - block_idx) as u32;
            self.emit_basic_block(bb, dispatch_depth)?;
        }

        // Closes $dispatch loop and $exit block.
        self.code.push(OP_UNREACHABLE);
        self.code.push(OP_END);
        self.code.push(OP_END);
        self.code.push(OP_UNREACHABLE);
        Ok(())
    }

    fn emit_requires_prologue(&mut self) -> Result<(), WasmError> {
        for clause in &self.func.requires {
            let Some(&wasm_idx) = self.fn_index_map.get(&clause.eval_fn) else {
                continue;
            };
            let Some(eval_fn) = self.mir.get_fn(clause.eval_fn) else {
                continue;
            };
            if eval_fn.params.len() != self.func.params.len() {
                continue;
            }
            for param in &self.func.params {
                if let Some(wasm_local) = self.locals.mir_to_wasm[param.local.0] {
                    self.code.push(OP_LOCAL_GET);
                    encode_u32_leb128(wasm_local, &mut self.code);
                }
            }
            self.code.push(OP_CALL);
            encode_u32_leb128(wasm_idx, &mut self.code);
            self.code.push(OP_I32_EQZ);
            self.code.push(OP_IF);
            self.code.push(BLOCK_VOID);
            self.code.push(OP_UNREACHABLE);
            self.code.push(OP_END);
        }
        Ok(())
    }

    fn emit_basic_block(&mut self, bb: &BasicBlock, dispatch_depth: u32) -> Result<(), WasmError> {
        for stmt in &bb.stmts {
            self.emit_stmt(stmt)?;
        }
        self.emit_terminator(&bb.terminator, dispatch_depth)
    }

    fn emit_stmt(&mut self, stmt: &MirStmt) -> Result<(), WasmError> {
        match stmt {
            MirStmt::Nop => Ok(()),
            MirStmt::ContractCheck { cond, .. } => {
                self.emit_operand(cond)?;
                self.code.push(OP_I32_EQZ);
                self.code.push(OP_IF);
                self.code.push(BLOCK_VOID);
                self.code.push(OP_UNREACHABLE);
                self.code.push(OP_END);
                Ok(())
            }
            MirStmt::Assign(place, rvalue) => {
                if !place.projections.is_empty() {
                    return Err(WasmError::new(format!(
                        "projected place assignment `{place}` is not supported in WebAssembly backend"
                    )));
                }
                let dst_ty = self.local_ty(place.local.0)?.clone();
                if ty_to_valtype(&dst_ty)?.is_none() {
                    // Unit/Never assignment requires no value on the Wasm stack.
                    match rvalue {
                        Rvalue::Use(Operand::Const(MirConst::Unit)) => return Ok(()),
                        Rvalue::Use(op) if ty_to_valtype(&self.operand_ty(op)?)?.is_none() => {
                            return Ok(());
                        }
                        _ => {
                            return Err(WasmError::new(format!(
                                "unsupported unit assignment `{rvalue}` in WebAssembly backend"
                            )));
                        }
                    }
                }
                self.emit_rvalue(rvalue, &dst_ty)?;
                let dst_local = self.wasm_local_idx(place.local.0)?;
                self.code.push(OP_LOCAL_SET);
                encode_u32_leb128(dst_local, &mut self.code);
                Ok(())
            }
            other => Err(WasmError::new(format!(
                "unsupported MIR statement `{other}` in WebAssembly backend"
            ))),
        }
    }

    fn emit_terminator(&mut self, term: &Terminator, dispatch_depth: u32) -> Result<(), WasmError> {
        match term {
            Terminator::Goto(bb) => {
                self.emit_dispatch_jump(bb.0, dispatch_depth)?;
                Ok(())
            }
            Terminator::Branch {
                cond,
                then_bb,
                else_bb,
            } => {
                self.emit_operand(cond)?;
                self.code.push(OP_IF);
                self.code.push(BLOCK_VOID);
                self.emit_set_pc(then_bb.0)?;
                self.code.push(OP_ELSE);
                self.emit_set_pc(else_bb.0)?;
                self.code.push(OP_END);
                self.code.push(OP_BR);
                encode_u32_leb128(dispatch_depth, &mut self.code);
                Ok(())
            }
            Terminator::Return(op) => {
                if self.ret_valtype.is_some() {
                    self.emit_operand(op)?;
                }
                self.code.push(OP_RETURN);
                Ok(())
            }
            Terminator::Trap { .. } | Terminator::Unreachable => {
                self.code.push(OP_UNREACHABLE);
                Ok(())
            }
            Terminator::Call {
                callee,
                args,
                dst,
                next_bb,
                unwind_fail_bb,
                ..
            } => {
                if unwind_fail_bb.is_some() {
                    return Err(WasmError::new(
                        "fallible error unwinding in calls is not supported in WebAssembly backend",
                    ));
                }
                if !dst.projections.is_empty() {
                    return Err(WasmError::new(format!(
                        "projected call destination `{dst}` is not supported in WebAssembly backend"
                    )));
                }
                for arg in args {
                    if arg.inout_place.is_some() {
                        return Err(WasmError::new(
                            "inout call arguments are not supported in WebAssembly backend",
                        ));
                    }
                }

                match callee {
                    MirCallee::Fn(callee_id) => {
                        let &wasm_fn_idx = self.fn_index_map.get(callee_id).ok_or_else(|| {
                            WasmError::new(format!(
                                "call to unemitted function {callee_id} in `{}`",
                                self.func.name
                            ))
                        })?;
                        let callee_fn = self
                            .mir
                            .get_fn(*callee_id)
                            .ok_or_else(|| WasmError::new(format!("missing callee {callee_id}")))?;
                        for arg in args {
                            let arg_ty = self.operand_ty(&arg.operand)?;
                            if ty_to_valtype(&arg_ty)?.is_some() {
                                self.emit_operand(&arg.operand)?;
                            }
                        }
                        self.code.push(OP_CALL);
                        encode_u32_leb128(wasm_fn_idx, &mut self.code);
                        if ty_to_valtype(&callee_fn.ret_ty)?.is_some() {
                            let dst_ty = self.local_ty(dst.local.0)?.clone();
                            if ty_to_valtype(&dst_ty)?.is_some() {
                                let dst_local = self.wasm_local_idx(dst.local.0)?;
                                self.code.push(OP_LOCAL_SET);
                                encode_u32_leb128(dst_local, &mut self.code);
                            } else {
                                // Drop unused return value if destination is Unit/Never.
                                self.code.push(0x1A);
                            }
                        }
                    }
                    MirCallee::Builtin { target, method } => {
                        let dst_ty = self.local_ty(dst.local.0)?.clone();
                        self.emit_builtin_call(target, method, args, dst, &dst_ty)?;
                    }
                    other => {
                        return Err(WasmError::new(format!(
                            "unsupported call target `{other}` in WebAssembly backend"
                        )));
                    }
                }

                self.emit_dispatch_jump(next_bb.0, dispatch_depth)?;
                Ok(())
            }
            Terminator::Fail(_) => Err(WasmError::new(
                "fallible `fail` terminator is not supported in WebAssembly backend",
            )),
        }
    }

    fn emit_set_pc(&mut self, bb_idx: usize) -> Result<(), WasmError> {
        let idx = i32::try_from(bb_idx)
            .map_err(|_| WasmError::new("basic block index exceeds i32 range"))?;
        self.code.push(OP_I32_CONST);
        encode_i32_leb128(idx, &mut self.code);
        self.code.push(OP_LOCAL_SET);
        encode_u32_leb128(self.locals.pc_local, &mut self.code);
        Ok(())
    }

    fn emit_dispatch_jump(&mut self, bb_idx: usize, dispatch_depth: u32) -> Result<(), WasmError> {
        self.emit_set_pc(bb_idx)?;
        self.code.push(OP_BR);
        encode_u32_leb128(dispatch_depth, &mut self.code);
        Ok(())
    }

    fn emit_builtin_call(
        &mut self,
        target: &str,
        method: &str,
        args: &[faro_mir::MirArg],
        dst: &Place,
        dst_ty: &Ty,
    ) -> Result<(), WasmError> {
        if target.is_empty() && method == "assert" {
            let cond = &args
                .first()
                .ok_or_else(|| WasmError::new("assert() missing condition"))?
                .operand;
            self.emit_operand(cond)?;
            self.code.push(OP_I32_EQZ);
            self.code.push(OP_IF);
            self.code.push(BLOCK_VOID);
            self.code.push(OP_UNREACHABLE);
            self.code.push(OP_END);
            return Ok(());
        }

        if let Some(dst_prim) = PrimTy::from_name(target) {
            if let Some(src_name) = method.strip_prefix("from_") {
                let src_prim = PrimTy::from_name(src_name).ok_or_else(|| {
                    WasmError::new(format!(
                        "unsupported conversion `{target}.{method}` in WebAssembly backend"
                    ))
                })?;
                let arg = &args
                    .first()
                    .ok_or_else(|| WasmError::new(format!("{target}.{method} missing argument")))?
                    .operand;
                self.emit_operand(arg)?;
                self.emit_prim_cast(src_prim, dst_prim)?;
                if ty_to_valtype(dst_ty)?.is_some() {
                    let dst_local = self.wasm_local_idx(dst.local.0)?;
                    self.code.push(OP_LOCAL_SET);
                    encode_u32_leb128(dst_local, &mut self.code);
                }
                return Ok(());
            }

            let bin_op = match method {
                "wrapping_add" => Some(BinaryOp::Add),
                "wrapping_sub" => Some(BinaryOp::Sub),
                "wrapping_mul" => Some(BinaryOp::Mul),
                _ => None,
            };
            if let Some(op) = bin_op {
                let lhs = &args
                    .first()
                    .ok_or_else(|| WasmError::new(format!("{target}.{method} missing lhs")))?
                    .operand;
                let rhs = &args
                    .get(1)
                    .ok_or_else(|| WasmError::new(format!("{target}.{method} missing rhs")))?
                    .operand;
                self.emit_operand(lhs)?;
                self.emit_operand(rhs)?;
                self.emit_binary_prim(op, dst_prim)?;
                if ty_to_valtype(dst_ty)?.is_some() {
                    let dst_local = self.wasm_local_idx(dst.local.0)?;
                    self.code.push(OP_LOCAL_SET);
                    encode_u32_leb128(dst_local, &mut self.code);
                }
                return Ok(());
            }

            if method == "abs" && matches!(dst_prim, PrimTy::F32 | PrimTy::F64) {
                let arg = &args
                    .first()
                    .ok_or_else(|| WasmError::new(format!("{target}.abs missing argument")))?
                    .operand;
                self.emit_operand(arg)?;
                self.code.push(match dst_prim {
                    PrimTy::F32 => OP_F32_ABS,
                    PrimTy::F64 => OP_F64_ABS,
                    _ => unreachable!(),
                });
                if ty_to_valtype(dst_ty)?.is_some() {
                    let dst_local = self.wasm_local_idx(dst.local.0)?;
                    self.code.push(OP_LOCAL_SET);
                    encode_u32_leb128(dst_local, &mut self.code);
                }
                return Ok(());
            }
        }

        Err(WasmError::new(format!(
            "unsupported builtin `{target}.{method}` in WebAssembly backend"
        )))
    }

    fn emit_rvalue(&mut self, rvalue: &Rvalue, dst_ty: &Ty) -> Result<(), WasmError> {
        match rvalue {
            Rvalue::Use(op) => self.emit_operand(op),
            Rvalue::Unary(op, operand) => {
                let op_ty = self.resolve_concrete_prim(&self.operand_ty(operand)?, dst_ty)?;
                self.emit_unary(*op, operand, op_ty)
            }
            Rvalue::Binary(op, lhs, rhs) => {
                let lhs_ty = self.operand_ty(lhs)?;
                let rhs_ty = self.operand_ty(rhs)?;
                let elem_prim = self.resolve_binary_prim(&lhs_ty, &rhs_ty, dst_ty)?;
                self.emit_operand(lhs)?;
                self.emit_operand(rhs)?;
                self.emit_binary_prim(*op, elem_prim)
            }
            Rvalue::ReadConst(name) => {
                let &init_id = self.mir.consts.get(name).ok_or_else(|| {
                    WasmError::new(format!("unknown constant `{name}` in WebAssembly backend"))
                })?;
                let &wasm_idx = self.fn_index_map.get(&init_id).ok_or_else(|| {
                    WasmError::new(format!(
                        "constant initializer `{name}` ({init_id}) not emitted"
                    ))
                })?;
                self.code.push(OP_CALL);
                encode_u32_leb128(wasm_idx, &mut self.code);
                Ok(())
            }
            other => Err(WasmError::new(format!(
                "unsupported rvalue `{other}` in WebAssembly backend"
            ))),
        }
    }

    fn emit_unary(
        &mut self,
        op: UnaryOp,
        operand: &Operand,
        prim: PrimTy,
    ) -> Result<(), WasmError> {
        match op {
            UnaryOp::Neg => match prim_to_valtype(prim)? {
                Some(ValType::I32) => {
                    self.code.push(OP_I32_CONST);
                    encode_i32_leb128(0, &mut self.code);
                    self.emit_operand(operand)?;
                    self.code.push(OP_I32_SUB);
                    self.emit_narrow_normalize(prim);
                    Ok(())
                }
                Some(ValType::I64) => {
                    self.code.push(OP_I64_CONST);
                    encode_i64_leb128(0, &mut self.code);
                    self.emit_operand(operand)?;
                    self.code.push(OP_I64_SUB);
                    Ok(())
                }
                Some(ValType::F32) => {
                    self.emit_operand(operand)?;
                    self.code.push(OP_F32_NEG);
                    Ok(())
                }
                Some(ValType::F64) => {
                    self.emit_operand(operand)?;
                    self.code.push(OP_F64_NEG);
                    Ok(())
                }
                None => Err(WasmError::new("cannot negate unit value")),
            },
            UnaryOp::Not => {
                if prim == PrimTy::Bool {
                    self.emit_operand(operand)?;
                    self.code.push(OP_I32_EQZ);
                    return Ok(());
                }
                match prim_to_valtype(prim)? {
                    Some(ValType::I32) => {
                        self.emit_operand(operand)?;
                        self.code.push(OP_I32_CONST);
                        encode_i32_leb128(-1, &mut self.code);
                        self.code.push(OP_I32_XOR);
                        self.emit_narrow_normalize(prim);
                        Ok(())
                    }
                    Some(ValType::I64) => {
                        self.emit_operand(operand)?;
                        self.code.push(OP_I64_CONST);
                        encode_i64_leb128(-1, &mut self.code);
                        self.code.push(OP_I64_XOR);
                        Ok(())
                    }
                    _ => Err(WasmError::new(format!(
                        "unsupported unary `!` on `{}` in WebAssembly backend",
                        prim.name()
                    ))),
                }
            }
        }
    }

    fn emit_binary_prim(&mut self, op: BinaryOp, prim: PrimTy) -> Result<(), WasmError> {
        let vt = prim_to_valtype(prim)?.ok_or_else(|| {
            WasmError::new(format!(
                "unsupported binary operator on `{}` in WebAssembly backend",
                prim.name()
            ))
        })?;
        let signed = is_signed_prim(prim);

        match (op, vt) {
            (BinaryOp::Add, ValType::I32) => {
                self.code.push(OP_I32_ADD);
                self.emit_narrow_normalize(prim);
            }
            (BinaryOp::Sub, ValType::I32) => {
                self.code.push(OP_I32_SUB);
                self.emit_narrow_normalize(prim);
            }
            (BinaryOp::Mul, ValType::I32) => {
                self.code.push(OP_I32_MUL);
                self.emit_narrow_normalize(prim);
            }
            (BinaryOp::Div, ValType::I32) => {
                self.code
                    .push(if signed { OP_I32_DIV_S } else { OP_I32_DIV_U });
                self.emit_narrow_normalize(prim);
            }
            (BinaryOp::Rem, ValType::I32) => {
                self.code
                    .push(if signed { OP_I32_REM_S } else { OP_I32_REM_U });
            }
            (BinaryOp::BitAnd | BinaryOp::And, ValType::I32) => self.code.push(OP_I32_AND),
            (BinaryOp::BitOr | BinaryOp::Or, ValType::I32) => self.code.push(OP_I32_OR),
            (BinaryOp::BitXor, ValType::I32) => {
                self.code.push(OP_I32_XOR);
                self.emit_narrow_normalize(prim);
            }
            (BinaryOp::Shl, ValType::I32) => {
                self.code.push(OP_I32_SHL);
                self.emit_narrow_normalize(prim);
            }
            (BinaryOp::Shr, ValType::I32) => {
                self.code
                    .push(if signed { OP_I32_SHR_S } else { OP_I32_SHR_U });
            }
            (BinaryOp::Eq, ValType::I32) => self.code.push(OP_I32_EQ),
            (BinaryOp::Ne, ValType::I32) => self.code.push(OP_I32_NE),
            (BinaryOp::Lt, ValType::I32) => {
                self.code
                    .push(if signed { OP_I32_LT_S } else { OP_I32_LT_U });
            }
            (BinaryOp::Le, ValType::I32) => {
                self.code
                    .push(if signed { OP_I32_LE_S } else { OP_I32_LE_U });
            }
            (BinaryOp::Gt, ValType::I32) => {
                self.code
                    .push(if signed { OP_I32_GT_S } else { OP_I32_GT_U });
            }
            (BinaryOp::Ge, ValType::I32) => {
                self.code
                    .push(if signed { OP_I32_GE_S } else { OP_I32_GE_U });
            }

            (BinaryOp::Add, ValType::I64) => self.code.push(OP_I64_ADD),
            (BinaryOp::Sub, ValType::I64) => self.code.push(OP_I64_SUB),
            (BinaryOp::Mul, ValType::I64) => self.code.push(OP_I64_MUL),
            (BinaryOp::Div, ValType::I64) => {
                self.code
                    .push(if signed { OP_I64_DIV_S } else { OP_I64_DIV_U });
            }
            (BinaryOp::Rem, ValType::I64) => {
                self.code
                    .push(if signed { OP_I64_REM_S } else { OP_I64_REM_U });
            }
            (BinaryOp::BitAnd, ValType::I64) => self.code.push(OP_I64_AND),
            (BinaryOp::BitOr, ValType::I64) => self.code.push(OP_I64_OR),
            (BinaryOp::BitXor, ValType::I64) => self.code.push(OP_I64_XOR),
            (BinaryOp::Shl, ValType::I64) => self.code.push(OP_I64_SHL),
            (BinaryOp::Shr, ValType::I64) => {
                self.code
                    .push(if signed { OP_I64_SHR_S } else { OP_I64_SHR_U });
            }
            (BinaryOp::Eq, ValType::I64) => self.code.push(OP_I64_EQ),
            (BinaryOp::Ne, ValType::I64) => self.code.push(OP_I64_NE),
            (BinaryOp::Lt, ValType::I64) => {
                self.code
                    .push(if signed { OP_I64_LT_S } else { OP_I64_LT_U });
            }
            (BinaryOp::Le, ValType::I64) => {
                self.code
                    .push(if signed { OP_I64_LE_S } else { OP_I64_LE_U });
            }
            (BinaryOp::Gt, ValType::I64) => {
                self.code
                    .push(if signed { OP_I64_GT_S } else { OP_I64_GT_U });
            }
            (BinaryOp::Ge, ValType::I64) => {
                self.code
                    .push(if signed { OP_I64_GE_S } else { OP_I64_GE_U });
            }

            (BinaryOp::Add, ValType::F32) => self.code.push(OP_F32_ADD),
            (BinaryOp::Sub, ValType::F32) => self.code.push(OP_F32_SUB),
            (BinaryOp::Mul, ValType::F32) => self.code.push(OP_F32_MUL),
            (BinaryOp::Div, ValType::F32) => self.code.push(OP_F32_DIV),
            (BinaryOp::Eq, ValType::F32) => self.code.push(OP_F32_EQ),
            (BinaryOp::Ne, ValType::F32) => self.code.push(OP_F32_NE),
            (BinaryOp::Lt, ValType::F32) => self.code.push(OP_F32_LT),
            (BinaryOp::Le, ValType::F32) => self.code.push(OP_F32_LE),
            (BinaryOp::Gt, ValType::F32) => self.code.push(OP_F32_GT),
            (BinaryOp::Ge, ValType::F32) => self.code.push(OP_F32_GE),

            (BinaryOp::Add, ValType::F64) => self.code.push(OP_F64_ADD),
            (BinaryOp::Sub, ValType::F64) => self.code.push(OP_F64_SUB),
            (BinaryOp::Mul, ValType::F64) => self.code.push(OP_F64_MUL),
            (BinaryOp::Div, ValType::F64) => self.code.push(OP_F64_DIV),
            (BinaryOp::Eq, ValType::F64) => self.code.push(OP_F64_EQ),
            (BinaryOp::Ne, ValType::F64) => self.code.push(OP_F64_NE),
            (BinaryOp::Lt, ValType::F64) => self.code.push(OP_F64_LT),
            (BinaryOp::Le, ValType::F64) => self.code.push(OP_F64_LE),
            (BinaryOp::Gt, ValType::F64) => self.code.push(OP_F64_GT),
            (BinaryOp::Ge, ValType::F64) => self.code.push(OP_F64_GE),

            _ => {
                return Err(WasmError::new(format!(
                    "unsupported binary op `{op:?}` on `{}` in WebAssembly backend",
                    prim.name()
                )));
            }
        }
        Ok(())
    }

    fn emit_narrow_normalize(&mut self, prim: PrimTy) {
        match prim {
            PrimTy::U8 => {
                self.code.push(OP_I32_CONST);
                encode_i32_leb128(0xff, &mut self.code);
                self.code.push(OP_I32_AND);
            }
            PrimTy::U16 => {
                self.code.push(OP_I32_CONST);
                encode_i32_leb128(0xffff, &mut self.code);
                self.code.push(OP_I32_AND);
            }
            PrimTy::I8 => {
                self.code.push(OP_I32_CONST);
                encode_i32_leb128(24, &mut self.code);
                self.code.push(OP_I32_SHL);
                self.code.push(OP_I32_CONST);
                encode_i32_leb128(24, &mut self.code);
                self.code.push(OP_I32_SHR_S);
            }
            PrimTy::I16 => {
                self.code.push(OP_I32_CONST);
                encode_i32_leb128(16, &mut self.code);
                self.code.push(OP_I32_SHL);
                self.code.push(OP_I32_CONST);
                encode_i32_leb128(16, &mut self.code);
                self.code.push(OP_I32_SHR_S);
            }
            _ => {}
        }
    }

    fn emit_prim_cast(&mut self, src: PrimTy, dst: PrimTy) -> Result<(), WasmError> {
        let src_vt = prim_to_valtype(src)?.ok_or_else(|| {
            WasmError::new(format!("cannot cast from `{}` in WebAssembly", src.name()))
        })?;
        let dst_vt = prim_to_valtype(dst)?.ok_or_else(|| {
            WasmError::new(format!("cannot cast to `{}` in WebAssembly", dst.name()))
        })?;
        let src_signed = is_signed_prim(src);
        let dst_signed = is_signed_prim(dst);

        match (src_vt, dst_vt) {
            (ValType::I32, ValType::I32) => {
                if dst == PrimTy::Bool {
                    self.code.push(OP_I32_CONST);
                    encode_i32_leb128(0, &mut self.code);
                    self.code.push(OP_I32_NE);
                } else {
                    self.emit_narrow_normalize(dst);
                }
            }
            (ValType::I64, ValType::I64)
            | (ValType::F32, ValType::F32)
            | (ValType::F64, ValType::F64) => {}
            (ValType::I32, ValType::I64) => {
                self.code.push(if src_signed {
                    OP_I64_EXTEND_I32_S
                } else {
                    OP_I64_EXTEND_I32_U
                });
            }
            (ValType::I64, ValType::I32) => {
                if dst == PrimTy::Bool {
                    self.code.push(0x50); // i64.eqz
                    self.code.push(OP_I32_EQZ);
                } else {
                    self.code.push(OP_I32_WRAP_I64);
                    self.emit_narrow_normalize(dst);
                }
            }
            (ValType::I32, ValType::F32) => {
                self.code.push(if src_signed {
                    OP_F32_CONVERT_I32_S
                } else {
                    OP_F32_CONVERT_I32_U
                });
            }
            (ValType::I32, ValType::F64) => {
                self.code.push(if src_signed {
                    OP_F64_CONVERT_I32_S
                } else {
                    OP_F64_CONVERT_I32_U
                });
            }
            (ValType::I64, ValType::F32) => {
                self.code.push(if src_signed {
                    OP_F32_CONVERT_I64_S
                } else {
                    OP_F32_CONVERT_I64_U
                });
            }
            (ValType::I64, ValType::F64) => {
                self.code.push(if src_signed {
                    OP_F64_CONVERT_I64_S
                } else {
                    OP_F64_CONVERT_I64_U
                });
            }
            (ValType::F32, ValType::I32) => {
                self.code.push(if dst_signed {
                    OP_I32_TRUNC_F32_S
                } else {
                    OP_I32_TRUNC_F32_U
                });
                self.emit_narrow_normalize(dst);
            }
            (ValType::F64, ValType::I32) => {
                self.code.push(if dst_signed {
                    OP_I32_TRUNC_F64_S
                } else {
                    OP_I32_TRUNC_F64_U
                });
                self.emit_narrow_normalize(dst);
            }
            (ValType::F32, ValType::I64) => {
                self.code.push(if dst_signed {
                    OP_I64_TRUNC_F32_S
                } else {
                    OP_I64_TRUNC_F32_U
                });
            }
            (ValType::F64, ValType::I64) => {
                self.code.push(if dst_signed {
                    OP_I64_TRUNC_F64_S
                } else {
                    OP_I64_TRUNC_F64_U
                });
            }
            (ValType::F32, ValType::F64) => self.code.push(OP_F64_PROMOTE_F32),
            (ValType::F64, ValType::F32) => self.code.push(OP_F32_DEMOTE_F64),
        }
        Ok(())
    }

    fn emit_operand(&mut self, op: &Operand) -> Result<(), WasmError> {
        match op {
            Operand::Copy(place) | Operand::Move(place) => {
                if !place.projections.is_empty() {
                    return Err(WasmError::new(format!(
                        "projected place `{place}` is not supported in WebAssembly backend"
                    )));
                }
                let local_idx = self.wasm_local_idx(place.local.0)?;
                self.code.push(OP_LOCAL_GET);
                encode_u32_leb128(local_idx, &mut self.code);
                Ok(())
            }
            Operand::Const(c) => self.emit_const(c),
        }
    }

    fn emit_const(&mut self, c: &MirConst) -> Result<(), WasmError> {
        match c {
            MirConst::Unit => Ok(()),
            MirConst::Bool(b) => {
                self.code.push(OP_I32_CONST);
                encode_i32_leb128(i32::from(*b), &mut self.code);
                Ok(())
            }
            MirConst::Char(ch) => {
                self.code.push(OP_I32_CONST);
                encode_i32_leb128((*ch as u32) as i32, &mut self.code);
                Ok(())
            }
            MirConst::Int(v, ty) => {
                let prim = match ty {
                    Ty::Prim(p) => *p,
                    Ty::IntVar => PrimTy::I64,
                    other => {
                        return Err(WasmError::new(format!(
                            "unsupported integer constant type `{}` in WebAssembly backend",
                            other.display()
                        )));
                    }
                };
                match prim {
                    PrimTy::I8 => {
                        self.code.push(OP_I32_CONST);
                        encode_i32_leb128((*v as i8) as i32, &mut self.code);
                    }
                    PrimTy::I16 => {
                        self.code.push(OP_I32_CONST);
                        encode_i32_leb128((*v as i16) as i32, &mut self.code);
                    }
                    PrimTy::I32 => {
                        self.code.push(OP_I32_CONST);
                        encode_i32_leb128(*v as i32, &mut self.code);
                    }
                    PrimTy::U8 => {
                        self.code.push(OP_I32_CONST);
                        encode_i32_leb128((*v as u8) as i32, &mut self.code);
                    }
                    PrimTy::U16 => {
                        self.code.push(OP_I32_CONST);
                        encode_i32_leb128((*v as u16) as i32, &mut self.code);
                    }
                    PrimTy::U32 | PrimTy::Char => {
                        self.code.push(OP_I32_CONST);
                        encode_i32_leb128((*v as u32) as i32, &mut self.code);
                    }
                    PrimTy::I64 | PrimTy::Isize => {
                        self.code.push(OP_I64_CONST);
                        encode_i64_leb128(*v as i64, &mut self.code);
                    }
                    PrimTy::U64 | PrimTy::Usize => {
                        self.code.push(OP_I64_CONST);
                        encode_i64_leb128((*v as u64) as i64, &mut self.code);
                    }
                    other => {
                        return Err(WasmError::new(format!(
                            "unsupported integer constant type `{}`",
                            other.name()
                        )));
                    }
                }
                Ok(())
            }
            MirConst::Float(v, ty) => {
                let prim = match ty {
                    Ty::Prim(p) => *p,
                    Ty::FloatVar => PrimTy::F64,
                    other => {
                        return Err(WasmError::new(format!(
                            "unsupported float constant type `{}` in WebAssembly backend",
                            other.display()
                        )));
                    }
                };
                match prim {
                    PrimTy::F32 => {
                        self.code.push(OP_F32_CONST);
                        self.code.extend_from_slice(&(*v as f32).to_le_bytes());
                    }
                    PrimTy::F64 => {
                        self.code.push(OP_F64_CONST);
                        self.code.extend_from_slice(&v.to_le_bytes());
                    }
                    other => {
                        return Err(WasmError::new(format!(
                            "unsupported float constant type `{}`",
                            other.name()
                        )));
                    }
                }
                Ok(())
            }
            MirConst::Str(_) => Err(WasmError::new(
                "string constants are not supported in WebAssembly scalar backend",
            )),
            MirConst::FnRef(id) => Err(WasmError::new(format!(
                "function reference constant {id} is not supported in WebAssembly backend"
            ))),
        }
    }

    fn local_ty(&self, local_idx: usize) -> Result<&Ty, WasmError> {
        self.func
            .locals
            .get(local_idx)
            .map(|l| &l.ty)
            .ok_or_else(|| WasmError::new(format!("invalid MIR local index _{local_idx}")))
    }

    fn wasm_local_idx(&self, local_idx: usize) -> Result<u32, WasmError> {
        self.locals
            .mir_to_wasm
            .get(local_idx)
            .and_then(|opt| *opt)
            .ok_or_else(|| {
                WasmError::new(format!(
                    "MIR local _{local_idx} has no WebAssembly local slot"
                ))
            })
    }

    fn operand_ty(&self, op: &Operand) -> Result<Ty, WasmError> {
        match op {
            Operand::Copy(place) | Operand::Move(place) => {
                if !place.projections.is_empty() {
                    return Err(WasmError::new(format!(
                        "projected place `{place}` is not supported in WebAssembly backend"
                    )));
                }
                Ok(self.local_ty(place.local.0)?.clone())
            }
            Operand::Const(c) => match c {
                MirConst::Unit => Ok(Ty::Prim(PrimTy::Unit)),
                MirConst::Bool(_) => Ok(Ty::Prim(PrimTy::Bool)),
                MirConst::Char(_) => Ok(Ty::Prim(PrimTy::Char)),
                MirConst::Int(_, ty) => Ok(ty.clone()),
                MirConst::Float(_, ty) => Ok(ty.clone()),
                MirConst::Str(_) => Ok(Ty::Prim(PrimTy::StaticStr)),
                MirConst::FnRef(_) => Err(WasmError::new(
                    "function reference constant is not supported in WebAssembly backend",
                )),
            },
        }
    }

    fn resolve_concrete_prim(&self, primary: &Ty, fallback: &Ty) -> Result<PrimTy, WasmError> {
        match primary {
            Ty::Prim(p) => Ok(*p),
            Ty::IntVar => match fallback {
                Ty::Prim(p) if p.is_int() => Ok(*p),
                _ => Ok(PrimTy::I64),
            },
            Ty::FloatVar => match fallback {
                Ty::Prim(p) if p.is_float() => Ok(*p),
                _ => Ok(PrimTy::F64),
            },
            other => Err(WasmError::new(format!(
                "unsupported type `{}` in WebAssembly backend",
                other.display()
            ))),
        }
    }

    fn resolve_binary_prim(
        &self,
        lhs_ty: &Ty,
        rhs_ty: &Ty,
        dst_ty: &Ty,
    ) -> Result<PrimTy, WasmError> {
        if let Ty::Prim(p) = lhs_ty {
            return Ok(*p);
        }
        if let Ty::Prim(p) = rhs_ty {
            return Ok(*p);
        }
        self.resolve_concrete_prim(lhs_ty, dst_ty)
    }
}
