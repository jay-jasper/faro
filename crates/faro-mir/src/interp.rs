use crate::builtins::{self, eval_checked_add, int_from_i128, value_to_i128, value_to_usize};
use crate::ir::{
    BlockId, ContractKind, LocalId, MatchTestKind, MirCallee, MirConst, MirFn, MirFnId, MirProgram,
    MirStmt, Operand, Place, Projection, Rvalue, Terminator,
};
use crate::runtime::{
    find_button_handler, find_checkbox_handler, find_input_handler, project_mmio_field,
    value_to_volatile_raw, volatile_raw_to_value, MmioBus, RuntimeState, TaskScheduler, UiRuntime,
};
use crate::value::{
    ContractMode, EvalOutcome, PlaceRef, RuntimeProj, Trap, TrapKind, Value, ViewNode,
};
use faro_diag::Span;
use faro_syntax::ast::{BinaryOp, ParamMode, UnaryOp};
use faro_types::ty::{PrimTy, Ty};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::Instant;

/// Runtime configuration controlling contract checks, execution step budget, and root clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub contract_mode: ContractMode,
    pub max_steps: usize,
    pub clock_now: u64,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            contract_mode: ContractMode::All,
            max_steps: 1_000_000,
            clock_now: 1_000,
        }
    }
}

/// Outcome of a single `@test` function run by [`Interpreter::run_tests`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestCaseResult {
    pub name: String,
    pub module: String,
    pub passed: bool,
    pub elapsed_ms: u64,
    pub error: Option<String>,
}

/// Aggregated report produced by [`Interpreter::run_tests`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestSuiteReport {
    pub ok: bool,
    pub elapsed_ms: u64,
    pub passed: usize,
    pub failed: usize,
    pub tests: Vec<TestCaseResult>,
}

#[derive(Debug, Clone)]
pub(crate) struct Frame {
    pub(crate) frame_id: usize,
    pub(crate) fn_id: MirFnId,
    pub(crate) locals: Vec<Value>,
    pub(crate) old_values: BTreeMap<String, Value>,
    pub(crate) active_decreases: BTreeMap<(BlockId, usize), i128>,
}

#[derive(Debug, Clone)]
pub(crate) struct CapBinding {
    pub(crate) cap_name: String,
    pub(crate) value: Value,
    pub(crate) inout_place: Option<PlaceRef>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct FnLoopInfo {
    loops_by_hdr: BTreeMap<BlockId, BTreeSet<BlockId>>,
    decreases_loop: BTreeMap<BlockId, BTreeSet<BlockId>>,
}

/// Step-budgeted MIR CFG interpreter.
#[derive(Debug)]
pub struct Interpreter {
    pub program: MirProgram,
    pub config: RuntimeConfig,
    pub(crate) frames: Vec<Frame>,
    pub(crate) next_frame_id: usize,
    pub(crate) cap_stack: Vec<CapBinding>,
    pub(crate) consts: BTreeMap<String, Value>,
    pub(crate) statics: BTreeMap<String, Value>,
    pub(crate) atomics: Vec<Value>,
    pub(crate) snapshots: Vec<Value>,
    pub(crate) loop_info_cache: BTreeMap<MirFnId, FnLoopInfo>,
    pub(crate) steps: usize,
    pub(crate) initialized: bool,
    pub(crate) runtime: RuntimeState,
}

impl Interpreter {
    /// Creates a new interpreter for `program` using `config`.
    pub fn new(program: MirProgram, config: RuntimeConfig) -> Self {
        let clock = config.clock_now;
        Self {
            program,
            config,
            frames: Vec::new(),
            next_frame_id: 1,
            cap_stack: Vec::new(),
            consts: BTreeMap::new(),
            statics: BTreeMap::new(),
            atomics: Vec::new(),
            snapshots: Vec::new(),
            loop_info_cache: BTreeMap::new(),
            steps: 0,
            initialized: false,
            runtime: RuntimeState::new(clock),
        }
    }

    /// Returns an immutable reference to the simulated MMIO bus.
    pub fn mmio(&self) -> &MmioBus {
        &self.runtime.mmio
    }

    /// Returns a mutable reference to the simulated MMIO bus.
    pub fn mmio_mut(&mut self) -> &mut MmioBus {
        &mut self.runtime.mmio
    }

    /// Returns an immutable reference to the simulated UI signal runtime.
    pub fn ui(&self) -> &UiRuntime {
        &self.runtime.ui
    }

    /// Returns a mutable reference to the simulated UI signal runtime.
    pub fn ui_mut(&mut self) -> &mut UiRuntime {
        &mut self.runtime.ui
    }

    /// Fires the `on_click` handler of the first button matching `label` in `view`.
    pub fn fire_button_click(&mut self, view: &ViewNode, label: &str) -> Result<bool, Trap> {
        let Some(handler) = find_button_handler(view, label).cloned() else {
            return Ok(false);
        };
        self.invoke_ui_handler(handler, Vec::new(), &format!("button `{label}`"))
    }

    /// Fires the `on_change` handler of the `index`-th input in `view` with `new_value`.
    pub fn fire_input_change(
        &mut self,
        view: &ViewNode,
        index: usize,
        new_value: String,
    ) -> Result<bool, Trap> {
        let Some(handler) = find_input_handler(view, index).cloned() else {
            return Ok(false);
        };
        self.invoke_ui_handler(
            handler,
            vec![Value::Str(new_value)],
            &format!("input #{index}"),
        )
    }

    /// Fires the `on_toggle` handler of the `index`-th checkbox in `view` with `checked`.
    pub fn fire_checkbox_toggle(
        &mut self,
        view: &ViewNode,
        index: usize,
        checked: bool,
    ) -> Result<bool, Trap> {
        let Some(handler) = find_checkbox_handler(view, index).cloned() else {
            return Ok(false);
        };
        self.invoke_ui_handler(
            handler,
            vec![Value::Bool(checked)],
            &format!("checkbox #{index}"),
        )
    }

    fn invoke_ui_handler(
        &mut self,
        handler: Value,
        args: Vec<Value>,
        desc: &str,
    ) -> Result<bool, Trap> {
        let inout = vec![None; args.len()];
        let (outcome, _) = self.invoke_closure(handler, args, inout)?;
        match outcome {
            EvalOutcome::Return(_) => Ok(true),
            EvalOutcome::Fail(err) => Err(Trap::new(
                TrapKind::Custom,
                format!("UI handler for {desc} failed with `{err}`"),
            )),
        }
    }

    fn reset_runtime_state(&mut self) {
        self.frames.clear();
        self.next_frame_id = 1;
        self.cap_stack.clear();
        self.consts.clear();
        self.statics.clear();
        self.atomics.clear();
        self.snapshots.clear();
        self.steps = 0;
        self.initialized = false;
        self.runtime.reset(self.config.clock_now);
    }

    fn ensure_initialized(&mut self) -> Result<(), Trap> {
        if self.initialized {
            return Ok(());
        }
        let consts: Vec<(String, MirFnId)> = self
            .program
            .consts
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        for (name, init_fn) in consts {
            if !self.consts.contains_key(&name) {
                let val = self.eval_init_fn(init_fn, &name)?;
                self.consts.insert(name, val);
            }
        }
        let statics: Vec<(String, MirFnId)> = self
            .program
            .statics
            .iter()
            .map(|s| (s.name.clone(), s.init_fn))
            .collect();
        for (name, init_fn) in statics {
            if !self.statics.contains_key(&name) {
                let val = self.eval_init_fn(init_fn, &name)?;
                self.statics.insert(name, val);
            }
        }
        self.initialized = true;
        Ok(())
    }

    fn eval_init_fn(&mut self, init_fn: MirFnId, name: &str) -> Result<Value, Trap> {
        let (outcome, _) = self.call_fn_id_raw(init_fn, Vec::new(), Vec::new(), BTreeMap::new())?;
        match outcome {
            EvalOutcome::Return(v) => Ok(v),
            EvalOutcome::Fail(err) => Err(Trap::new(
                TrapKind::Custom,
                format!("initializer `{name}` failed with `{err}`"),
            )),
        }
    }

    /// Invokes a named function (public or top-level, or `Owner.method`) with `args`.
    pub fn call_fn_by_name(&mut self, name: &str, args: Vec<Value>) -> Result<EvalOutcome, Trap> {
        let fn_id = self.resolve_fn_name(name)?;
        self.call_fn_id(fn_id, args)
    }

    fn resolve_fn_name(&self, name: &str) -> Result<MirFnId, Trap> {
        if let Some(&id) = self.program.pub_fn_by_name.get(name) {
            return Ok(id);
        }
        if let Some((owner, method)) = name.split_once('.') {
            if let Some(id) = self.program.lookup_method(owner, method) {
                return Ok(id);
            }
            if let Some(id) = self.program.lookup_fn(owner, method) {
                return Ok(id);
            }
        }
        if let Some(f) = self
            .program
            .fns
            .iter()
            .find(|f| f.name == name && f.owner.is_none() && f.impl_trait.is_none())
        {
            return Ok(f.id);
        }
        Err(Trap::new(
            TrapKind::Custom,
            format!("function `{name}` not found"),
        ))
    }

    /// Invokes the function with `fn_id` and `args`.
    pub fn call_fn_id(&mut self, fn_id: MirFnId, args: Vec<Value>) -> Result<EvalOutcome, Trap> {
        self.ensure_initialized()?;
        let inout_targets = vec![None; args.len()];
        let (outcome, _) = self.call_fn_id_raw(fn_id, args, inout_targets, BTreeMap::new())?;
        Ok(outcome)
    }

    /// Runs `program.entry_main` with zero arguments.
    pub fn run_main(&mut self) -> Result<EvalOutcome, Trap> {
        let main_id = self
            .program
            .entry_main
            .ok_or_else(|| Trap::new(TrapKind::Custom, "no `main` function in program"))?;
        self.call_fn_id(main_id, Vec::new())
    }

    /// Runs all `@test` functions matching `filter` in isolated runtime environments.
    pub fn run_tests(&mut self, filter: Option<&str>) -> TestSuiteReport {
        let suite_start = Instant::now();
        let test_ids: Vec<MirFnId> = self.program.tests.clone();
        let mut tests = Vec::new();
        let mut passed = 0usize;
        let mut failed = 0usize;

        for fn_id in test_ids {
            let Some(func) = self.program.get_fn(fn_id).cloned() else {
                continue;
            };
            if let Some(pat) = filter {
                let qualified = format!("{}::{}", func.module_id, func.name);
                if !func.name.contains(pat) && !qualified.contains(pat) {
                    continue;
                }
            }

            self.reset_runtime_state();
            let case_start = Instant::now();
            let result = self
                .ensure_initialized()
                .and_then(|()| self.call_fn_id_raw(fn_id, Vec::new(), Vec::new(), BTreeMap::new()));
            let elapsed_ms = case_start.elapsed().as_millis() as u64;

            match result {
                Ok((EvalOutcome::Return(_), _)) => {
                    passed += 1;
                    tests.push(TestCaseResult {
                        name: func.name,
                        module: func.module_id,
                        passed: true,
                        elapsed_ms,
                        error: None,
                    });
                }
                Ok((EvalOutcome::Fail(err), _)) => {
                    failed += 1;
                    tests.push(TestCaseResult {
                        name: func.name,
                        module: func.module_id,
                        passed: false,
                        elapsed_ms,
                        error: Some(format!("test failed with error: {err}")),
                    });
                }
                Err(trap) => {
                    failed += 1;
                    tests.push(TestCaseResult {
                        name: func.name,
                        module: func.module_id,
                        passed: false,
                        elapsed_ms,
                        error: Some(trap.to_string()),
                    });
                }
            }
        }

        TestSuiteReport {
            ok: failed == 0,
            elapsed_ms: suite_start.elapsed().as_millis() as u64,
            passed,
            failed,
            tests,
        }
    }

    fn bump_step(&mut self, span: &Span) -> Result<(), Trap> {
        self.steps = self.steps.saturating_add(1);
        if self.steps > self.config.max_steps {
            return Err(Trap::with_span(
                TrapKind::StepLimitExceeded,
                format!("step limit {} exceeded", self.config.max_steps),
                span.clone(),
            ));
        }
        Ok(())
    }

    fn should_check_requires(&self, func: &MirFn) -> bool {
        match self.config.contract_mode {
            ContractMode::All => true,
            ContractMode::PubOnly => func.is_pub,
            ContractMode::None => false,
        }
    }

    fn should_check_all_contracts(&self) -> bool {
        self.config.contract_mode == ContractMode::All
    }

    pub(crate) fn invoke_closure(
        &mut self,
        closure: Value,
        args: Vec<Value>,
        inout_targets: Vec<Option<PlaceRef>>,
    ) -> Result<(EvalOutcome, Vec<Value>), Trap> {
        let Value::Closure { fn_id, captures } = closure else {
            return Err(Trap::new(
                TrapKind::Custom,
                format!("expected closure or fn value, got `{closure}`"),
            ));
        };
        let cap_len = captures.len();
        let mut full_args = Vec::with_capacity(cap_len + args.len());
        let mut full_inout = Vec::with_capacity(cap_len + inout_targets.len());
        for (_, cap_val) in captures {
            full_args.push(cap_val);
            full_inout.push(None);
        }
        full_args.extend(args);
        full_inout.extend(inout_targets);
        let (outcome, final_params) =
            self.call_fn_id_raw(fn_id, full_args, full_inout, BTreeMap::new())?;
        let explicit_params = if final_params.len() >= cap_len {
            final_params[cap_len..].to_vec()
        } else {
            Vec::new()
        };
        Ok((outcome, explicit_params))
    }

    fn call_fn_id_raw(
        &mut self,
        fn_id: MirFnId,
        args: Vec<Value>,
        inout_targets: Vec<Option<PlaceRef>>,
        inherited_old: BTreeMap<String, Value>,
    ) -> Result<(EvalOutcome, Vec<Value>), Trap> {
        let func = self
            .program
            .get_fn(fn_id)
            .cloned()
            .ok_or_else(|| Trap::new(TrapKind::Custom, format!("missing function {fn_id}")))?;

        if args.len() != func.params.len() {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!(
                    "arity mismatch calling `{}`: expected {}, got {}",
                    func.name,
                    func.params.len(),
                    args.len()
                ),
                func.span.clone(),
            ));
        }

        let param_vals = args.clone();
        let entry_cap_depth = self.cap_stack.len();

        if self.should_check_requires(&func) {
            for req in &func.requires {
                let (outcome, _) = self
                    .call_fn_id_raw(
                        req.eval_fn,
                        param_vals.clone(),
                        vec![None; param_vals.len()],
                        BTreeMap::new(),
                    )
                    .map_err(|t| wrap_clause_trap(t, TrapKind::ContractViolation))?;
                match outcome {
                    EvalOutcome::Return(Value::Bool(true)) => {}
                    EvalOutcome::Return(Value::Bool(false)) => {
                        return Err(Trap::with_span(
                            TrapKind::ContractViolation,
                            format!("precondition `{}` failed", req.label),
                            req.span.clone(),
                        ));
                    }
                    EvalOutcome::Return(other) => {
                        return Err(Trap::with_span(
                            TrapKind::Custom,
                            format!("precondition `{}` returned non-bool `{other}`", req.label),
                            req.span.clone(),
                        ));
                    }
                    EvalOutcome::Fail(err) => {
                        return Err(Trap::with_span(
                            TrapKind::ContractViolation,
                            format!("precondition `{}` failed with `{err}`", req.label),
                            req.span.clone(),
                        ));
                    }
                }
            }
        }

        let mut old_values = inherited_old;
        if self.should_check_all_contracts() {
            for cap in &func.old_captures {
                let (outcome, _) = self
                    .call_fn_id_raw(
                        cap.eval_fn,
                        param_vals.clone(),
                        vec![None; param_vals.len()],
                        BTreeMap::new(),
                    )
                    .map_err(|t| wrap_clause_trap(t, TrapKind::ContractViolation))?;
                let captured = match outcome {
                    EvalOutcome::Return(v) => v,
                    EvalOutcome::Fail(err) => {
                        return Err(Trap::with_span(
                            TrapKind::ContractViolation,
                            format!("old capture `{}` failed with `{err}`", cap.slot_name),
                            cap.span.clone(),
                        ));
                    }
                };
                old_values.insert(cap.slot_name.clone(), captured);
            }
        }

        self.ensure_loop_info(fn_id, &func);

        let mut locals = vec![Value::Unit; func.locals.len()];
        for (p, val) in func.params.iter().zip(args) {
            locals[p.local.0] = val;
        }

        let frame_id = self.next_frame_id;
        self.next_frame_id += 1;
        let frame_idx = self.frames.len();
        self.frames.push(Frame {
            frame_id,
            fn_id,
            locals,
            old_values,
            active_decreases: BTreeMap::new(),
        });

        let result = self.execute_frame(frame_idx, &func, &inout_targets);
        let popped = self.frames.pop();
        match result {
            Ok(outcome) => {
                let final_params = match popped {
                    Some(fr) => func
                        .params
                        .iter()
                        .map(|p| fr.locals[p.local.0].clone())
                        .collect(),
                    None => Vec::new(),
                };
                Ok((outcome, final_params))
            }
            Err(trap) => {
                self.cap_stack.truncate(entry_cap_depth);
                Err(trap)
            }
        }
    }

    fn execute_frame(
        &mut self,
        frame_idx: usize,
        func: &MirFn,
        inout_targets: &[Option<PlaceRef>],
    ) -> Result<EvalOutcome, Trap> {
        let mut cur_bb = func.entry_block();
        loop {
            let block = func.blocks.get(cur_bb.0).ok_or_else(|| {
                Trap::with_span(
                    TrapKind::Custom,
                    format!("invalid block {cur_bb} in `{}`", func.name),
                    func.span.clone(),
                )
            })?;

            for stmt in &block.stmts {
                self.bump_step(&func.span)?;
                self.exec_stmt(frame_idx, func, cur_bb, stmt)?;
            }

            self.bump_step(&func.span)?;
            match &block.terminator {
                Terminator::Goto(target) => {
                    self.on_edge(frame_idx, func.id, *target);
                    cur_bb = *target;
                }
                Terminator::Branch {
                    cond,
                    then_bb,
                    else_bb,
                } => {
                    let cond_val = self.eval_operand(frame_idx, cond)?;
                    let b = match cond_val {
                        Value::Bool(b) => b,
                        other => {
                            return Err(Trap::with_span(
                                TrapKind::Custom,
                                format!("branch condition expected bool, got `{other}`"),
                                func.span.clone(),
                            ))
                        }
                    };
                    let target = if b { *then_bb } else { *else_bb };
                    self.on_edge(frame_idx, func.id, target);
                    cur_bb = target;
                }
                Terminator::Return(op) => {
                    let ret_val = self.eval_operand(frame_idx, op)?;
                    if self.should_check_all_contracts() && !func.ensures.is_empty() {
                        self.check_postconditions(frame_idx, func, &func.ensures, &ret_val)?;
                    }
                    self.perform_inout_writebacks(frame_idx, func, inout_targets)?;
                    let cur_frame_id = self.frames[frame_idx].frame_id;
                    let rebased =
                        rebase_return_place_refs(ret_val, cur_frame_id, func, inout_targets);
                    return Ok(EvalOutcome::Return(rebased));
                }
                Terminator::Fail(op) => {
                    let err_val = self.eval_operand(frame_idx, op)?;
                    if self.should_check_all_contracts() && !func.onfails.is_empty() {
                        self.check_postconditions(frame_idx, func, &func.onfails, &err_val)?;
                    }
                    self.perform_inout_writebacks(frame_idx, func, inout_targets)?;
                    return Ok(EvalOutcome::Fail(err_val));
                }
                Terminator::Call {
                    callee,
                    args,
                    dst,
                    next_bb,
                    unwind_fail_bb,
                    span,
                } => {
                    let mut arg_vals = Vec::with_capacity(args.len());
                    let mut inout_refs = Vec::with_capacity(args.len());
                    for arg in args {
                        arg_vals.push(self.eval_operand(frame_idx, &arg.operand)?);
                        let iref = if let Some(ref p) = arg.inout_place {
                            Some(self.eval_place_to_ref(frame_idx, p, true)?)
                        } else {
                            None
                        };
                        inout_refs.push(iref);
                    }

                    let dst_ty = if dst.projections.is_empty() {
                        Some(&func.locals[dst.local.0].ty)
                    } else {
                        None
                    };
                    let (outcome, _) = match callee {
                        MirCallee::Fn(fid) => {
                            self.call_fn_id_raw(*fid, arg_vals, inout_refs, BTreeMap::new())?
                        }
                        MirCallee::Indirect(op) => {
                            let callee_val = self.eval_operand(frame_idx, op)?;
                            self.invoke_closure(callee_val, arg_vals, inout_refs)?
                        }
                        MirCallee::CapOp { cap_name, op_name } => {
                            let out = self.dispatch_cap_op(
                                cap_name, op_name, arg_vals, inout_refs, dst_ty, span,
                            )?;
                            (out, Vec::new())
                        }
                        MirCallee::Builtin { target, method } => {
                            let out = builtins::eval_builtin(
                                self, target, method, arg_vals, inout_refs, span,
                            )?;
                            (out, Vec::new())
                        }
                    };

                    match outcome {
                        EvalOutcome::Return(val) => {
                            let dst_ref = self.eval_place_to_ref(frame_idx, dst, true)?;
                            self.write_place_ref(&dst_ref, val)?;
                            self.on_edge(frame_idx, func.id, *next_bb);
                            cur_bb = *next_bb;
                        }
                        EvalOutcome::Fail(err) => {
                            if let Some(fail_bb) = unwind_fail_bb {
                                let dst_ref = self.eval_place_to_ref(frame_idx, dst, true)?;
                                self.write_place_ref(&dst_ref, err)?;
                                self.on_edge(frame_idx, func.id, *fail_bb);
                                cur_bb = *fail_bb;
                            } else {
                                if self.should_check_all_contracts() && !func.onfails.is_empty() {
                                    self.check_postconditions(
                                        frame_idx,
                                        func,
                                        &func.onfails,
                                        &err,
                                    )?;
                                }
                                self.perform_inout_writebacks(frame_idx, func, inout_targets)?;
                                return Ok(EvalOutcome::Fail(err));
                            }
                        }
                    }
                }
                Terminator::Trap {
                    kind,
                    message,
                    span,
                } => {
                    return Err(Trap::with_span(
                        parse_trap_kind(kind),
                        message.clone(),
                        span.clone(),
                    ));
                }
                Terminator::Unreachable => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("entered unreachable code in `{}`", func.name),
                        func.span.clone(),
                    ));
                }
            }
        }
    }

    fn ensure_loop_info(&mut self, fn_id: MirFnId, func: &MirFn) {
        if self.loop_info_cache.contains_key(&fn_id) {
            return;
        }
        let n = func.blocks.len();
        let mut preds: Vec<Vec<BlockId>> = vec![Vec::new(); n];
        let mut back_edges: Vec<(BlockId, BlockId)> = Vec::new();
        for bb in &func.blocks {
            let mut succs = Vec::new();
            match &bb.terminator {
                Terminator::Goto(t) => succs.push(*t),
                Terminator::Branch {
                    then_bb, else_bb, ..
                } => {
                    succs.push(*then_bb);
                    succs.push(*else_bb);
                }
                Terminator::Call {
                    next_bb,
                    unwind_fail_bb,
                    ..
                } => {
                    succs.push(*next_bb);
                    if let Some(u) = unwind_fail_bb {
                        succs.push(*u);
                    }
                }
                Terminator::Return(_)
                | Terminator::Fail(_)
                | Terminator::Trap { .. }
                | Terminator::Unreachable => {}
            }
            for succ in succs {
                if succ.0 < n {
                    preds[succ.0].push(bb.id);
                }
                if succ.0 <= bb.id.0 {
                    back_edges.push((bb.id, succ));
                }
            }
        }

        let mut loops_by_hdr: BTreeMap<BlockId, BTreeSet<BlockId>> = BTreeMap::new();
        for (tail, hdr) in back_edges {
            let blocks = loops_by_hdr.entry(hdr).or_default();
            blocks.insert(hdr);
            let mut queue = VecDeque::new();
            if tail != hdr && blocks.insert(tail) {
                queue.push_back(tail);
            }
            while let Some(b) = queue.pop_front() {
                for &p in &preds[b.0] {
                    if blocks.insert(p) {
                        queue.push_back(p);
                    }
                }
            }
        }

        let mut decreases_loop = BTreeMap::new();
        for bb in &func.blocks {
            let dec_hdr = bb.stmts.iter().find_map(|s| match s {
                MirStmt::ContractCheck {
                    kind: ContractKind::LoopDecreases,
                    loop_header,
                    ..
                } => Some(*loop_header),
                _ => None,
            });
            if let Some(None) = dec_hdr {
                if let Some((_, best_blocks)) = loops_by_hdr
                    .iter()
                    .filter(|(_, blocks)| blocks.contains(&bb.id))
                    .min_by_key(|(hdr, blocks)| (blocks.len(), std::cmp::Reverse(hdr.0)))
                {
                    decreases_loop.insert(bb.id, best_blocks.clone());
                }
            }
        }
        self.loop_info_cache.insert(
            fn_id,
            FnLoopInfo {
                loops_by_hdr,
                decreases_loop,
            },
        );
    }

    fn on_edge(&mut self, frame_idx: usize, fn_id: MirFnId, to_bb: BlockId) {
        let Some(info) = self.loop_info_cache.get(&fn_id) else {
            return;
        };
        self.frames[frame_idx]
            .active_decreases
            .retain(|(key_bb, _), _| {
                info.loops_by_hdr
                    .get(key_bb)
                    .or_else(|| info.decreases_loop.get(key_bb))
                    .is_some_and(|blocks| blocks.contains(&to_bb))
            });
    }

    fn check_postconditions(
        &mut self,
        frame_idx: usize,
        func: &MirFn,
        clauses: &[crate::ir::MirContractClause],
        extra_val: &Value,
    ) -> Result<(), Trap> {
        let mut args: Vec<Value> = func
            .params
            .iter()
            .map(|p| self.frames[frame_idx].locals[p.local.0].clone())
            .collect();
        args.push(extra_val.clone());
        let old_vals = self.frames[frame_idx].old_values.clone();
        for clause in clauses {
            let (outcome, _) = self
                .call_fn_id_raw(
                    clause.eval_fn,
                    args.clone(),
                    vec![None; args.len()],
                    old_vals.clone(),
                )
                .map_err(|t| wrap_clause_trap(t, TrapKind::ContractViolation))?;
            match outcome {
                EvalOutcome::Return(Value::Bool(true)) => {}
                EvalOutcome::Return(Value::Bool(false)) => {
                    return Err(Trap::with_span(
                        TrapKind::ContractViolation,
                        format!("{} `{}` failed", clause.kind.as_str(), clause.label),
                        clause.span.clone(),
                    ));
                }
                EvalOutcome::Return(other) => {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!(
                            "{} `{}` returned non-bool `{other}`",
                            clause.kind.as_str(),
                            clause.label
                        ),
                        clause.span.clone(),
                    ));
                }
                EvalOutcome::Fail(err) => {
                    return Err(Trap::with_span(
                        TrapKind::ContractViolation,
                        format!(
                            "{} `{}` failed with `{err}`",
                            clause.kind.as_str(),
                            clause.label
                        ),
                        clause.span.clone(),
                    ));
                }
            }
        }
        Ok(())
    }

    fn perform_inout_writebacks(
        &mut self,
        frame_idx: usize,
        func: &MirFn,
        inout_targets: &[Option<PlaceRef>],
    ) -> Result<(), Trap> {
        for (param, target_opt) in func.params.iter().zip(inout_targets.iter()) {
            if let Some(pref) = target_opt {
                let updated = self.frames[frame_idx].locals[param.local.0].clone();
                self.write_place_ref(pref, updated)?;
            }
        }
        Ok(())
    }

    fn exec_stmt(
        &mut self,
        frame_idx: usize,
        func: &MirFn,
        cur_bb: BlockId,
        stmt: &MirStmt,
    ) -> Result<(), Trap> {
        match stmt {
            MirStmt::Assign(place, rval) => {
                let dst_ty = if place.projections.is_empty() {
                    Some(&func.locals[place.local.0].ty)
                } else {
                    None
                };
                let val = self.eval_rvalue(frame_idx, rval, dst_ty, &func.span)?;
                let target_ref = self.eval_place_to_ref(frame_idx, place, true)?;
                self.write_place_ref(&target_ref, val)?;
            }
            MirStmt::WriteStatic { name, value } => {
                let val = self.eval_operand(frame_idx, value)?;
                self.statics.insert(name.clone(), val);
            }
            MirStmt::PushCap {
                cap_name,
                value,
                inout_place,
                ..
            } => {
                let val = self.eval_operand(frame_idx, value)?;
                let wb = match inout_place {
                    Some(p) => Some(self.eval_place_to_ref(frame_idx, p, true)?),
                    None => None,
                };
                self.cap_stack.push(CapBinding {
                    cap_name: cap_name.clone(),
                    value: val,
                    inout_place: wb,
                });
            }
            MirStmt::PopCap => {
                let binding = self.cap_stack.pop().ok_or_else(|| {
                    Trap::with_span(
                        TrapKind::Custom,
                        "PopCap on empty capability stack",
                        func.span.clone(),
                    )
                })?;
                if let Some(pref) = binding.inout_place {
                    self.write_place_ref(&pref, binding.value)?;
                }
            }
            MirStmt::ContractCheck {
                kind,
                index,
                label,
                cond,
                loop_header,
                span,
            } => {
                if self.should_check_all_contracts() {
                    let val = self.eval_operand(frame_idx, cond)?;
                    if *kind == ContractKind::LoopDecreases {
                        let key_bb = loop_header.unwrap_or(cur_bb);
                        let measure = value_to_i128(&val, Some(span))?;
                        if measure < 0 {
                            return Err(Trap::with_span(
                                TrapKind::ContractViolation,
                                format!("loop decreases `{label}` became negative ({measure})"),
                                span.clone(),
                            ));
                        }
                        if let Some(&prev) = self.frames[frame_idx]
                            .active_decreases
                            .get(&(key_bb, *index))
                        {
                            if measure >= prev {
                                return Err(Trap::with_span(
                                    TrapKind::ContractViolation,
                                    format!(
                                        "loop decreases `{label}` did not decrease ({prev} -> {measure})"
                                    ),
                                    span.clone(),
                                ));
                            }
                        }
                        self.frames[frame_idx]
                            .active_decreases
                            .insert((key_bb, *index), measure);
                    } else {
                        match val {
                            Value::Bool(true) => {}
                            Value::Bool(false) => {
                                return Err(Trap::with_span(
                                    TrapKind::ContractViolation,
                                    format!("{} `{label}` failed", kind.as_str()),
                                    span.clone(),
                                ));
                            }
                            other => {
                                return Err(Trap::with_span(
                                    TrapKind::Custom,
                                    format!(
                                        "{} `{label}` evaluated to non-bool `{other}`",
                                        kind.as_str()
                                    ),
                                    span.clone(),
                                ));
                            }
                        }
                    }
                }
            }
            MirStmt::InvariantCheck {
                type_name,
                value,
                is_ctor,
                span,
            } => {
                let should_check = match self.config.contract_mode {
                    ContractMode::All => true,
                    ContractMode::PubOnly => {
                        *is_ctor
                            && self
                                .program
                                .structs
                                .get(type_name)
                                .is_some_and(|s| s.is_pub)
                    }
                    ContractMode::None => false,
                };
                if should_check {
                    let val = self.eval_operand(frame_idx, value)?;
                    let invariants = self
                        .program
                        .structs
                        .get(type_name)
                        .map(|s| s.invariants.clone())
                        .unwrap_or_default();
                    for inv in invariants {
                        let (outcome, _) = self
                            .call_fn_id_raw(
                                inv.eval_fn,
                                vec![val.clone()],
                                vec![None],
                                BTreeMap::new(),
                            )
                            .map_err(|t| wrap_clause_trap(t, TrapKind::InvariantViolation))?;
                        match outcome {
                            EvalOutcome::Return(Value::Bool(true)) => {}
                            EvalOutcome::Return(Value::Bool(false)) => {
                                return Err(Trap::with_span(
                                    TrapKind::InvariantViolation,
                                    format!("invariant `{}` on `{type_name}` failed", inv.label),
                                    span.clone(),
                                ));
                            }
                            EvalOutcome::Return(other) => {
                                return Err(Trap::with_span(
                                    TrapKind::Custom,
                                    format!(
                                        "invariant `{}` on `{type_name}` returned non-bool `{other}`",
                                        inv.label
                                    ),
                                    span.clone(),
                                ));
                            }
                            EvalOutcome::Fail(err) => {
                                return Err(Trap::with_span(
                                    TrapKind::InvariantViolation,
                                    format!(
                                        "invariant `{}` on `{type_name}` failed with `{err}`",
                                        inv.label
                                    ),
                                    span.clone(),
                                ));
                            }
                        }
                    }
                }
            }
            MirStmt::DiscardUnique { local, span } => {
                let val =
                    std::mem::replace(&mut self.frames[frame_idx].locals[local.0], Value::Unit);
                self.discard_unique_value(val, span)?;
            }
            MirStmt::Nop => {}
        }
        Ok(())
    }

    fn discard_unique_value(&mut self, val: Value, span: &Span) -> Result<(), Trap> {
        match val {
            Value::Struct { type_name, fields } => {
                let sdef = self.program.structs.get(&type_name).cloned();
                if let Some(sd) = sdef {
                    if let Some(discard_fn) = sd.discard_fn {
                        let tname = type_name.clone();
                        let full_val = Value::Struct { type_name, fields };
                        let (outcome, _) = self.call_fn_id_raw(
                            discard_fn,
                            vec![full_val],
                            vec![None],
                            BTreeMap::new(),
                        )?;
                        if let EvalOutcome::Fail(err) = outcome {
                            return Err(Trap::with_span(
                                TrapKind::Custom,
                                format!("discard for `{tname}` failed with `{err}`"),
                                span.clone(),
                            ));
                        }
                    } else {
                        for (fname, _) in sd.fields.iter().rev() {
                            if let Some(fval) = fields.get(fname) {
                                self.discard_unique_value(fval.clone(), span)?;
                            }
                        }
                    }
                }
            }
            Value::Tuple(elems) | Value::Array(elems) | Value::Vec(elems) => {
                for elem in elems.into_iter().rev() {
                    self.discard_unique_value(elem, span)?;
                }
            }
            Value::Option(Some(inner)) => {
                self.discard_unique_value(*inner, span)?;
            }
            Value::Result(Ok(inner)) | Value::Result(Err(inner)) => {
                self.discard_unique_value(*inner, span)?;
            }
            Value::Enum { fields, .. } => {
                for f in fields.into_iter().rev() {
                    self.discard_unique_value(f, span)?;
                }
            }
            Value::Map(entries) => {
                for (k, v) in entries.into_iter().rev() {
                    self.discard_unique_value(v, span)?;
                    self.discard_unique_value(k, span)?;
                }
            }
            Value::Store { slots, .. } => {
                for slot in slots.into_iter().rev() {
                    if let Some(v) = slot.value {
                        self.discard_unique_value(v, span)?;
                    }
                }
            }
            Value::Closure { captures, .. } => {
                for (_, cap_val) in captures.into_iter().rev() {
                    self.discard_unique_value(cap_val, span)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn dispatch_cap_op(
        &mut self,
        cap_name: &str,
        op_name: &str,
        args: Vec<Value>,
        inout_refs: Vec<Option<PlaceRef>>,
        dst_ty: Option<&Ty>,
        span: &Span,
    ) -> Result<EvalOutcome, Trap> {
        if let Some(cap_idx) = self.cap_stack.iter().rposition(|b| b.cap_name == cap_name) {
            let bound_val = self.cap_stack[cap_idx].value.clone();
            let impl_type = value_type_head_name(&bound_val);
            let op_fn_id = self
                .program
                .lookup_cap_op(cap_name, &impl_type, op_name)
                .or_else(|| {
                    if impl_type == "String" {
                        self.program.lookup_cap_op(cap_name, "str", op_name)
                    } else {
                        None
                    }
                })
                .ok_or_else(|| {
                    Trap::with_span(
                        TrapKind::UnboundCapability,
                        format!("missing cap impl `{cap_name}.{op_name}` for `{impl_type}`"),
                        span.clone(),
                    )
                })?;
            let op_fn = self.program.get_fn(op_fn_id).cloned().ok_or_else(|| {
                Trap::with_span(
                    TrapKind::Custom,
                    format!("missing cap op fn {op_fn_id}"),
                    span.clone(),
                )
            })?;
            let has_self = op_fn.params.first().is_some_and(|p| p.name == "self");
            let self_is_inout = has_self && op_fn.params[0].mode == ParamMode::Inout;

            let mut full_args = Vec::with_capacity(args.len() + usize::from(has_self));
            let mut full_inout = Vec::with_capacity(inout_refs.len() + usize::from(has_self));
            if has_self {
                full_args.push(bound_val);
                full_inout.push(None);
            }
            full_args.extend(args);
            full_inout.extend(inout_refs);
            let (outcome, final_params) =
                self.call_fn_id_raw(op_fn_id, full_args, full_inout, BTreeMap::new())?;
            if self_is_inout {
                if let Some(updated_self) = final_params.into_iter().next() {
                    self.cap_stack[cap_idx].value = updated_self;
                }
            }
            return Ok(outcome);
        }

        match (cap_name, op_name) {
            ("Clock", "now") => Ok(EvalOutcome::Return(Value::U64(self.runtime.clock))),
            ("Hardware", _) => self.eval_hardware_cap_op(op_name, args, dst_ty, span),
            ("Ui", _) => self.eval_ui_cap_op(op_name, args, dst_ty, span),
            ("Fs", _) => self.eval_fs_cap_op(op_name, args, span),
            ("Env", _) => self.eval_env_cap_op(op_name, args, span),
            ("Process", _) => self.eval_process_cap_op(op_name, args, span),
            ("Io", _) => self.eval_io_cap_op(op_name, args, span),
            _ => Err(Trap::with_span(
                TrapKind::UnboundCapability,
                format!("unbound capability `{cap_name}.{op_name}`"),
                span.clone(),
            )),
        }
    }

    /// Evaluates `Hardware.map` and `Hardware.asm` capability operations.
    pub(crate) fn eval_hardware_cap_op(
        &mut self,
        op_name: &str,
        args: Vec<Value>,
        dst_ty: Option<&Ty>,
        span: &Span,
    ) -> Result<EvalOutcome, Trap> {
        match op_name {
            "map" => {
                let addr_val = args.first().ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "Hardware.map missing addr", span.clone())
                })?;
                let base_addr = value_to_usize(addr_val, Some(span))?;
                let type_name = match dst_ty {
                    Some(Ty::Named { name, args: targs }) if name == "Mmio" => {
                        match targs.first() {
                            Some(Ty::Named { name: inner, .. }) => inner.clone(),
                            Some(other) => other.display(),
                            None => String::new(),
                        }
                    }
                    _ => match args.get(1) {
                        Some(Value::Str(s)) => s.clone(),
                        _ => String::new(),
                    },
                };
                if let Some(sdef) = self.program.structs.get(&type_name) {
                    if !sdef.is_repr_c {
                        return Err(Trap::with_span(
                            TrapKind::Custom,
                            format!("`Mmio<{type_name}>` requires `@repr(C)`"),
                            span.clone(),
                        ));
                    }
                }
                Ok(EvalOutcome::Return(Value::Mmio {
                    type_name,
                    base_addr,
                }))
            }
            "asm" => {
                let instr = match args.first() {
                    Some(Value::Str(s)) => s.clone(),
                    other => {
                        return Err(Trap::with_span(
                            TrapKind::Custom,
                            format!("Hardware.asm expects static str, got {other:?}"),
                            span.clone(),
                        ))
                    }
                };
                self.runtime.mmio.record_asm(instr);
                Ok(EvalOutcome::Return(Value::Unit))
            }
            _ => Err(Trap::with_span(
                TrapKind::UnboundCapability,
                format!("unbound capability `Hardware.{op_name}`"),
                span.clone(),
            )),
        }
    }

    /// Evaluates `Ui.signal`, `Ui.read`, `Ui.try_read`, `Ui.set`, `Ui.update`, and `Ui.dispose`.
    pub(crate) fn eval_ui_cap_op(
        &mut self,
        op_name: &str,
        args: Vec<Value>,
        dst_ty: Option<&Ty>,
        span: &Span,
    ) -> Result<EvalOutcome, Trap> {
        let with_span = |mut trap: Trap| -> Trap {
            if trap.span.is_none() {
                trap.span = Some(span.clone());
            }
            trap
        };
        match op_name {
            "signal" => {
                let initial = args.into_iter().next().ok_or_else(|| {
                    Trap::with_span(
                        TrapKind::Custom,
                        "Ui.signal missing initial value",
                        span.clone(),
                    )
                })?;
                let type_name = match dst_ty {
                    Some(Ty::Named { name, args: targs }) if name == "Signal" => {
                        targs.first().map(Ty::display).unwrap_or_default()
                    }
                    _ => String::new(),
                };
                let type_name = if type_name.is_empty() {
                    builtins::value_type_name(&initial)
                } else {
                    type_name
                };
                Ok(EvalOutcome::Return(
                    self.runtime.ui.create(initial, type_name),
                ))
            }
            "read" => {
                let (id, gen) = extract_signal_id(args.first(), "Ui.read", span)?;
                let val = self.runtime.ui.read(id, gen).map_err(with_span)?;
                Ok(EvalOutcome::Return(val))
            }
            "try_read" => {
                let (id, gen) = extract_signal_id(args.first(), "Ui.try_read", span)?;
                let opt = self.runtime.ui.try_read(id, gen);
                Ok(EvalOutcome::Return(Value::Option(opt.map(Box::new))))
            }
            "set" => {
                let (id, gen) = extract_signal_id(args.first(), "Ui.set", span)?;
                let val = args.get(1).cloned().ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "Ui.set missing value", span.clone())
                })?;
                self.runtime.ui.set(id, gen, val).map_err(with_span)?;
                Ok(EvalOutcome::Return(Value::Unit))
            }
            "update" => {
                let (id, gen) = extract_signal_id(args.first(), "Ui.update", span)?;
                let closure = args.get(1).cloned().ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "Ui.update missing closure", span.clone())
                })?;
                let cur = self.runtime.ui.read(id, gen).map_err(with_span)?;
                let (outcome, _) = self.invoke_closure(closure, vec![cur], vec![None])?;
                match outcome {
                    EvalOutcome::Return(next_val) => {
                        self.runtime.ui.set(id, gen, next_val).map_err(with_span)?;
                        Ok(EvalOutcome::Return(Value::Unit))
                    }
                    EvalOutcome::Fail(err) => Ok(EvalOutcome::Fail(err)),
                }
            }
            "dispose" => {
                let (id, gen) = extract_signal_id(args.first(), "Ui.dispose", span)?;
                self.runtime.ui.dispose(id, gen).map_err(with_span)?;
                Ok(EvalOutcome::Return(Value::Unit))
            }
            _ => Err(Trap::with_span(
                TrapKind::UnboundCapability,
                format!("unbound capability `Ui.{op_name}`"),
                span.clone(),
            )),
        }
    }

    /// Evaluates default `Fs` capability operations (`read_to_string`, `write`, `exists`, `is_dir`).
    pub(crate) fn eval_fs_cap_op(
        &mut self,
        op_name: &str,
        args: Vec<Value>,
        span: &Span,
    ) -> Result<EvalOutcome, Trap> {
        let path = builtins::expect_str(args.first(), span)?;
        match op_name {
            "read_to_string" => match std::fs::read_to_string(&path) {
                Ok(content) => Ok(EvalOutcome::Return(Value::Str(content))),
                Err(err) => Ok(EvalOutcome::Fail(io_err_to_value(&err))),
            },
            "write" => {
                let content = builtins::expect_str(args.get(1), span)?;
                match std::fs::write(&path, content.as_bytes()) {
                    Ok(()) => Ok(EvalOutcome::Return(Value::Unit)),
                    Err(err) => Ok(EvalOutcome::Fail(io_err_to_value(&err))),
                }
            }
            "exists" => Ok(EvalOutcome::Return(Value::Bool(
                std::path::Path::new(&path).exists(),
            ))),
            "is_dir" => Ok(EvalOutcome::Return(Value::Bool(
                std::path::Path::new(&path).is_dir(),
            ))),
            _ => Err(Trap::with_span(
                TrapKind::UnboundCapability,
                format!("unbound capability `Fs.{op_name}`"),
                span.clone(),
            )),
        }
    }

    /// Evaluates default `Env` capability operations (`args`, `var`).
    pub(crate) fn eval_env_cap_op(
        &mut self,
        op_name: &str,
        args: Vec<Value>,
        span: &Span,
    ) -> Result<EvalOutcome, Trap> {
        match op_name {
            "args" => {
                let items = std::env::args().map(Value::Str).collect();
                Ok(EvalOutcome::Return(Value::Vec(items)))
            }
            "var" => {
                let key = builtins::expect_str(args.first(), span)?;
                let val = std::env::var(&key).ok().map(|s| Box::new(Value::Str(s)));
                Ok(EvalOutcome::Return(Value::Option(val)))
            }
            _ => Err(Trap::with_span(
                TrapKind::UnboundCapability,
                format!("unbound capability `Env.{op_name}`"),
                span.clone(),
            )),
        }
    }

    /// Evaluates default `Process` capability operation (`exec`).
    pub(crate) fn eval_process_cap_op(
        &mut self,
        op_name: &str,
        args: Vec<Value>,
        span: &Span,
    ) -> Result<EvalOutcome, Trap> {
        match op_name {
            "exec" => {
                let program = builtins::expect_str(args.first(), span)?;
                let slice_val = args.get(1).ok_or_else(|| {
                    Trap::with_span(TrapKind::Custom, "Process.exec missing args", span.clone())
                })?;
                let arg_vals = self.materialize_slice(slice_val)?;
                let mut cmd_args = Vec::with_capacity(arg_vals.len());
                for v in &arg_vals {
                    cmd_args.push(builtins::expect_str(Some(v), span)?);
                }
                match std::process::Command::new(&program)
                    .args(&cmd_args)
                    .output()
                {
                    Ok(output) => {
                        let code = output.status.code().unwrap_or(-1);
                        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
                        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
                        let mut fields = BTreeMap::new();
                        fields.insert("code".to_string(), Value::I32(code));
                        fields.insert("stdout".to_string(), Value::Str(stdout));
                        fields.insert("stderr".to_string(), Value::Str(stderr));
                        Ok(EvalOutcome::Return(Value::Struct {
                            type_name: "ProcessOutput".to_string(),
                            fields,
                        }))
                    }
                    Err(err) => Ok(EvalOutcome::Fail(io_err_to_value(&err))),
                }
            }
            _ => Err(Trap::with_span(
                TrapKind::UnboundCapability,
                format!("unbound capability `Process.{op_name}`"),
                span.clone(),
            )),
        }
    }

    /// Evaluates default `Io` capability operations (`print`, `eprint`, `exit`).
    pub(crate) fn eval_io_cap_op(
        &mut self,
        op_name: &str,
        args: Vec<Value>,
        span: &Span,
    ) -> Result<EvalOutcome, Trap> {
        match op_name {
            "print" => {
                let s = builtins::expect_str(args.first(), span)?;
                print!("{s}");
                Ok(EvalOutcome::Return(Value::Unit))
            }
            "eprint" => {
                let s = builtins::expect_str(args.first(), span)?;
                eprint!("{s}");
                Ok(EvalOutcome::Return(Value::Unit))
            }
            "exit" => {
                let code = match args.first() {
                    Some(Value::I32(c)) => *c,
                    Some(v) => value_to_i128(v, Some(span))? as i32,
                    None => {
                        return Err(Trap::with_span(
                            TrapKind::Custom,
                            "Io.exit missing code",
                            span.clone(),
                        ))
                    }
                };
                Err(Trap::with_span(
                    TrapKind::Custom,
                    format!("Io.exit({code})"),
                    span.clone(),
                ))
            }
            _ => Err(Trap::with_span(
                TrapKind::UnboundCapability,
                format!("unbound capability `Io.{op_name}`"),
                span.clone(),
            )),
        }
    }

    /// Evaluates `Volatile.read` and `Volatile.write` on simulated MMIO registers.
    pub(crate) fn eval_volatile_op(
        &mut self,
        method: &str,
        args: Vec<Value>,
        span: &Span,
    ) -> Result<EvalOutcome, Trap> {
        let Some(Value::Volatile {
            addr,
            width,
            ty_name,
        }) = args.first()
        else {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("Volatile.{method} expected Volatile receiver"),
                span.clone(),
            ));
        };
        match method {
            "read" => {
                let raw = self.runtime.mmio.read(*addr, *width);
                let val = volatile_raw_to_value(raw, ty_name, *width, span)?;
                Ok(EvalOutcome::Return(val))
            }
            "write" => {
                let val = args.get(1).ok_or_else(|| {
                    Trap::with_span(
                        TrapKind::Custom,
                        "Volatile.write missing value",
                        span.clone(),
                    )
                })?;
                let raw = value_to_volatile_raw(val, span)?;
                self.runtime.mmio.write(*addr, *width, raw);
                Ok(EvalOutcome::Return(Value::Unit))
            }
            _ => Err(Trap::with_span(
                TrapKind::Custom,
                format!("unknown Volatile method `{method}`"),
                span.clone(),
            )),
        }
    }

    /// Evaluates `task.*` builtins (`task.scope`).
    pub(crate) fn eval_task_builtin(
        &mut self,
        method: &str,
        args: Vec<Value>,
        span: &Span,
    ) -> Result<EvalOutcome, Trap> {
        match method {
            "scope" => self.eval_task_scope(args, span),
            _ => Err(Trap::with_span(
                TrapKind::Custom,
                format!("unknown task builtin `task.{method}`"),
                span.clone(),
            )),
        }
    }

    /// Evaluates `TaskScope.spawn` and `TaskScope.spawn_parallel`.
    pub(crate) fn eval_task_scope_method(
        &mut self,
        method: &str,
        args: Vec<Value>,
        span: &Span,
    ) -> Result<EvalOutcome, Trap> {
        match method {
            "spawn" | "spawn_parallel" => {
                let (scope_id, task_closure) = match args.len() {
                    2 => {
                        let sid = TaskScheduler::extract_scope_id(&args[0]).ok_or_else(|| {
                            Trap::with_span(
                                TrapKind::Custom,
                                format!("TaskScope.{method} expected TaskScope receiver"),
                                span.clone(),
                            )
                        })?;
                        (Some(sid), args[1].clone())
                    }
                    1 => (None, args[0].clone()),
                    _ => {
                        return Err(Trap::with_span(
                            TrapKind::Custom,
                            format!("TaskScope.{method} expected task closure"),
                            span.clone(),
                        ))
                    }
                };
                if !matches!(task_closure, Value::Closure { .. }) {
                    return Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("TaskScope.{method} expected closure, got `{task_closure}`"),
                        span.clone(),
                    ));
                }
                self.runtime
                    .scheduler
                    .enqueue(scope_id, task_closure)
                    .map_err(|mut t| {
                        t.span = Some(span.clone());
                        t
                    })?;
                Ok(EvalOutcome::Return(Value::Unit))
            }
            _ => Err(Trap::with_span(
                TrapKind::Custom,
                format!("unknown TaskScope method `{method}`"),
                span.clone(),
            )),
        }
    }

    fn eval_task_scope(&mut self, args: Vec<Value>, span: &Span) -> Result<EvalOutcome, Trap> {
        let body_closure = args.into_iter().next().ok_or_else(|| {
            Trap::with_span(
                TrapKind::Custom,
                "task.scope missing body closure",
                span.clone(),
            )
        })?;
        let scope_handle = self.runtime.scheduler.push_scope();
        let scope_id = TaskScheduler::extract_scope_id(&scope_handle).ok_or_else(|| {
            Trap::with_span(TrapKind::Custom, "invalid TaskScope handle", span.clone())
        })?;

        let body_res = self.invoke_closure(body_closure, vec![scope_handle], vec![None]);
        let queued_tasks = self.runtime.scheduler.pop_scope(scope_id);

        let body_outcome = match body_res {
            Ok((outcome, _)) => outcome,
            Err(trap) => {
                for task in queued_tasks.into_iter().rev() {
                    let _ = self.discard_unique_value(task, span);
                }
                return Err(trap);
            }
        };

        if let Some(err) = extract_fail_outcome(&body_outcome) {
            self.cancel_remaining_tasks(queued_tasks.into_iter(), span)?;
            return Ok(EvalOutcome::Fail(err));
        }

        let mut iter = queued_tasks.into_iter();
        while let Some(task) = iter.next() {
            match self.invoke_closure(task, Vec::new(), Vec::new()) {
                Ok((outcome, _)) => {
                    if let Some(err) = extract_fail_outcome(&outcome) {
                        self.cancel_remaining_tasks(iter, span)?;
                        return Ok(EvalOutcome::Fail(err));
                    }
                }
                Err(trap) => {
                    for rem in iter.rev() {
                        let _ = self.discard_unique_value(rem, span);
                    }
                    return Err(trap);
                }
            }
        }

        Ok(body_outcome)
    }

    fn cancel_remaining_tasks(
        &mut self,
        remaining: impl DoubleEndedIterator<Item = Value>,
        span: &Span,
    ) -> Result<(), Trap> {
        for task in remaining.rev() {
            self.discard_unique_value(task, span)?;
        }
        Ok(())
    }

    /// Hook for Task 4's `extern` FFI operations.
    pub(crate) fn eval_extern_fn(
        &mut self,
        method: &str,
        _args: Vec<Value>,
        span: &Span,
    ) -> Result<EvalOutcome, Trap> {
        Err(Trap::with_span(
            TrapKind::Custom,
            format!("extern function `{method}` is not implemented"),
            span.clone(),
        ))
    }

    fn eval_operand(&mut self, frame_idx: usize, op: &Operand) -> Result<Value, Trap> {
        match op {
            Operand::Copy(place) => {
                let pref = self.eval_place_to_ref(frame_idx, place, false)?;
                self.read_place_ref(&pref)
            }
            Operand::Move(place) => {
                let pref = self.eval_place_to_ref(frame_idx, place, false)?;
                let val = self.read_place_ref(&pref)?;
                if place.projections.is_empty()
                    && self
                        .program
                        .get_fn(self.frames[frame_idx].fn_id)
                        .is_some_and(|f| f.locals[place.local.0].is_unique)
                {
                    self.frames[frame_idx].locals[place.local.0] = Value::Unit;
                }
                Ok(val)
            }
            Operand::Const(c) => Ok(eval_const(c)),
        }
    }

    fn eval_rvalue(
        &mut self,
        frame_idx: usize,
        rval: &Rvalue,
        dst_ty: Option<&Ty>,
        span: &Span,
    ) -> Result<Value, Trap> {
        match rval {
            Rvalue::Use(op) => self.eval_operand(frame_idx, op),
            Rvalue::Unary(op, inner) => {
                let v = self.eval_operand(frame_idx, inner)?;
                eval_unary(*op, v, span)
            }
            Rvalue::Binary(op, lhs, rhs) => {
                let l = self.eval_operand(frame_idx, lhs)?;
                let r = self.eval_operand(frame_idx, rhs)?;
                self.eval_binary(*op, l, r, span)
            }
            Rvalue::Tuple(ops) => {
                let mut vals = Vec::with_capacity(ops.len());
                for op in ops {
                    vals.push(self.eval_operand(frame_idx, op)?);
                }
                Ok(Value::Tuple(vals))
            }
            Rvalue::Array(ops) => {
                let mut vals = Vec::with_capacity(ops.len());
                for op in ops {
                    vals.push(self.eval_operand(frame_idx, op)?);
                }
                Ok(wrap_array_for_ty(vals, dst_ty))
            }
            Rvalue::ArrayRepeat { elem, count } => {
                let elem_val = self.eval_operand(frame_idx, elem)?;
                let count_val = self.eval_operand(frame_idx, count)?;
                let n = value_to_usize(&count_val, Some(span))?;
                if n > self.config.max_steps {
                    return Err(Trap::with_span(
                        TrapKind::StepLimitExceeded,
                        format!(
                            "array repeat length {n} exceeds step limit {}",
                            self.config.max_steps
                        ),
                        span.clone(),
                    ));
                }
                Ok(wrap_array_for_ty(vec![elem_val; n], dst_ty))
            }
            Rvalue::Struct { type_name, fields } => {
                let mut map = BTreeMap::new();
                for (fname, op) in fields {
                    let v = self.eval_operand(frame_idx, op)?;
                    map.insert(fname.clone(), v);
                }
                Ok(Value::Struct {
                    type_name: type_name.clone(),
                    fields: map,
                })
            }
            Rvalue::Enum {
                enum_name,
                variant,
                fields,
            } => {
                let mut vals = Vec::with_capacity(fields.len());
                for op in fields {
                    vals.push(self.eval_operand(frame_idx, op)?);
                }
                Ok(Value::Enum {
                    enum_name: enum_name.clone(),
                    variant: variant.clone(),
                    fields: vals,
                })
            }
            Rvalue::WrapOption(Some(op)) => {
                let v = self.eval_operand(frame_idx, op)?;
                Ok(Value::Option(Some(Box::new(v))))
            }
            Rvalue::WrapOption(None) => Ok(Value::Option(None)),
            Rvalue::WrapResult { is_ok, value } => {
                let v = self.eval_operand(frame_idx, value)?;
                if *is_ok {
                    Ok(Value::Result(Ok(Box::new(v))))
                } else {
                    Ok(Value::Result(Err(Box::new(v))))
                }
            }
            Rvalue::Closure { fn_id, captures } => {
                let mut cap_vals = Vec::with_capacity(captures.len());
                for (cname, op) in captures {
                    cap_vals.push((cname.clone(), self.eval_operand(frame_idx, op)?));
                }
                Ok(Value::Closure {
                    fn_id: *fn_id,
                    captures: cap_vals,
                })
            }
            Rvalue::PlaceRef { place, is_mut } => {
                let pref = self.eval_place_to_ref(frame_idx, place, *is_mut)?;
                Ok(Value::PlaceRef(pref))
            }
            Rvalue::ReadStatic(name) => {
                if !self.statics.contains_key(name) {
                    if let Some(st) = self.program.statics.iter().find(|s| &s.name == name) {
                        let init_fn = st.init_fn;
                        let val = self.eval_init_fn(init_fn, name)?;
                        self.statics.insert(name.clone(), val);
                    }
                }
                self.statics.get(name).cloned().ok_or_else(|| {
                    Trap::with_span(
                        TrapKind::Custom,
                        format!("undefined static `{name}`"),
                        span.clone(),
                    )
                })
            }
            Rvalue::ReadConst(name) => {
                if !self.consts.contains_key(name) {
                    if let Some(&init_fn) = self.program.consts.get(name) {
                        let val = self.eval_init_fn(init_fn, name)?;
                        self.consts.insert(name.clone(), val);
                    }
                }
                self.consts.get(name).cloned().ok_or_else(|| {
                    Trap::with_span(
                        TrapKind::Custom,
                        format!("undefined const `{name}`"),
                        span.clone(),
                    )
                })
            }
            Rvalue::ReadOld(slot_name) => {
                for frame in self.frames[..=frame_idx].iter().rev() {
                    if let Some(v) = frame.old_values.get(slot_name) {
                        return Ok(v.clone());
                    }
                }
                Err(Trap::with_span(
                    TrapKind::Custom,
                    format!("missing old(...) capture `{slot_name}`"),
                    span.clone(),
                ))
            }
            Rvalue::Len(op) => {
                let val = self.eval_operand(frame_idx, op)?;
                let len = match &val {
                    Value::Array(v) | Value::Vec(v) | Value::Tuple(v) => v.len(),
                    Value::Slice { len, .. } => *len,
                    Value::Str(s) => s.len(),
                    Value::Map(m) => m.len(),
                    Value::Store { .. } => val.store_len().unwrap_or(0),
                    other => {
                        return Err(Trap::with_span(
                            TrapKind::Custom,
                            format!("len() unsupported for `{other}`"),
                            span.clone(),
                        ))
                    }
                };
                Ok(Value::Usize(len))
            }
            Rvalue::Discriminant(op) => {
                let val = self.eval_operand(frame_idx, op)?;
                let disc = match val {
                    Value::Option(None) => 0,
                    Value::Option(Some(_)) => 1,
                    Value::Result(Ok(_)) => 0,
                    Value::Result(Err(_)) => 1,
                    Value::Enum {
                        enum_name, variant, ..
                    } => self
                        .program
                        .enums
                        .get(&enum_name)
                        .and_then(|vs| vs.iter().position(|v| v == &variant))
                        .unwrap_or(0),
                    other => {
                        return Err(Trap::with_span(
                            TrapKind::Custom,
                            format!("discriminant() unsupported for `{other}`"),
                            span.clone(),
                        ))
                    }
                };
                Ok(Value::Usize(disc))
            }
            Rvalue::ExtractField { base, index } => {
                let val = self.eval_operand(frame_idx, base)?;
                match val {
                    Value::Tuple(mut elems) | Value::Array(mut elems) | Value::Vec(mut elems) => {
                        if *index >= elems.len() {
                            Err(Trap::with_span(
                                TrapKind::OutOfBounds,
                                format!(
                                    "extract index {index} out of bounds (len {})",
                                    elems.len()
                                ),
                                span.clone(),
                            ))
                        } else {
                            Ok(elems.swap_remove(*index))
                        }
                    }
                    Value::Range { start, end } => {
                        let raw = match *index {
                            0 => start,
                            1 => end,
                            other => {
                                return Err(Trap::with_span(
                                    TrapKind::OutOfBounds,
                                    format!("invalid range field index {other}"),
                                    span.clone(),
                                ))
                            }
                        };
                        Ok(int_from_i128(raw, dst_ty))
                    }
                    Value::Option(Some(inner)) => Ok(*inner),
                    Value::Result(Ok(inner)) | Value::Result(Err(inner)) => Ok(*inner),
                    Value::Enum { mut fields, .. } => {
                        if *index >= fields.len() {
                            Err(Trap::with_span(
                                TrapKind::OutOfBounds,
                                format!(
                                    "enum extract index {index} out of bounds (len {})",
                                    fields.len()
                                ),
                                span.clone(),
                            ))
                        } else {
                            Ok(fields.swap_remove(*index))
                        }
                    }
                    other => Err(Trap::with_span(
                        TrapKind::Custom,
                        format!("cannot extract field {index} from `{other}`"),
                        span.clone(),
                    )),
                }
            }
            Rvalue::MatchTest { scrutinee, test } => {
                let val = self.eval_operand(frame_idx, scrutinee)?;
                Ok(Value::Bool(eval_match_test(&val, test)))
            }
        }
    }

    pub(crate) fn alloc_snapshot(&mut self, value: Value) -> PlaceRef {
        let idx = self.snapshots.len();
        self.snapshots.push(value);
        PlaceRef {
            frame_id: 0,
            local: LocalId(idx),
            projections: Vec::new(),
            is_mut: false,
        }
    }

    fn eval_place_to_ref(
        &mut self,
        frame_idx: usize,
        place: &Place,
        is_mut: bool,
    ) -> Result<PlaceRef, Trap> {
        let mut cur_frame_id = self.frames[frame_idx].frame_id;
        let mut cur_local = place.local;
        let mut cur_projs: Vec<RuntimeProj> = Vec::new();
        let mut cur_is_mut = is_mut;

        for proj in &place.projections {
            match proj {
                Projection::Field(name) => cur_projs.push(RuntimeProj::Field(name.clone())),
                Projection::TupleIndex(idx) => cur_projs.push(RuntimeProj::TupleIndex(*idx)),
                Projection::Index(idx_op) => {
                    let idx_val = self.eval_operand(frame_idx, idx_op)?;
                    let idx = value_to_usize(&idx_val, None)?;
                    let cur_ref = PlaceRef {
                        frame_id: cur_frame_id,
                        local: cur_local,
                        projections: cur_projs.clone(),
                        is_mut: false,
                    };
                    let cur_val = self.read_place_ref(&cur_ref)?;
                    if let Value::Slice {
                        backing: Some(backing_pref),
                        offset,
                        len,
                        is_mut: slice_is_mut,
                        ..
                    } = cur_val
                    {
                        if idx >= len {
                            return Err(Trap::new(
                                TrapKind::OutOfBounds,
                                format!("index {idx} out of bounds for slice of length {len}"),
                            ));
                        }
                        if is_mut && !slice_is_mut {
                            return Err(Trap::new(
                                TrapKind::Custom,
                                "cannot mutably index immutable Slice",
                            ));
                        }
                        cur_frame_id = backing_pref.frame_id;
                        cur_local = backing_pref.local;
                        cur_projs = backing_pref.projections.clone();
                        cur_projs.push(RuntimeProj::Index(offset + idx));
                        cur_is_mut = is_mut && backing_pref.is_mut;
                    } else {
                        cur_projs.push(RuntimeProj::Index(idx));
                    }
                }
                Projection::Deref => {
                    let cur_ref = PlaceRef {
                        frame_id: cur_frame_id,
                        local: cur_local,
                        projections: cur_projs.clone(),
                        is_mut: false,
                    };
                    let cur_val = self.read_place_ref(&cur_ref)?;
                    match cur_val {
                        Value::PlaceRef(inner) => {
                            if is_mut && !inner.is_mut {
                                return Err(Trap::new(
                                    TrapKind::Custom,
                                    "cannot mutably dereference immutable Ref",
                                ));
                            }
                            cur_frame_id = inner.frame_id;
                            cur_local = inner.local;
                            cur_projs = inner.projections;
                            cur_is_mut = is_mut && inner.is_mut;
                        }
                        Value::Shared(_) => {
                            if is_mut {
                                return Err(Trap::new(
                                    TrapKind::Custom,
                                    "cannot mutably dereference Shared<T>",
                                ));
                            }
                            cur_projs.push(RuntimeProj::Deref);
                        }
                        other => {
                            return Err(Trap::new(
                                TrapKind::Custom,
                                format!("cannot dereference `{other}`"),
                            ));
                        }
                    }
                }
            }
        }

        Ok(PlaceRef {
            frame_id: cur_frame_id,
            local: cur_local,
            projections: cur_projs,
            is_mut: cur_is_mut,
        })
    }

    pub(crate) fn read_place_ref(&self, pref: &PlaceRef) -> Result<Value, Trap> {
        self.read_place_ref_inner(pref, &pref.projections)
    }

    fn read_place_ref_inner(&self, pref: &PlaceRef, projs: &[RuntimeProj]) -> Result<Value, Trap> {
        let mut cur: &Value = if pref.frame_id == 0 {
            self.snapshots
                .get(pref.local.0)
                .ok_or_else(|| Trap::new(TrapKind::Custom, "invalid snapshot reference"))?
        } else {
            let frame = self
                .frames
                .iter()
                .rev()
                .find(|f| f.frame_id == pref.frame_id)
                .ok_or_else(|| {
                    Trap::new(
                        TrapKind::Custom,
                        format!("dangling reference to frame #{}", pref.frame_id),
                    )
                })?;
            frame.locals.get(pref.local.0).ok_or_else(|| {
                Trap::new(TrapKind::Custom, format!("invalid local {}", pref.local))
            })?
        };

        for (step, proj) in projs.iter().enumerate() {
            match proj {
                RuntimeProj::Field(name) => match cur {
                    Value::Struct { fields, type_name } => {
                        cur = fields.get(name).ok_or_else(|| {
                            Trap::new(
                                TrapKind::Custom,
                                format!("missing field `{name}` on `{type_name}`"),
                            )
                        })?;
                    }
                    Value::Mmio {
                        type_name,
                        base_addr,
                    } => {
                        let volatile =
                            project_mmio_field(&self.program, type_name, *base_addr, name)?;
                        if step + 1 < projs.len() {
                            return Err(Trap::new(
                                TrapKind::Custom,
                                format!("unexpected projection after MMIO field `{name}`"),
                            ));
                        }
                        return Ok(volatile);
                    }
                    other => {
                        return Err(Trap::new(
                            TrapKind::Custom,
                            format!("expected struct or Mmio for field `{name}`, got `{other}`"),
                        ));
                    }
                },
                RuntimeProj::TupleIndex(idx) => {
                    let Value::Tuple(elems) = cur else {
                        return Err(Trap::new(
                            TrapKind::Custom,
                            format!("expected tuple for index {idx}, got `{cur}`"),
                        ));
                    };
                    cur = elems.get(*idx).ok_or_else(|| {
                        Trap::new(
                            TrapKind::OutOfBounds,
                            format!("tuple index {idx} out of bounds (len {})", elems.len()),
                        )
                    })?;
                }
                RuntimeProj::Index(idx) => match cur {
                    Value::Vec(elems) | Value::Array(elems) => {
                        cur = elems.get(*idx).ok_or_else(|| {
                            Trap::new(
                                TrapKind::OutOfBounds,
                                format!("index {idx} out of bounds (len {})", elems.len()),
                            )
                        })?;
                    }
                    Value::Slice {
                        elems,
                        backing: Some(inner_pref),
                        offset,
                        len,
                        ..
                    } => {
                        if *idx >= *len {
                            return Err(Trap::new(
                                TrapKind::OutOfBounds,
                                format!("slice index {idx} out of bounds (len {len})"),
                            ));
                        }
                        let _ = elems;
                        let mut rebased = inner_pref.projections.clone();
                        rebased.push(RuntimeProj::Index(*offset + *idx));
                        rebased.extend_from_slice(&projs[step + 1..]);
                        return self.read_place_ref_inner(inner_pref, &rebased);
                    }
                    Value::Slice { elems, len, .. } => {
                        if *idx >= *len {
                            return Err(Trap::new(
                                TrapKind::OutOfBounds,
                                format!("slice index {idx} out of bounds (len {len})"),
                            ));
                        }
                        cur = elems.get(*idx).ok_or_else(|| {
                            Trap::new(
                                TrapKind::OutOfBounds,
                                format!("slice index {idx} out of bounds"),
                            )
                        })?;
                    }
                    other => {
                        return Err(Trap::new(
                            TrapKind::Custom,
                            format!("cannot index `{other}`"),
                        ));
                    }
                },
                RuntimeProj::Deref => match cur {
                    Value::PlaceRef(inner_pref) => {
                        let mut rebased = inner_pref.projections.clone();
                        rebased.extend_from_slice(&projs[step + 1..]);
                        return self.read_place_ref_inner(inner_pref, &rebased);
                    }
                    Value::Shared(inner) => {
                        cur = inner;
                    }
                    other => {
                        return Err(Trap::new(
                            TrapKind::Custom,
                            format!("cannot deref `{other}`"),
                        ));
                    }
                },
                RuntimeProj::StoreSlot { index, generation } => {
                    let Value::Store { store_id, .. } = cur else {
                        return Err(Trap::new(
                            TrapKind::Custom,
                            format!("expected Store for StoreSlot, got `{cur}`"),
                        ));
                    };
                    cur = cur
                        .store_get(*store_id, *index, *generation)
                        .ok_or_else(|| {
                            Trap::new(
                                TrapKind::Custom,
                                format!("invalid or stale store slot {index}@{generation}"),
                            )
                        })?;
                }
            }
        }

        Ok(cur.clone())
    }

    pub(crate) fn write_place_ref(&mut self, pref: &PlaceRef, value: Value) -> Result<(), Trap> {
        self.mutate_place_ref(pref, |slot| {
            *slot = value;
            Ok(())
        })
    }

    pub(crate) fn mutate_place_ref<R>(
        &mut self,
        pref: &PlaceRef,
        f: impl FnOnce(&mut Value) -> Result<R, Trap>,
    ) -> Result<R, Trap> {
        if !pref.is_mut {
            return Err(Trap::new(
                TrapKind::Custom,
                "cannot mutate through immutable PlaceRef",
            ));
        }
        self.mutate_place_ref_inner(pref, &pref.projections, f)
    }

    fn mutate_place_ref_inner<R>(
        &mut self,
        pref: &PlaceRef,
        projs: &[RuntimeProj],
        f: impl FnOnce(&mut Value) -> Result<R, Trap>,
    ) -> Result<R, Trap> {
        if pref.frame_id == 0 {
            return Err(Trap::new(
                TrapKind::Custom,
                "cannot mutate read-only snapshot",
            ));
        }
        let frame_pos = self
            .frames
            .iter()
            .rposition(|fr| fr.frame_id == pref.frame_id)
            .ok_or_else(|| {
                Trap::new(
                    TrapKind::Custom,
                    format!("dangling mutable reference to frame #{}", pref.frame_id),
                )
            })?;

        let mut redirect: Option<(PlaceRef, Vec<RuntimeProj>)> = None;
        {
            let mut cur: &mut Value = self.frames[frame_pos]
                .locals
                .get_mut(pref.local.0)
                .ok_or_else(|| {
                    Trap::new(TrapKind::Custom, format!("invalid local {}", pref.local))
                })?;

            for (step, proj) in projs.iter().enumerate() {
                match proj {
                    RuntimeProj::Field(name) => {
                        let Value::Struct { fields, type_name } = cur else {
                            return Err(Trap::new(
                                TrapKind::Custom,
                                format!("expected struct for field `{name}`, got `{cur}`"),
                            ));
                        };
                        cur = fields.get_mut(name).ok_or_else(|| {
                            Trap::new(
                                TrapKind::Custom,
                                format!("missing field `{name}` on `{type_name}`"),
                            )
                        })?;
                    }
                    RuntimeProj::TupleIndex(idx) => {
                        let Value::Tuple(elems) = cur else {
                            return Err(Trap::new(
                                TrapKind::Custom,
                                format!("expected tuple for index {idx}, got `{cur}`"),
                            ));
                        };
                        let len = elems.len();
                        cur = elems.get_mut(*idx).ok_or_else(|| {
                            Trap::new(
                                TrapKind::OutOfBounds,
                                format!("tuple index {idx} out of bounds (len {len})"),
                            )
                        })?;
                    }
                    RuntimeProj::Index(idx) => match cur {
                        Value::Vec(elems) | Value::Array(elems) => {
                            let len = elems.len();
                            cur = elems.get_mut(*idx).ok_or_else(|| {
                                Trap::new(
                                    TrapKind::OutOfBounds,
                                    format!("index {idx} out of bounds (len {len})"),
                                )
                            })?;
                        }
                        Value::Slice {
                            backing: Some(inner_pref),
                            offset,
                            len,
                            is_mut,
                            ..
                        } => {
                            if !*is_mut {
                                return Err(Trap::new(
                                    TrapKind::Custom,
                                    "cannot mutate immutable Slice",
                                ));
                            }
                            if *idx >= *len {
                                return Err(Trap::new(
                                    TrapKind::OutOfBounds,
                                    format!("slice index {idx} out of bounds (len {len})"),
                                ));
                            }
                            let mut rebased = inner_pref.projections.clone();
                            rebased.push(RuntimeProj::Index(*offset + *idx));
                            rebased.extend_from_slice(&projs[step + 1..]);
                            redirect = Some(((**inner_pref).clone(), rebased));
                            break;
                        }
                        Value::Slice {
                            elems, is_mut, len, ..
                        } => {
                            if !*is_mut {
                                return Err(Trap::new(
                                    TrapKind::Custom,
                                    "cannot mutate immutable Slice",
                                ));
                            }
                            if *idx >= *len {
                                return Err(Trap::new(
                                    TrapKind::OutOfBounds,
                                    format!("slice index {idx} out of bounds (len {len})"),
                                ));
                            }
                            cur = elems.get_mut(*idx).ok_or_else(|| {
                                Trap::new(
                                    TrapKind::OutOfBounds,
                                    format!("slice index {idx} out of bounds"),
                                )
                            })?;
                        }
                        other => {
                            return Err(Trap::new(
                                TrapKind::Custom,
                                format!("cannot mutably index `{other}`"),
                            ));
                        }
                    },
                    RuntimeProj::Deref => {
                        let Value::PlaceRef(inner_pref) = cur else {
                            return Err(Trap::new(
                                TrapKind::Custom,
                                format!("cannot mutably deref `{cur}`"),
                            ));
                        };
                        if !inner_pref.is_mut {
                            return Err(Trap::new(
                                TrapKind::Custom,
                                "cannot mutate through immutable Ref",
                            ));
                        }
                        let mut rebased = inner_pref.projections.clone();
                        rebased.extend_from_slice(&projs[step + 1..]);
                        redirect = Some((inner_pref.clone(), rebased));
                        break;
                    }
                    RuntimeProj::StoreSlot { index, generation } => {
                        let Value::Store { store_id, .. } = cur else {
                            return Err(Trap::new(
                                TrapKind::Custom,
                                format!("expected Store for StoreSlot, got `{cur}`"),
                            ));
                        };
                        let sid = *store_id;
                        cur = cur.store_get_mut(sid, *index, *generation).ok_or_else(|| {
                            Trap::new(
                                TrapKind::Custom,
                                format!("invalid or stale store slot {index}@{generation}"),
                            )
                        })?;
                    }
                }
            }

            if redirect.is_none() {
                return f(cur);
            }
        }

        let (inner_pref, rebased) = redirect.expect("redirect checked above");
        self.mutate_place_ref_inner(&inner_pref, &rebased, f)
    }

    pub(crate) fn materialize_slice(&self, val: &Value) -> Result<Vec<Value>, Trap> {
        match val {
            Value::Array(elems) | Value::Vec(elems) => Ok(elems.clone()),
            Value::Slice {
                elems,
                backing: Some(pref),
                offset,
                len,
                ..
            } => {
                if let Ok(backing_val) = self.read_place_ref(pref) {
                    let backing_elems = self.materialize_slice(&backing_val)?;
                    let end = offset.saturating_add(*len);
                    if end > backing_elems.len() {
                        return Err(Trap::new(
                            TrapKind::OutOfBounds,
                            format!(
                                "slice range {offset}..{end} out of bounds (len {})",
                                backing_elems.len()
                            ),
                        ));
                    }
                    Ok(backing_elems[*offset..end].to_vec())
                } else {
                    Ok(elems.clone())
                }
            }
            Value::Slice { elems, .. } => Ok(elems.clone()),
            other => Err(Trap::new(
                TrapKind::Custom,
                format!("expected Slice/Array/Vec, got `{other}`"),
            )),
        }
    }

    pub(crate) fn prepare_for_structural_eq(&self, val: &Value) -> Result<Value, Trap> {
        Ok(match val {
            Value::PlaceRef(pref) if !pref.is_mut => {
                let inner = self.read_place_ref(pref)?;
                self.prepare_for_structural_eq(&inner)?
            }
            Value::Slice { is_mut: false, .. } => {
                let elems = self.materialize_slice(val)?;
                let mut prepped = Vec::with_capacity(elems.len());
                for e in &elems {
                    prepped.push(self.prepare_for_structural_eq(e)?);
                }
                Value::slice_from_vec(prepped)
            }
            Value::Tuple(vs) => Value::Tuple(
                vs.iter()
                    .map(|v| self.prepare_for_structural_eq(v))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Value::Array(vs) => Value::Array(
                vs.iter()
                    .map(|v| self.prepare_for_structural_eq(v))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Value::Vec(vs) => Value::Vec(
                vs.iter()
                    .map(|v| self.prepare_for_structural_eq(v))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Value::Struct { type_name, fields } => {
                let mut out = BTreeMap::new();
                for (k, v) in fields {
                    out.insert(k.clone(), self.prepare_for_structural_eq(v)?);
                }
                Value::Struct {
                    type_name: type_name.clone(),
                    fields: out,
                }
            }
            Value::Enum {
                enum_name,
                variant,
                fields,
            } => Value::Enum {
                enum_name: enum_name.clone(),
                variant: variant.clone(),
                fields: fields
                    .iter()
                    .map(|v| self.prepare_for_structural_eq(v))
                    .collect::<Result<Vec<_>, _>>()?,
            },
            Value::Option(Some(v)) => {
                Value::Option(Some(Box::new(self.prepare_for_structural_eq(v)?)))
            }
            Value::Result(Ok(v)) => Value::Result(Ok(Box::new(self.prepare_for_structural_eq(v)?))),
            Value::Result(Err(v)) => {
                Value::Result(Err(Box::new(self.prepare_for_structural_eq(v)?)))
            }
            Value::Map(entries) => {
                let mut out = Vec::with_capacity(entries.len());
                for (k, v) in entries {
                    out.push((
                        self.prepare_for_structural_eq(k)?,
                        self.prepare_for_structural_eq(v)?,
                    ));
                }
                Value::Map(out)
            }
            Value::Shared(v) => Value::Shared(Box::new(self.prepare_for_structural_eq(v)?)),
            other => other.clone(),
        })
    }

    fn eval_binary(
        &self,
        op: BinaryOp,
        lhs: Value,
        rhs: Value,
        span: &Span,
    ) -> Result<Value, Trap> {
        match op {
            BinaryOp::Add => eval_checked_add(&lhs, &rhs, span),
            BinaryOp::Sub => eval_checked_sub(&lhs, &rhs, span),
            BinaryOp::Mul => eval_checked_mul(&lhs, &rhs, span),
            BinaryOp::Div => eval_checked_div(&lhs, &rhs, span),
            BinaryOp::Rem => eval_checked_rem(&lhs, &rhs, span),
            BinaryOp::Shl => eval_checked_shl(&lhs, &rhs, span),
            BinaryOp::Shr => eval_checked_shr(&lhs, &rhs, span),
            BinaryOp::BitOr => eval_bitwise(&lhs, &rhs, BitOp::Or, span),
            BinaryOp::BitXor => eval_bitwise(&lhs, &rhs, BitOp::Xor, span),
            BinaryOp::BitAnd => eval_bitwise(&lhs, &rhs, BitOp::And, span),
            BinaryOp::And => match (lhs, rhs) {
                (Value::Bool(a), Value::Bool(b)) => Ok(Value::Bool(a && b)),
                _ => Err(Trap::with_span(
                    TrapKind::Custom,
                    "&& requires bool",
                    span.clone(),
                )),
            },
            BinaryOp::Or => match (lhs, rhs) {
                (Value::Bool(a), Value::Bool(b)) => Ok(Value::Bool(a || b)),
                _ => Err(Trap::with_span(
                    TrapKind::Custom,
                    "|| requires bool",
                    span.clone(),
                )),
            },
            BinaryOp::Eq | BinaryOp::Ne => {
                let l = self.prepare_for_structural_eq(&lhs)?;
                let r = self.prepare_for_structural_eq(&rhs)?;
                let eq = interp_structural_eq(&l, &r).ok_or_else(|| {
                    Trap::with_span(
                        TrapKind::Custom,
                        format!("structural equality undefined for `{l}` and `{r}`"),
                        span.clone(),
                    )
                })?;
                Ok(Value::Bool(if op == BinaryOp::Eq { eq } else { !eq }))
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                eval_cmp(op, &lhs, &rhs, span)
            }
            BinaryOp::Range => {
                let start = value_to_i128(&lhs, Some(span))?;
                let end = value_to_i128(&rhs, Some(span))?;
                Ok(Value::Range { start, end })
            }
        }
    }
}

fn extract_signal_id(val: Option<&Value>, op: &str, span: &Span) -> Result<(usize, u64), Trap> {
    match val {
        Some(Value::Signal { id, generation, .. }) => Ok((*id, *generation)),
        other => Err(Trap::with_span(
            TrapKind::Custom,
            format!("{op} expected Signal, got {other:?}"),
            span.clone(),
        )),
    }
}

fn extract_fail_outcome(outcome: &EvalOutcome) -> Option<Value> {
    match outcome {
        EvalOutcome::Fail(err) => Some(err.clone()),
        EvalOutcome::Return(Value::Result(Err(err))) => Some((**err).clone()),
        EvalOutcome::Return(_) => None,
    }
}

fn io_err_to_value(err: &std::io::Error) -> Value {
    let variant = match err.kind() {
        std::io::ErrorKind::NotFound => "NotFound",
        std::io::ErrorKind::PermissionDenied => "PermissionDenied",
        std::io::ErrorKind::AlreadyExists => "AlreadyExists",
        std::io::ErrorKind::InvalidInput => "InvalidInput",
        _ => "Other",
    };
    Value::Enum {
        enum_name: "IoErr".to_string(),
        variant: variant.to_string(),
        fields: Vec::new(),
    }
}

fn wrap_clause_trap(mut trap: Trap, target_kind: TrapKind) -> Trap {
    if matches!(
        trap.kind,
        TrapKind::Overflow | TrapKind::DivByZero | TrapKind::ShiftOverflow | TrapKind::OutOfBounds
    ) {
        trap.kind = target_kind;
    }
    trap
}

fn wrap_array_for_ty(vals: Vec<Value>, dst_ty: Option<&Ty>) -> Value {
    match dst_ty {
        Some(Ty::Named { name, .. }) if name == "Vec" => Value::Vec(vals),
        Some(Ty::Named { name, .. }) if name == "Slice" || name == "StaticSlice" => {
            Value::slice_from_vec(vals)
        }
        Some(Ty::Named { name, .. }) if name == "MutSlice" => Value::Slice {
            len: vals.len(),
            elems: vals,
            is_mut: true,
            backing: None,
            offset: 0,
        },
        _ => Value::Array(vals),
    }
}

fn value_type_head_name(v: &Value) -> String {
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
        Value::Tuple(_) => "Tuple".into(),
        Value::Array(_) => "Array".into(),
        Value::Struct { type_name, .. } => type_name.clone(),
        Value::Enum { enum_name, .. } => enum_name.clone(),
        Value::Option(_) => "Option".into(),
        Value::Result(_) => "Result".into(),
        Value::Vec(_) => "Vec".into(),
        Value::StringBuilder(_) => "StringBuilder".into(),
        Value::Map(_) => "Map".into(),
        Value::Slice { is_mut, .. } => {
            if *is_mut {
                "MutSlice".into()
            } else {
                "Slice".into()
            }
        }
        Value::Shared(_) => "Shared".into(),
        Value::Store { .. } => "Store".into(),
        Value::Handle { .. } => "Handle".into(),
        Value::Signal { .. } => "Signal".into(),
        Value::View(_) => "View".into(),
        Value::Atomic(_) => "Atomic".into(),
        Value::Mmio { .. } => "Mmio".into(),
        Value::Volatile { .. } => "Volatile".into(),
        Value::Closure { .. } => "fn".into(),
        Value::PlaceRef(p) => {
            if p.is_mut {
                "MutRef".into()
            } else {
                "Ref".into()
            }
        }
        Value::Range { .. } => "Range".into(),
    }
}

fn rebase_place_ref(
    pref: PlaceRef,
    cur_frame_id: usize,
    func: &MirFn,
    inout_targets: &[Option<PlaceRef>],
) -> PlaceRef {
    if pref.frame_id != cur_frame_id {
        return pref;
    }
    for (param, target_opt) in func.params.iter().zip(inout_targets.iter()) {
        if param.local == pref.local {
            if let Some(caller_pref) = target_opt {
                let mut projections = caller_pref.projections.clone();
                projections.extend(pref.projections);
                return PlaceRef {
                    frame_id: caller_pref.frame_id,
                    local: caller_pref.local,
                    projections,
                    is_mut: pref.is_mut && caller_pref.is_mut,
                };
            }
        }
    }
    pref
}

fn rebase_return_place_refs(
    val: Value,
    cur_frame_id: usize,
    func: &MirFn,
    inout_targets: &[Option<PlaceRef>],
) -> Value {
    match val {
        Value::PlaceRef(pref) => {
            Value::PlaceRef(rebase_place_ref(pref, cur_frame_id, func, inout_targets))
        }
        Value::Slice {
            elems,
            is_mut,
            backing,
            offset,
            len,
        } => Value::Slice {
            elems: elems
                .into_iter()
                .map(|e| rebase_return_place_refs(e, cur_frame_id, func, inout_targets))
                .collect(),
            is_mut,
            backing: backing
                .map(|b| Box::new(rebase_place_ref(*b, cur_frame_id, func, inout_targets))),
            offset,
            len,
        },
        Value::Option(Some(inner)) => Value::Option(Some(Box::new(rebase_return_place_refs(
            *inner,
            cur_frame_id,
            func,
            inout_targets,
        )))),
        Value::Result(Ok(inner)) => Value::Result(Ok(Box::new(rebase_return_place_refs(
            *inner,
            cur_frame_id,
            func,
            inout_targets,
        )))),
        Value::Result(Err(inner)) => Value::Result(Err(Box::new(rebase_return_place_refs(
            *inner,
            cur_frame_id,
            func,
            inout_targets,
        )))),
        Value::Tuple(vs) => Value::Tuple(
            vs.into_iter()
                .map(|v| rebase_return_place_refs(v, cur_frame_id, func, inout_targets))
                .collect(),
        ),
        Value::Array(vs) => Value::Array(
            vs.into_iter()
                .map(|v| rebase_return_place_refs(v, cur_frame_id, func, inout_targets))
                .collect(),
        ),
        Value::Vec(vs) => Value::Vec(
            vs.into_iter()
                .map(|v| rebase_return_place_refs(v, cur_frame_id, func, inout_targets))
                .collect(),
        ),
        Value::Struct { type_name, fields } => Value::Struct {
            type_name,
            fields: fields
                .into_iter()
                .map(|(k, v)| {
                    (
                        k,
                        rebase_return_place_refs(v, cur_frame_id, func, inout_targets),
                    )
                })
                .collect(),
        },
        Value::Enum {
            enum_name,
            variant,
            fields,
        } => Value::Enum {
            enum_name,
            variant,
            fields: fields
                .into_iter()
                .map(|v| rebase_return_place_refs(v, cur_frame_id, func, inout_targets))
                .collect(),
        },
        Value::Map(entries) => Value::Map(
            entries
                .into_iter()
                .map(|(k, v)| {
                    (
                        rebase_return_place_refs(k, cur_frame_id, func, inout_targets),
                        rebase_return_place_refs(v, cur_frame_id, func, inout_targets),
                    )
                })
                .collect(),
        ),
        Value::Shared(inner) => Value::Shared(Box::new(rebase_return_place_refs(
            *inner,
            cur_frame_id,
            func,
            inout_targets,
        ))),
        other => other,
    }
}

fn interp_eq_slice(a: &[Value], b: &[Value]) -> Option<bool> {
    if a.len() != b.len() {
        return Some(false);
    }
    for (va, vb) in a.iter().zip(b.iter()) {
        if !interp_structural_eq(va, vb)? {
            return Some(false);
        }
    }
    Some(true)
}

fn interp_structural_eq(a: &Value, b: &Value) -> Option<bool> {
    match (a, b) {
        (
            Value::Array(ea),
            Value::Slice {
                elems: eb,
                is_mut: false,
                backing: None,
                ..
            },
        )
        | (
            Value::Slice {
                elems: ea,
                is_mut: false,
                backing: None,
                ..
            },
            Value::Array(eb),
        ) => interp_eq_slice(ea, eb),
        (Value::Tuple(ea), Value::Tuple(eb))
        | (Value::Array(ea), Value::Array(eb))
        | (Value::Vec(ea), Value::Vec(eb)) => interp_eq_slice(ea, eb),
        (
            Value::Slice {
                elems: ea,
                is_mut: false,
                backing: None,
                ..
            },
            Value::Slice {
                elems: eb,
                is_mut: false,
                backing: None,
                ..
            },
        ) => interp_eq_slice(ea, eb),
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
                if !interp_structural_eq(va, vb)? {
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
            interp_eq_slice(fa, fb)
        }
        (Value::Option(oa), Value::Option(ob)) => match (oa, ob) {
            (None, None) => Some(true),
            (Some(va), Some(vb)) => interp_structural_eq(va, vb),
            _ => Some(false),
        },
        (Value::Result(ra), Value::Result(rb)) => match (ra, rb) {
            (Ok(va), Ok(vb)) | (Err(va), Err(vb)) => interp_structural_eq(va, vb),
            _ => Some(false),
        },
        (Value::Shared(sa), Value::Shared(sb)) => interp_structural_eq(sa, sb),
        _ => a.structural_eq(b),
    }
}

fn parse_trap_kind(kind: &str) -> TrapKind {
    match kind {
        "Overflow" => TrapKind::Overflow,
        "DivByZero" => TrapKind::DivByZero,
        "ShiftOverflow" => TrapKind::ShiftOverflow,
        "OutOfBounds" => TrapKind::OutOfBounds,
        "ContractViolation" => TrapKind::ContractViolation,
        "InvariantViolation" => TrapKind::InvariantViolation,
        "AssertionFailed" => TrapKind::AssertionFailed,
        "InvalidSignal" => TrapKind::InvalidSignal,
        "StepLimitExceeded" => TrapKind::StepLimitExceeded,
        "UnboundCapability" => TrapKind::UnboundCapability,
        _ => TrapKind::Custom,
    }
}

fn eval_const(c: &MirConst) -> Value {
    match c {
        MirConst::Unit => Value::Unit,
        MirConst::Bool(b) => Value::Bool(*b),
        MirConst::Char(ch) => Value::Char(*ch),
        MirConst::Int(v, ty) => int_from_i128(*v, Some(ty)),
        MirConst::Float(v, ty) => match ty {
            Ty::Prim(PrimTy::F32) => Value::F32(*v as f32),
            _ => Value::F64(*v),
        },
        MirConst::Str(s) => Value::Str(s.clone()),
        MirConst::FnRef(fn_id) => Value::Closure {
            fn_id: *fn_id,
            captures: Vec::new(),
        },
    }
}

fn eval_unary(op: UnaryOp, val: Value, span: &Span) -> Result<Value, Trap> {
    let overflow = || Trap::with_span(TrapKind::Overflow, "unary negation overflow", span.clone());
    match op {
        UnaryOp::Neg => Ok(match val {
            Value::I8(x) => Value::I8(x.checked_neg().ok_or_else(overflow)?),
            Value::I16(x) => Value::I16(x.checked_neg().ok_or_else(overflow)?),
            Value::I32(x) => Value::I32(x.checked_neg().ok_or_else(overflow)?),
            Value::I64(x) => Value::I64(x.checked_neg().ok_or_else(overflow)?),
            Value::Isize(x) => Value::Isize(x.checked_neg().ok_or_else(overflow)?),
            Value::F32(x) => Value::F32(-x),
            Value::F64(x) => Value::F64(-x),
            other => {
                return Err(Trap::with_span(
                    TrapKind::Custom,
                    format!("cannot negate `{other}`"),
                    span.clone(),
                ))
            }
        }),
        UnaryOp::Not => Ok(match val {
            Value::Bool(b) => Value::Bool(!b),
            Value::I8(x) => Value::I8(!x),
            Value::I16(x) => Value::I16(!x),
            Value::I32(x) => Value::I32(!x),
            Value::I64(x) => Value::I64(!x),
            Value::Isize(x) => Value::Isize(!x),
            Value::U8(x) => Value::U8(!x),
            Value::U16(x) => Value::U16(!x),
            Value::U32(x) => Value::U32(!x),
            Value::U64(x) => Value::U64(!x),
            Value::Usize(x) => Value::Usize(!x),
            other => {
                return Err(Trap::with_span(
                    TrapKind::Custom,
                    format!("cannot apply `!` to `{other}`"),
                    span.clone(),
                ))
            }
        }),
    }
}

fn eval_checked_sub(lhs: &Value, rhs: &Value, span: &Span) -> Result<Value, Trap> {
    let overflow = || {
        Trap::with_span(
            TrapKind::Overflow,
            "integer subtraction overflow",
            span.clone(),
        )
    };
    Ok(match (lhs, rhs) {
        (Value::I8(a), Value::I8(b)) => Value::I8(a.checked_sub(*b).ok_or_else(overflow)?),
        (Value::I16(a), Value::I16(b)) => Value::I16(a.checked_sub(*b).ok_or_else(overflow)?),
        (Value::I32(a), Value::I32(b)) => Value::I32(a.checked_sub(*b).ok_or_else(overflow)?),
        (Value::I64(a), Value::I64(b)) => Value::I64(a.checked_sub(*b).ok_or_else(overflow)?),
        (Value::Isize(a), Value::Isize(b)) => Value::Isize(a.checked_sub(*b).ok_or_else(overflow)?),
        (Value::U8(a), Value::U8(b)) => Value::U8(a.checked_sub(*b).ok_or_else(overflow)?),
        (Value::U16(a), Value::U16(b)) => Value::U16(a.checked_sub(*b).ok_or_else(overflow)?),
        (Value::U32(a), Value::U32(b)) => Value::U32(a.checked_sub(*b).ok_or_else(overflow)?),
        (Value::U64(a), Value::U64(b)) => Value::U64(a.checked_sub(*b).ok_or_else(overflow)?),
        (Value::Usize(a), Value::Usize(b)) => Value::Usize(a.checked_sub(*b).ok_or_else(overflow)?),
        (Value::F32(a), Value::F32(b)) => Value::F32(a - b),
        (Value::F64(a), Value::F64(b)) => Value::F64(a - b),
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("cannot subtract `{lhs}` and `{rhs}`"),
                span.clone(),
            ))
        }
    })
}

fn eval_checked_mul(lhs: &Value, rhs: &Value, span: &Span) -> Result<Value, Trap> {
    let overflow = || {
        Trap::with_span(
            TrapKind::Overflow,
            "integer multiplication overflow",
            span.clone(),
        )
    };
    Ok(match (lhs, rhs) {
        (Value::I8(a), Value::I8(b)) => Value::I8(a.checked_mul(*b).ok_or_else(overflow)?),
        (Value::I16(a), Value::I16(b)) => Value::I16(a.checked_mul(*b).ok_or_else(overflow)?),
        (Value::I32(a), Value::I32(b)) => Value::I32(a.checked_mul(*b).ok_or_else(overflow)?),
        (Value::I64(a), Value::I64(b)) => Value::I64(a.checked_mul(*b).ok_or_else(overflow)?),
        (Value::Isize(a), Value::Isize(b)) => Value::Isize(a.checked_mul(*b).ok_or_else(overflow)?),
        (Value::U8(a), Value::U8(b)) => Value::U8(a.checked_mul(*b).ok_or_else(overflow)?),
        (Value::U16(a), Value::U16(b)) => Value::U16(a.checked_mul(*b).ok_or_else(overflow)?),
        (Value::U32(a), Value::U32(b)) => Value::U32(a.checked_mul(*b).ok_or_else(overflow)?),
        (Value::U64(a), Value::U64(b)) => Value::U64(a.checked_mul(*b).ok_or_else(overflow)?),
        (Value::Usize(a), Value::Usize(b)) => Value::Usize(a.checked_mul(*b).ok_or_else(overflow)?),
        (Value::F32(a), Value::F32(b)) => Value::F32(a * b),
        (Value::F64(a), Value::F64(b)) => Value::F64(a * b),
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("cannot multiply `{lhs}` and `{rhs}`"),
                span.clone(),
            ))
        }
    })
}

fn eval_checked_div(lhs: &Value, rhs: &Value, span: &Span) -> Result<Value, Trap> {
    let div0 = || Trap::with_span(TrapKind::DivByZero, "division by zero", span.clone());
    let overflow = || {
        Trap::with_span(
            TrapKind::Overflow,
            "integer division overflow",
            span.clone(),
        )
    };
    macro_rules! div_int {
        ($a:expr, $b:expr, $wrap:ident) => {{
            if *$b == 0 {
                return Err(div0());
            }
            $wrap($a.checked_div(*$b).ok_or_else(overflow)?)
        }};
    }
    Ok(match (lhs, rhs) {
        (Value::I8(a), Value::I8(b)) => div_int!(a, b, i8_v),
        (Value::I16(a), Value::I16(b)) => div_int!(a, b, i16_v),
        (Value::I32(a), Value::I32(b)) => div_int!(a, b, i32_v),
        (Value::I64(a), Value::I64(b)) => div_int!(a, b, i64_v),
        (Value::Isize(a), Value::Isize(b)) => div_int!(a, b, isize_v),
        (Value::U8(a), Value::U8(b)) => div_int!(a, b, u8_v),
        (Value::U16(a), Value::U16(b)) => div_int!(a, b, u16_v),
        (Value::U32(a), Value::U32(b)) => div_int!(a, b, u32_v),
        (Value::U64(a), Value::U64(b)) => div_int!(a, b, u64_v),
        (Value::Usize(a), Value::Usize(b)) => div_int!(a, b, usize_v),
        (Value::F32(a), Value::F32(b)) => Value::F32(a / b),
        (Value::F64(a), Value::F64(b)) => Value::F64(a / b),
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("cannot divide `{lhs}` and `{rhs}`"),
                span.clone(),
            ))
        }
    })
}

fn eval_checked_rem(lhs: &Value, rhs: &Value, span: &Span) -> Result<Value, Trap> {
    let div0 = || Trap::with_span(TrapKind::DivByZero, "remainder by zero", span.clone());
    let overflow = || {
        Trap::with_span(
            TrapKind::Overflow,
            "integer remainder overflow",
            span.clone(),
        )
    };
    macro_rules! rem_int {
        ($a:expr, $b:expr, $wrap:ident) => {{
            if *$b == 0 {
                return Err(div0());
            }
            $wrap($a.checked_rem(*$b).ok_or_else(overflow)?)
        }};
    }
    Ok(match (lhs, rhs) {
        (Value::I8(a), Value::I8(b)) => rem_int!(a, b, i8_v),
        (Value::I16(a), Value::I16(b)) => rem_int!(a, b, i16_v),
        (Value::I32(a), Value::I32(b)) => rem_int!(a, b, i32_v),
        (Value::I64(a), Value::I64(b)) => rem_int!(a, b, i64_v),
        (Value::Isize(a), Value::Isize(b)) => rem_int!(a, b, isize_v),
        (Value::U8(a), Value::U8(b)) => rem_int!(a, b, u8_v),
        (Value::U16(a), Value::U16(b)) => rem_int!(a, b, u16_v),
        (Value::U32(a), Value::U32(b)) => rem_int!(a, b, u32_v),
        (Value::U64(a), Value::U64(b)) => rem_int!(a, b, u64_v),
        (Value::Usize(a), Value::Usize(b)) => rem_int!(a, b, usize_v),
        (Value::F32(a), Value::F32(b)) => Value::F32(a % b),
        (Value::F64(a), Value::F64(b)) => Value::F64(a % b),
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("cannot take remainder of `{lhs}` and `{rhs}`"),
                span.clone(),
            ))
        }
    })
}

fn shift_amount(rhs: &Value, span: &Span) -> Result<u32, Trap> {
    let raw = value_to_i128(rhs, Some(span))?;
    u32::try_from(raw).map_err(|_| {
        Trap::with_span(
            TrapKind::ShiftOverflow,
            format!("invalid shift amount {raw}"),
            span.clone(),
        )
    })
}

fn eval_checked_shl(lhs: &Value, rhs: &Value, span: &Span) -> Result<Value, Trap> {
    let shift = shift_amount(rhs, span)?;
    let sov = || {
        Trap::with_span(
            TrapKind::ShiftOverflow,
            format!("shift left overflow by {shift}"),
            span.clone(),
        )
    };
    Ok(match lhs {
        Value::I8(a) => Value::I8(a.checked_shl(shift).ok_or_else(sov)?),
        Value::I16(a) => Value::I16(a.checked_shl(shift).ok_or_else(sov)?),
        Value::I32(a) => Value::I32(a.checked_shl(shift).ok_or_else(sov)?),
        Value::I64(a) => Value::I64(a.checked_shl(shift).ok_or_else(sov)?),
        Value::Isize(a) => Value::Isize(a.checked_shl(shift).ok_or_else(sov)?),
        Value::U8(a) => Value::U8(a.checked_shl(shift).ok_or_else(sov)?),
        Value::U16(a) => Value::U16(a.checked_shl(shift).ok_or_else(sov)?),
        Value::U32(a) => Value::U32(a.checked_shl(shift).ok_or_else(sov)?),
        Value::U64(a) => Value::U64(a.checked_shl(shift).ok_or_else(sov)?),
        Value::Usize(a) => Value::Usize(a.checked_shl(shift).ok_or_else(sov)?),
        other => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("cannot shift `{other}`"),
                span.clone(),
            ))
        }
    })
}

fn eval_checked_shr(lhs: &Value, rhs: &Value, span: &Span) -> Result<Value, Trap> {
    let shift = shift_amount(rhs, span)?;
    let sov = || {
        Trap::with_span(
            TrapKind::ShiftOverflow,
            format!("shift right overflow by {shift}"),
            span.clone(),
        )
    };
    Ok(match lhs {
        Value::I8(a) => Value::I8(a.checked_shr(shift).ok_or_else(sov)?),
        Value::I16(a) => Value::I16(a.checked_shr(shift).ok_or_else(sov)?),
        Value::I32(a) => Value::I32(a.checked_shr(shift).ok_or_else(sov)?),
        Value::I64(a) => Value::I64(a.checked_shr(shift).ok_or_else(sov)?),
        Value::Isize(a) => Value::Isize(a.checked_shr(shift).ok_or_else(sov)?),
        Value::U8(a) => Value::U8(a.checked_shr(shift).ok_or_else(sov)?),
        Value::U16(a) => Value::U16(a.checked_shr(shift).ok_or_else(sov)?),
        Value::U32(a) => Value::U32(a.checked_shr(shift).ok_or_else(sov)?),
        Value::U64(a) => Value::U64(a.checked_shr(shift).ok_or_else(sov)?),
        Value::Usize(a) => Value::Usize(a.checked_shr(shift).ok_or_else(sov)?),
        other => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("cannot shift `{other}`"),
                span.clone(),
            ))
        }
    })
}

#[derive(Clone, Copy)]
enum BitOp {
    Or,
    Xor,
    And,
}

fn eval_bitwise(lhs: &Value, rhs: &Value, op: BitOp, span: &Span) -> Result<Value, Trap> {
    macro_rules! bw {
        ($a:expr, $b:expr, $wrap:ident) => {
            match op {
                BitOp::Or => $wrap($a | $b),
                BitOp::Xor => $wrap($a ^ $b),
                BitOp::And => $wrap($a & $b),
            }
        };
    }
    Ok(match (lhs, rhs) {
        (Value::I8(a), Value::I8(b)) => bw!(a, b, i8_v),
        (Value::I16(a), Value::I16(b)) => bw!(a, b, i16_v),
        (Value::I32(a), Value::I32(b)) => bw!(a, b, i32_v),
        (Value::I64(a), Value::I64(b)) => bw!(a, b, i64_v),
        (Value::Isize(a), Value::Isize(b)) => bw!(a, b, isize_v),
        (Value::U8(a), Value::U8(b)) => bw!(a, b, u8_v),
        (Value::U16(a), Value::U16(b)) => bw!(a, b, u16_v),
        (Value::U32(a), Value::U32(b)) => bw!(a, b, u32_v),
        (Value::U64(a), Value::U64(b)) => bw!(a, b, u64_v),
        (Value::Usize(a), Value::Usize(b)) => bw!(a, b, usize_v),
        (Value::Bool(a), Value::Bool(b)) => match op {
            BitOp::Or => Value::Bool(*a || *b),
            BitOp::Xor => Value::Bool(*a ^ *b),
            BitOp::And => Value::Bool(*a && *b),
        },
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("bitwise type mismatch: `{lhs}` and `{rhs}`"),
                span.clone(),
            ))
        }
    })
}

fn eval_cmp(op: BinaryOp, lhs: &Value, rhs: &Value, span: &Span) -> Result<Value, Trap> {
    let ord = match (lhs, rhs) {
        (Value::I8(a), Value::I8(b)) => a.partial_cmp(b),
        (Value::I16(a), Value::I16(b)) => a.partial_cmp(b),
        (Value::I32(a), Value::I32(b)) => a.partial_cmp(b),
        (Value::I64(a), Value::I64(b)) => a.partial_cmp(b),
        (Value::Isize(a), Value::Isize(b)) => a.partial_cmp(b),
        (Value::U8(a), Value::U8(b)) => a.partial_cmp(b),
        (Value::U16(a), Value::U16(b)) => a.partial_cmp(b),
        (Value::U32(a), Value::U32(b)) => a.partial_cmp(b),
        (Value::U64(a), Value::U64(b)) => a.partial_cmp(b),
        (Value::Usize(a), Value::Usize(b)) => a.partial_cmp(b),
        (Value::F32(a), Value::F32(b)) => a.partial_cmp(b),
        (Value::F64(a), Value::F64(b)) => a.partial_cmp(b),
        (Value::Char(a), Value::Char(b)) => a.partial_cmp(b),
        (Value::Str(a), Value::Str(b)) => a.partial_cmp(b),
        _ => {
            return Err(Trap::with_span(
                TrapKind::Custom,
                format!("cannot compare `{lhs}` and `{rhs}`"),
                span.clone(),
            ))
        }
    };
    let b = matches!(
        (op, ord),
        (BinaryOp::Lt, Some(std::cmp::Ordering::Less))
            | (
                BinaryOp::Le,
                Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
            )
            | (BinaryOp::Gt, Some(std::cmp::Ordering::Greater))
            | (
                BinaryOp::Ge,
                Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
            )
    );
    Ok(Value::Bool(b))
}

fn eval_match_test(val: &Value, test: &MatchTestKind) -> bool {
    match test {
        MatchTestKind::Bool(b) => matches!(val, Value::Bool(x) if x == b),
        MatchTestKind::Char(c) => matches!(val, Value::Char(x) if x == c),
        MatchTestKind::Int(i) => value_to_i128(val, None).is_ok_and(|x| x == *i),
        MatchTestKind::Float(f) => match val {
            Value::F32(x) => (*x as f64) == *f,
            Value::F64(x) => x == f,
            _ => false,
        },
        MatchTestKind::Str(s) => matches!(val, Value::Str(x) if x == s),
        MatchTestKind::IsSome => matches!(val, Value::Option(Some(_))),
        MatchTestKind::IsNone => matches!(val, Value::Option(None)),
        MatchTestKind::IsOk => matches!(val, Value::Result(Ok(_))),
        MatchTestKind::IsErr => matches!(val, Value::Result(Err(_))),
        MatchTestKind::EnumVariant { enum_name, variant } => match val {
            Value::Enum {
                enum_name: en,
                variant: v,
                ..
            } => v == variant && enum_name.as_ref().is_none_or(|e| e == en),
            _ => false,
        },
        MatchTestKind::TupleLen(n) => matches!(val, Value::Tuple(elems) if elems.len() == *n),
    }
}

fn i8_v(v: i8) -> Value {
    Value::I8(v)
}
fn i16_v(v: i16) -> Value {
    Value::I16(v)
}
fn i32_v(v: i32) -> Value {
    Value::I32(v)
}
fn i64_v(v: i64) -> Value {
    Value::I64(v)
}
fn isize_v(v: isize) -> Value {
    Value::Isize(v)
}
fn u8_v(v: u8) -> Value {
    Value::U8(v)
}
fn u16_v(v: u16) -> Value {
    Value::U16(v)
}
fn u32_v(v: u32) -> Value {
    Value::U32(v)
}
fn u64_v(v: u64) -> Value {
    Value::U64(v)
}
fn usize_v(v: usize) -> Value {
    Value::Usize(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lower::lower_workspace;
    use faro_check::{check_workspace_detailed, SourceFile};
    use std::fs;
    use std::path::{Path, PathBuf};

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

    fn interp(src: &str) -> Interpreter {
        let prog = compile_program("test.faro", src);
        Interpreter::new(prog, RuntimeConfig::default())
    }

    fn interp_with(src: &str, config: RuntimeConfig) -> Interpreter {
        let prog = compile_program("test.faro", src);
        Interpreter::new(prog, config)
    }

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    #[test]
    fn checked_arithmetic_and_numeric_methods() {
        let valid_src = r#"
pub fn arith_ok() -> (i64, u64, u64, u64, Option<u8>, Option<u8>, String) uses [Alloc] {
    let a: i64 = -10
    let b: i64 = -a + 5 * 3 - 4 / 2 + 7 % 4
    let x: u32 = 12
    let c: u64 = u64.from_u32(x)
    let wrap: u64 = c.wrapping_add(5)
    let sat_lhs: u8 = 250
    let sat: u8 = sat_lhs.saturating_add(20)
    let chk_lhs: u8 = 100
    let chk_ok: Option<u8> = chk_lhs.checked_add(50)
    let chk_hi: u8 = 200
    let chk_none: Option<u8> = chk_hi.checked_add(100)
    let s: String = c.to_string()
    return (b, c, wrap, u64.from_u8(sat), chk_ok, chk_none, s)
}
pub fn add_overflow(x: u8, y: u8) -> u8 { return x + y }
pub fn sub_overflow(x: u8, y: u8) -> u8 { return x - y }
pub fn mul_overflow(x: i8, y: i8) -> i8 { return x * y }
pub fn neg_overflow(x: i8) -> i8 { return -x }
pub fn div_zero(x: i64, y: i64) -> i64 { return x / y }
pub fn rem_zero(x: i64, y: i64) -> i64 { return x % y }
pub fn shl_overflow(x: u8, s: u8) -> u8 { return x << s }
pub fn shr_overflow(x: u8, s: u8) -> u8 { return x >> s }
pub fn arr_oob(i: usize) -> i64 {
    let a: [i64; 3] = [10, 20, 30]
    return a[i]
}
pub fn wrapping_u8(x: u8, y: u8) -> (u8, u8, u8) {
    return (x.wrapping_add(y), x.wrapping_sub(y), x.wrapping_mul(y))
}
pub fn saturating_u8(x: u8, y: u8) -> (u8, u8, u8) {
    return (x.saturating_add(y), x.saturating_sub(y), x.saturating_mul(y))
}
"#;
        let mut it = interp(valid_src);
        let res = it.call_fn_by_name("arith_ok", vec![]).unwrap();
        assert_eq!(
            res,
            EvalOutcome::Return(Value::Tuple(vec![
                Value::I64(26),
                Value::U64(12),
                Value::U64(17),
                Value::U64(255),
                Value::Option(Some(Box::new(Value::U8(150)))),
                Value::Option(None),
                Value::Str("12".into()),
            ]))
        );

        assert_eq!(
            it.call_fn_by_name("wrapping_u8", vec![Value::U8(250), Value::U8(10)])
                .unwrap(),
            EvalOutcome::Return(Value::Tuple(vec![
                Value::U8(4),
                Value::U8(240),
                Value::U8(250u8.wrapping_mul(10)),
            ]))
        );
        assert_eq!(
            it.call_fn_by_name("saturating_u8", vec![Value::U8(200), Value::U8(100)])
                .unwrap(),
            EvalOutcome::Return(Value::Tuple(vec![
                Value::U8(255),
                Value::U8(100),
                Value::U8(255),
            ]))
        );

        assert_eq!(
            it.call_fn_by_name("add_overflow", vec![Value::U8(250), Value::U8(10)])
                .unwrap_err()
                .kind,
            TrapKind::Overflow
        );
        assert_eq!(
            it.call_fn_by_name("sub_overflow", vec![Value::U8(1), Value::U8(2)])
                .unwrap_err()
                .kind,
            TrapKind::Overflow
        );
        assert_eq!(
            it.call_fn_by_name("mul_overflow", vec![Value::I8(16), Value::I8(16)])
                .unwrap_err()
                .kind,
            TrapKind::Overflow
        );
        assert_eq!(
            it.call_fn_by_name("neg_overflow", vec![Value::I8(i8::MIN)])
                .unwrap_err()
                .kind,
            TrapKind::Overflow
        );
        assert_eq!(
            it.call_fn_by_name("div_zero", vec![Value::I64(10), Value::I64(0)])
                .unwrap_err()
                .kind,
            TrapKind::DivByZero
        );
        assert_eq!(
            it.call_fn_by_name("rem_zero", vec![Value::I64(10), Value::I64(0)])
                .unwrap_err()
                .kind,
            TrapKind::DivByZero
        );
        assert_eq!(
            it.call_fn_by_name("shl_overflow", vec![Value::U8(1), Value::U8(8)])
                .unwrap_err()
                .kind,
            TrapKind::ShiftOverflow
        );
        assert_eq!(
            it.call_fn_by_name("shr_overflow", vec![Value::U8(8), Value::U8(8)])
                .unwrap_err()
                .kind,
            TrapKind::ShiftOverflow
        );
        assert_eq!(
            it.call_fn_by_name("arr_oob", vec![Value::Usize(3)])
                .unwrap_err()
                .kind,
            TrapKind::OutOfBounds
        );
    }

    #[test]
    fn inout_mut_ref_mut_slice_and_for_inout() {
        let src = r#"
pub struct Acc {
    pub balance: u64,
}
pub fn bump(inout x: u64) {
    x = x + 10
}
pub fn mutate_containers() -> (u64, u64, u64, u64, bool) uses [Alloc] {
    let mut v: Vec<Acc> = Vec.new()
    v.push(Acc(balance: 10))
    v.push(Acc(balance: 20))
    v.push(Acc(balance: 30))

    let mr = v.at_mut(0)
    mr.balance = 42

    let mut ms = v.as_mut_slice()
    ms.swap(0, 2)
    let ms_ref = ms.at_mut(1)
    ms_ref.balance = 99

    for inout elem in v {
        bump(inout elem.balance)
    }

    let sl = v.as_slice()
    let eq_check = sl == v.as_slice()
    return (v.at(0).balance, v.at(1).balance, v.at(2).balance, sl.at(0).balance, eq_check)
}
"#;
        let mut it = interp(src);
        let res = it.call_fn_by_name("mutate_containers", vec![]).unwrap();
        assert_eq!(
            res,
            EvalOutcome::Return(Value::Tuple(vec![
                Value::U64(40),
                Value::U64(109),
                Value::U64(52),
                Value::U64(40),
                Value::Bool(true),
            ]))
        );
    }

    #[test]
    fn vec_map_shared_and_store_generational_handles() {
        let src = r#"
pub struct Node {
    pub val: i64,
}
pub fn test_collections() -> (usize, Option<i64>, i64, Option<i64>, Option<i64>, usize, bool, i64, i64) uses [Alloc] {
    let mut v: Vec<i64> = Vec.with_capacity(4)
    v.push(10)
    v.push(20)
    v.push(30)
    let popped = v.pop()
    let taken = v.take_at(0)
    v.swap(0, 0)
    let vcopy = v.copy()
    v.clear()

    let mut m: Map<String, Node> = Map.new()
    let _ = m.insert("a".to_string(), Node(val: 1))
    let _ = m.insert("b".to_string(), Node(val: 2))
    let prev = match m.insert("a".to_string(), Node(val: 100)) {
        Some(n) => Some(n.val),
        None => None,
    }
    let _ = m.remove("b".to_string())
    let has_b = m.contains("b".to_string())
    let got_a = match m.get("a".to_string()) {
        Some(r) => r.val,
        None => 0,
    }

    let sh = Shared.new(Node(val: 5))
    let sh2 = Shared.update(sh, |inout x| { x.val = x.val + 37 })
    let sh_val = sh2.get().val

    let mut st: Store<Node> = Store.new()
    let h1 = st.insert(Node(val: 111))
    let h2 = st.insert(Node(val: 222))
    match st.get_mut(h1) {
        Some(nr) => { nr.val = 333 },
        None => {},
    }
    let removed = st.remove(h2)
    let _h3 = st.insert(Node(val: 444))
    let stale_hit = st.contains(h2)
    let got_h1 = match st.get(h1) {
        Some(nr) => nr.val,
        None => -1,
    }
    let _ = removed
    return (vcopy.len(), popped, taken, prev, if stale_hit { Some(1) } else { None }, st.handles().len(), has_b, got_a, sh_val + got_h1)
}
"#;
        let mut it = interp(src);
        let res = it.call_fn_by_name("test_collections", vec![]).unwrap();
        assert_eq!(
            res,
            EvalOutcome::Return(Value::Tuple(vec![
                Value::Usize(1),
                Value::Option(Some(Box::new(Value::I64(30)))),
                Value::I64(10),
                Value::Option(Some(Box::new(Value::I64(1)))),
                Value::Option(None),
                Value::Usize(2),
                Value::Bool(false),
                Value::I64(100),
                Value::I64(42 + 333),
            ]))
        );
    }

    #[test]
    fn string_and_str_builtins() {
        let src = r#"
pub fn text_ops(raw: str) -> (String, String, String, u8, bool, bool, Option<u64>, Option<i64>, usize) uses [Alloc] {
    let trimmed = raw.trim()
    let sub = trimmed.slice(0, 5)
    assert(sub.eq("hello"))
    let b0 = sub.byte_at(0)
    let sw = trimmed.starts_with("hello")
    let ew = trimmed.ends_with("world")
    let num = "42".parse_u64()
    let snum = "-7".parse_i64()
    let formatted = String.fmt("say: {} {}", [sub.to_string(), 99.to_string()])
    let joined = String.concat(["ab", "cd"])
    return (formatted, joined, sub.to_string(), b0, sw, ew, num, snum, raw.bytes().len())
}
pub fn str_byte_oob() -> u8 {
    return "abc".byte_at(3)
}
pub fn str_slice_utf8_bad() -> str {
    return "é".slice(0, 1)
}
"#;
        let mut it = interp(src);
        let res = it
            .call_fn_by_name("text_ops", vec![Value::Str("  hello world  ".into())])
            .unwrap();
        assert_eq!(
            res,
            EvalOutcome::Return(Value::Tuple(vec![
                Value::Str("say: hello 99".into()),
                Value::Str("abcd".into()),
                Value::Str("hello".into()),
                Value::U8(b'h'),
                Value::Bool(true),
                Value::Bool(true),
                Value::Option(Some(Box::new(Value::U64(42)))),
                Value::Option(Some(Box::new(Value::I64(-7)))),
                Value::Usize(15),
            ]))
        );

        assert_eq!(
            it.call_fn_by_name("str_byte_oob", vec![]).unwrap_err().kind,
            TrapKind::OutOfBounds
        );
        assert_eq!(
            it.call_fn_by_name("str_slice_utf8_bad", vec![])
                .unwrap_err()
                .kind,
            TrapKind::OutOfBounds
        );
    }

    #[test]
    fn closures_and_quantifiers() {
        let src = r#"
pub fn run_twice(f: fn()) {
    f()
    f()
}
pub fn check_quantifiers(xs: Slice<i64>) -> bool
contract {
    ensure result == (forall(0..xs.len(), |i| xs[i] % 2 == 0) && exists(0..xs.len(), |i| xs[i] == 6) && !exists(0..xs.len(), |i| xs[i] == 9))
} {
    return true
}
pub fn test_closures() -> (i64, bool) uses [Alloc] {
    let mut count: i64 = 0
    run_twice(|| { count = count + 3 })
    let mut xs: Vec<i64> = Vec.new()
    xs.push(2)
    xs.push(4)
    xs.push(6)
    xs.push(8)
    let ok = check_quantifiers(xs.as_slice())
    return (count, ok)
}
"#;
        let mut it = interp(src);
        let res = it.call_fn_by_name("test_closures", vec![]).unwrap();
        assert_eq!(
            res,
            EvalOutcome::Return(Value::Tuple(vec![Value::I64(6), Value::Bool(true)]))
        );
    }

    #[test]
    fn with_capability_dispatch_and_inout_writeback_and_clock() {
        let src = r#"
pub cap CounterCap {
    fn add(inout self, n: u64)
    fn read(self) -> u64
}
pub struct MemCounter {
    pub val: u64,
}
impl CounterCap for MemCounter {
    fn add(inout self, n: u64) {
        self.val = self.val + n
    }
    fn read(self) -> u64 {
        return self.val
    }
}
fn add_twice() {
    CounterCap.add(5)
    CounterCap.add(7)
}
pub fn run_cap() -> (u64, u64, u64) uses [Clock] {
    let mut c = MemCounter(val: 10)
    let mut inside: u64 = 0
    with { CounterCap: inout c } {
        add_twice()
        inside = CounterCap.read()
    }
    return (inside, c.val, Clock.now())
}
pub fn unbound_cap() -> u64 uses [CounterCap] {
    return CounterCap.read()
}
"#;
        let mut it = interp_with(
            src,
            RuntimeConfig {
                contract_mode: ContractMode::All,
                max_steps: 100_000,
                clock_now: 4242,
            },
        );
        let res = it.call_fn_by_name("run_cap", vec![]).unwrap();
        assert_eq!(
            res,
            EvalOutcome::Return(Value::Tuple(vec![
                Value::U64(22),
                Value::U64(22),
                Value::U64(4242),
            ]))
        );
        assert_eq!(
            it.call_fn_by_name("unbound_cap", vec![]).unwrap_err().kind,
            TrapKind::UnboundCapability
        );
    }

    #[test]
    fn contracts_and_invariants_respect_contract_modes() {
        let src = r#"
pub struct Pos {
    pub v: i64,
    invariant v > 0
}
fn priv_guarded(x: i64) -> i64
contract {
    require x > 0
} {
    return x
}
pub fn pub_guarded(x: i64) -> i64
contract {
    require x > 0
    ensure result > x
} {
    return x
}
pub fn test_priv_require() -> i64 {
    return priv_guarded(-1)
}
pub fn test_pub_ensure() -> i64 {
    return pub_guarded(5)
}
pub fn test_bad_struct() -> Pos {
    return Pos(v: 0)
}
"#;
        // ContractMode::All: private require, pub ensure, and struct invariant all trap.
        let mut all = interp_with(
            src,
            RuntimeConfig {
                contract_mode: ContractMode::All,
                ..RuntimeConfig::default()
            },
        );
        assert_eq!(
            all.call_fn_by_name("test_priv_require", vec![])
                .unwrap_err()
                .kind,
            TrapKind::ContractViolation
        );
        assert_eq!(
            all.call_fn_by_name("test_pub_ensure", vec![])
                .unwrap_err()
                .kind,
            TrapKind::ContractViolation
        );
        assert_eq!(
            all.call_fn_by_name("test_bad_struct", vec![])
                .unwrap_err()
                .kind,
            TrapKind::InvariantViolation
        );

        // ContractMode::PubOnly: private require & pub ensure are skipped, pub require & struct invariant are checked!
        let mut pub_only = interp_with(
            src,
            RuntimeConfig {
                contract_mode: ContractMode::PubOnly,
                ..RuntimeConfig::default()
            },
        );
        assert_eq!(
            pub_only
                .call_fn_by_name("test_priv_require", vec![])
                .unwrap(),
            EvalOutcome::Return(Value::I64(-1))
        );
        assert_eq!(
            pub_only
                .call_fn_by_name("pub_guarded", vec![Value::I64(0)])
                .unwrap_err()
                .kind,
            TrapKind::ContractViolation
        );
        assert_eq!(
            pub_only.call_fn_by_name("test_pub_ensure", vec![]).unwrap(),
            EvalOutcome::Return(Value::I64(5))
        );
        assert_eq!(
            pub_only
                .call_fn_by_name("test_bad_struct", vec![])
                .unwrap_err()
                .kind,
            TrapKind::InvariantViolation
        );

        // ContractMode::None: all skipped.
        let mut none = interp_with(
            src,
            RuntimeConfig {
                contract_mode: ContractMode::None,
                ..RuntimeConfig::default()
            },
        );
        assert_eq!(
            none.call_fn_by_name("pub_guarded", vec![Value::I64(0)])
                .unwrap(),
            EvalOutcome::Return(Value::I64(0))
        );
        assert!(none.call_fn_by_name("test_bad_struct", vec![]).is_ok());
    }

    #[test]
    fn unique_discard_reverse_order_on_fail_and_try() {
        let src = r#"
pub enum E { Boom }
pub cap Log {
    fn push(inout self, id: u64)
}
pub struct LogBuf {
    pub items: Vec<u64>,
}
impl Log for LogBuf uses [Alloc] {
    fn push(inout self, id: u64) {
        self.items.push(id)
    }
}
pub unique struct Res {
    pub id: u64,
}
impl Res {
    pub fn new(id: u64) -> Res { return Res(id: id) }
    pub fn discard(take self) uses [Log] {
        Log.push(self.id)
    }
}
pub unique struct PairRes {
    pub a: Res,
    pub b: Res,
}
fn fail_if(flag: bool) -> () ! E {
    if flag { fail E.Boom }
}
pub fn inner_fail() -> () ! E uses [Log] {
    let r1 = Res.new(1)
    let r2 = Res.new(2)
    fail_if(true)?
    r1.discard()
    r2.discard()
}
pub fn run_discard_test() -> Vec<u64> uses [Alloc] {
    let mut log = LogBuf(items: Vec.new())
    with { Log: inout log } {
        match inner_fail() {
            Ok(_) => {},
            Err(_) => {},
        }
    }
    return log.items
}
pub fn nested_helper() -> PairRes ! E uses [Log] {
    let p = PairRes(a: Res.new(10), b: Res.new(20))
    fail_if(true)?
    return p
}
pub fn run_nested_with_log(inout log: LogBuf) -> Option<PairRes> uses [Alloc] {
    with { Log: inout log } {
        return match nested_helper() {
            Ok(p) => Some(p),
            Err(_) => None,
        }
    }
}
pub fn run_nested_fail() -> (Vec<u64>, Option<PairRes>) uses [Alloc] {
    let mut log = LogBuf(items: Vec.new())
    let opt = run_nested_with_log(inout log)
    return (log.items, opt)
}
"#;
        let mut it = interp(src);
        let res = it.call_fn_by_name("run_discard_test", vec![]).unwrap();
        assert_eq!(
            res,
            EvalOutcome::Return(Value::Vec(vec![Value::U64(2), Value::U64(1)]))
        );

        let res2 = it.call_fn_by_name("run_nested_fail", vec![]).unwrap();
        assert_eq!(
            res2,
            EvalOutcome::Return(Value::Tuple(vec![
                Value::Vec(vec![Value::U64(20), Value::U64(10)]),
                Value::Option(None),
            ]))
        );
    }

    #[test]
    fn run_tests_isolation_and_filtering() {
        let src = r#"
pub struct Tok {}
static mut COUNTER: u64 = 0

@test
fn test_alpha() {
    let t = Tok()
    with { Global: t, RawMem: t } {
        unsafe {
            COUNTER = COUNTER + 1
            assert(COUNTER == 1)
        }
    }
}

@test
fn test_beta() {
    let t = Tok()
    with { Global: t, RawMem: t } {
        unsafe {
            COUNTER = COUNTER + 10
            assert(COUNTER == 10)
        }
    }
}

@test
fn test_fail_assert() {
    assert(false)
}
"#;
        let prog = compile_program("suite.faro", src);
        let mut it = Interpreter::new(prog, RuntimeConfig::default());

        let filtered = it.run_tests(Some("test_alpha"));
        assert!(filtered.ok);
        assert_eq!(filtered.passed, 1);
        assert_eq!(filtered.failed, 0);
        assert_eq!(filtered.tests[0].name, "test_alpha");

        let full = it.run_tests(None);
        assert!(!full.ok);
        assert_eq!(full.passed, 2);
        assert_eq!(full.failed, 1);
        assert_eq!(full.tests.len(), 3);
        assert!(full.tests[0].passed);
        assert!(full.tests[1].passed);
        assert!(!full.tests[2].passed);
        assert!(full.tests[2]
            .error
            .as_deref()
            .unwrap()
            .contains("AssertionFailed"));
    }

    #[test]
    fn executes_spec_ledger_and_verify_find_and_size_of_and_step_limit() {
        // 1. 01_ledger_contract.faro
        let ledger_src = fs::read_to_string(
            repo_root()
                .join("spec/examples/valid")
                .join("01_ledger_contract.faro"),
        )
        .unwrap();
        let ledger_prog = compile_program("01_ledger_contract.faro", &ledger_src);
        let mut ledger_it = Interpreter::new(
            ledger_prog,
            RuntimeConfig {
                contract_mode: ContractMode::All,
                max_steps: 100_000,
                clock_now: 9999,
            },
        );
        let mut acc_fields = BTreeMap::new();
        acc_fields.insert("id".to_string(), Value::U64(1));
        acc_fields.insert("balance".to_string(), Value::U64(100));
        acc_fields.insert("frozen".to_string(), Value::Bool(false));
        acc_fields.insert("updated_at".to_string(), Value::U64(0));
        let acc = Value::Struct {
            type_name: "Account".into(),
            fields: acc_fields,
        };
        let ok_res = ledger_it
            .call_fn_by_name("debit", vec![acc.clone(), Value::U64(30)])
            .unwrap();
        assert_eq!(ok_res, EvalOutcome::Return(Value::U64(70)));
        let fail_res = ledger_it
            .call_fn_by_name("debit", vec![acc, Value::U64(200)])
            .unwrap();
        assert!(
            matches!(fail_res, EvalOutcome::Fail(Value::Enum { ref variant, .. }) if variant == "Insufficient")
        );

        // 2. 09_verify_find.faro
        let find_src = fs::read_to_string(
            repo_root()
                .join("spec/examples/valid")
                .join("09_verify_find.faro"),
        )
        .unwrap();
        let find_prog = compile_program("09_verify_find.faro", &find_src);
        let mut find_it = Interpreter::new(find_prog, RuntimeConfig::default());
        let slice = Value::slice_from_vec(vec![Value::U32(10), Value::U32(20), Value::U32(30)]);
        assert_eq!(
            find_it
                .call_fn_by_name("find", vec![slice.clone(), Value::U32(20)])
                .unwrap(),
            EvalOutcome::Return(Value::Option(Some(Box::new(Value::Usize(1)))))
        );
        assert_eq!(
            find_it
                .call_fn_by_name("find", vec![slice, Value::U32(99)])
                .unwrap(),
            EvalOutcome::Return(Value::Option(None))
        );

        // 3. size_of, Atomic, run_main, StepLimitExceeded
        let misc_src = r#"
@repr(C)
pub struct Regs {
    a: Volatile<u8>,
    b: [u8; 4],
    c: Volatile<u8>,
}
pub const MAGIC: u64 = 77
pub fn main() -> (usize, u64, u64) {
    let v0: u64 = 10
    let v1: u64 = 20
    let d: u64 = 5
    let at = Atomic.new(v0)
    at.store(v1, Ordering.SeqCst)
    let prev = at.fetch_add(d, Ordering.SeqCst)
    return (size_of(Regs), prev + at.load(Ordering.SeqCst), MAGIC)
}
pub fn spin() {
    while true {}
}
"#;
        let mut misc_it = interp_with(
            misc_src,
            RuntimeConfig {
                contract_mode: ContractMode::All,
                max_steps: 200,
                clock_now: 1000,
            },
        );
        assert_eq!(
            misc_it.run_main().unwrap(),
            EvalOutcome::Return(Value::Tuple(vec![
                Value::Usize(6),
                Value::U64(45),
                Value::U64(77),
            ]))
        );
        assert_eq!(
            misc_it.call_fn_by_name("spin", vec![]).unwrap_err().kind,
            TrapKind::StepLimitExceeded
        );

        // 4. 02_view_lexer.faro
        let lexer_src = fs::read_to_string(
            repo_root()
                .join("spec/examples/valid")
                .join("02_view_lexer.faro"),
        )
        .unwrap();
        let lexer_prog = compile_program("02_view_lexer.faro", &lexer_src);
        let mut lexer_it = Interpreter::new(lexer_prog, RuntimeConfig::default());
        let words = lexer_it
            .call_fn_by_name(
                "first_and_last",
                vec![Value::Str("  alpha beta gamma ".into())],
            )
            .unwrap();
        let mk_word = |w: &str| {
            let mut fs = BTreeMap::new();
            fs.insert("text".to_string(), Value::Str(w.to_string()));
            Value::Option(Some(Box::new(Value::Struct {
                type_name: "Word".into(),
                fields: fs,
            })))
        };
        assert_eq!(
            words,
            EvalOutcome::Return(Value::Tuple(vec![mk_word("alpha"), mk_word("gamma")]))
        );

        // 5. loop decreases violation check + g01_directed_weighted_graph.faro
        let dec_src = r#"
pub fn bad_decreases(n: i64) -> i64 {
    let mut i: i64 = 0
    while i < n
        decreases n - i
    {
        // forgot to increment i, so decreases stays equal and traps!
    }
    return i
}
"#;
        let mut dec_it = interp(dec_src);
        assert_eq!(
            dec_it
                .call_fn_by_name("bad_decreases", vec![Value::I64(3)])
                .unwrap_err()
                .kind,
            TrapKind::ContractViolation
        );

        let g01_src = fs::read_to_string(
            repo_root()
                .join("bench/phase0a/references/faro")
                .join("g01_directed_weighted_graph.faro"),
        )
        .unwrap();
        let g01_prog = compile_program("g01_directed_weighted_graph.faro", &g01_src);
        let mut g01_it = Interpreter::new(g01_prog, RuntimeConfig::default());
        let wrapper_src = format!(
            "{g01_src}\npub fn run_graph() -> (u64, bool) uses [Alloc] {{\n    let mut st: Store<GraphNode> = Store.new()\n    let n1 = add_node(inout st, 1)\n    let n2 = add_node(inout st, 2)\n    let ok = add_edge(inout st, n1, n2, 42)\n    let _ = ok\n    return (total_neighbor_weight(st, n1), has_outgoing(st, n1))\n}}\n"
        );
        let mut g01_wrap = interp(&wrapper_src);
        assert_eq!(
            g01_wrap.call_fn_by_name("run_graph", vec![]).unwrap(),
            EvalOutcome::Return(Value::Tuple(vec![Value::U64(42), Value::Bool(true)]))
        );
        let _ = &mut g01_it;
    }

    #[test]
    fn regression_array_literals_for_vec_slice_mut_slice_and_array_slice_eq() {
        let valid_src = r#"
pub struct Cell {
    pub x: u8,
}
pub fn test_array_inits() -> (Vec<u32>, u8, bool, usize, Vec<i64>) uses [Alloc] {
    let mut v: Vec<u32> = [1, 2]
    v.push(3)
    let sl: Slice<i64> = [1, 2, 3]
    let eq_sl = [1, 2, 3] == sl
    let mut ms: MutSlice<Cell> = [Cell(x: 10), Cell(x: 20)]
    ms.at_mut(0).x = 77
    let ms2: MutSlice<u8> = [7; 3]
    let rep_vec: Vec<i64> = [9; 2]
    return (v, ms.at(0).x, eq_sl, ms2.len(), rep_vec)
}
"#;
        let mut it = interp(valid_src);
        let res = it.call_fn_by_name("test_array_inits", vec![]).unwrap();
        assert_eq!(
            res,
            EvalOutcome::Return(Value::Tuple(vec![
                Value::Vec(vec![Value::U32(1), Value::U32(2), Value::U32(3)]),
                Value::U8(77),
                Value::Bool(true),
                Value::Usize(3),
                Value::Vec(vec![Value::I64(9), Value::I64(9)]),
            ]))
        );
    }

    #[test]
    fn regression_multi_block_while_decreases_and_clause_trap_wrapping() {
        let src = r#"
pub fn multi_block_find(xs: Slice<u32>, key: u32) -> Option<usize> {
    let mut i: usize = 0
    while i < xs.len()
        invariant i <= xs.len()
        invariant forall(0..i, |j| xs[j] != key)
        decreases xs.len() - i
    {
        if xs[i] == key {
            return Some(i)
        } else {
            i = i + 1
        }
    }
    return None
}
pub fn non_decreasing_multi_block(n: i64, flag: bool) -> i64 {
    let mut i: i64 = 0
    while i < n
        decreases n - i
    {
        if flag {
            let _ = 1
        } else {
            let _ = 2
        }
    }
    return i
}
pub fn oob_in_require(xs: Slice<i64>) -> i64
contract {
    require xs[10] == 0
} {
    return 1
}
pub struct BadInv {
    pub a: [i64; 1],
    invariant a[5] == 0
}
pub fn mk_bad_inv() -> BadInv {
    return BadInv(a: [1])
}
"#;
        let mut it = interp(src);
        let sl = Value::slice_from_vec(vec![Value::U32(4), Value::U32(8), Value::U32(12)]);
        assert_eq!(
            it.call_fn_by_name("multi_block_find", vec![sl, Value::U32(12)])
                .unwrap(),
            EvalOutcome::Return(Value::Option(Some(Box::new(Value::Usize(2)))))
        );
        assert_eq!(
            it.call_fn_by_name(
                "non_decreasing_multi_block",
                vec![Value::I64(3), Value::Bool(true)],
            )
            .unwrap_err()
            .kind,
            TrapKind::ContractViolation
        );
        assert_eq!(
            it.call_fn_by_name(
                "oob_in_require",
                vec![Value::slice_from_vec(vec![Value::I64(1)])]
            )
            .unwrap_err()
            .kind,
            TrapKind::ContractViolation
        );
        assert_eq!(
            it.call_fn_by_name("mk_bad_inv", vec![]).unwrap_err().kind,
            TrapKind::InvariantViolation
        );
    }

    #[test]
    fn regression_cap_op_inout_and_prim_impl_and_cap_stack_cleanup_on_trap() {
        let src = r#"
pub cap Accum {
    fn step(self, inout acc: u64, mul: u64)
    fn tag(self) -> u64
}
impl Accum for u64 {
    fn step(self, inout acc: u64, mul: u64) {
        acc = acc + self * mul
    }
    fn tag(self) -> u64 {
        return self
    }
}
pub fn run_prim_cap() -> (u64, u64) {
    let mut total: u64 = 10
    let base: u64 = 3
    let mut tagged: u64 = 0
    with { Accum: base } {
        Accum.step(inout total, 4)
        tagged = Accum.tag()
    }
    return (total, tagged)
}
pub fn trap_inside_with() {
    let base: u64 = 5
    with { Accum: base } {
        assert(false)
    }
}
"#;
        let mut it = interp(src);
        assert_eq!(
            it.call_fn_by_name("run_prim_cap", vec![]).unwrap(),
            EvalOutcome::Return(Value::Tuple(vec![Value::U64(22), Value::U64(3)]))
        );
        assert_eq!(
            it.call_fn_by_name("trap_inside_with", vec![])
                .unwrap_err()
                .kind,
            TrapKind::AssertionFailed
        );
        assert!(
            it.cap_stack.is_empty(),
            "cap_stack must be truncated on trap"
        );
    }

    #[test]
    fn regression_return_mut_ref_and_mut_slice_from_inout_param() {
        let src = r#"
pub struct Acc {
    pub balance: u64,
}
pub struct Ledger {
    pub items: Vec<Acc>,
}
impl Ledger {
    pub fn first_mut(inout self) -> MutRef<Acc> {
        return self.items.at_mut(0)
    }
    pub fn slice_mut(inout self) -> MutSlice<Acc> {
        return self.items.as_mut_slice()
    }
}
pub fn test_returned_mut_views() -> (u64, u64) uses [Alloc] {
    let mut items: Vec<Acc> = Vec.new()
    items.push(Acc(balance: 10))
    items.push(Acc(balance: 20))
    let mut led = Ledger(items: items)
    let r = led.first_mut()
    r.balance = 55
    let mut ms = led.slice_mut()
    ms.swap(0, 1)
    return (led.items.at(0).balance, led.items.at(1).balance)
}
"#;
        let mut it = interp(src);
        let res = it
            .call_fn_by_name("test_returned_mut_views", vec![])
            .unwrap();
        assert_eq!(
            res,
            EvalOutcome::Return(Value::Tuple(vec![Value::U64(20), Value::U64(55)]))
        );
    }

    #[test]
    fn regression_store_and_map_unique_auto_discard_on_fail() {
        let src = r#"
pub enum E { Boom }
pub cap Log {
    fn push(inout self, id: u64)
}
pub struct LogBuf {
    pub items: Vec<u64>,
}
impl Log for LogBuf uses [Alloc] {
    fn push(inout self, id: u64) {
        self.items.push(id)
    }
}
pub unique struct UniqueRes {
    pub id: u64,
}
impl UniqueRes {
    pub fn discard(take self) uses [Log] {
        Log.push(self.id)
    }
}
fn fail_now() -> () ! E {
    fail E.Boom
}
pub fn helper_store_and_map() -> (Store<UniqueRes>, Map<u64, UniqueRes>) ! E uses [Alloc, Log] {
    let mut st: Store<UniqueRes> = Store.new()
    let _h1 = st.insert(UniqueRes(id: 1))
    let _h2 = st.insert(UniqueRes(id: 2))
    let mut mp: Map<u64, UniqueRes> = Map.new()
    let prev = mp.insert(10, UniqueRes(id: 3))
    match prev {
        Some(old) => old.discard(),
        None => {},
    }
    fail_now()?
    return (st, mp)
}
pub fn run_store_map_with_log(inout log: LogBuf) -> Option<(Store<UniqueRes>, Map<u64, UniqueRes>)> uses [Alloc] {
    with { Log: inout log } {
        return match helper_store_and_map() {
            Ok(pair) => Some(pair),
            Err(_) => None,
        }
    }
}
pub fn run_store_map_discard() -> (Vec<u64>, Option<(Store<UniqueRes>, Map<u64, UniqueRes>)>) uses [Alloc] {
    let mut log = LogBuf(items: Vec.new())
    let opt = run_store_map_with_log(inout log)
    return (log.items, opt)
}
"#;
        let mut it = interp(src);
        let res = it.call_fn_by_name("run_store_map_discard", vec![]).unwrap();
        assert_eq!(
            res,
            EvalOutcome::Return(Value::Tuple(vec![
                Value::Vec(vec![Value::U64(3), Value::U64(2), Value::U64(1)]),
                Value::Option(None),
            ]))
        );
    }

    #[test]
    fn regression_static_and_borrowed_atomic_persists_across_calls() {
        let src = r#"
static TICKS: Atomic<u64> = Atomic.new(0)

pub fn tick_twice() -> u64 uses [Global] {
    let a = TICKS.fetch_add(1, Ordering.Relaxed)
    let b = TICKS.fetch_add(2, Ordering.Relaxed)
    return a + b + TICKS.load(Ordering.Relaxed)
}
pub fn read_ticks() -> u64 uses [Global] {
    return TICKS.load(Ordering.Relaxed)
}
fn set_to_five(a: Atomic<u64>) {
    a.store(5, Ordering.SeqCst)
}
pub fn test_borrowed_atomic() -> u64 {
    let a: Atomic<u64> = Atomic.new(1)
    set_to_five(a)
    return a.load(Ordering.SeqCst)
}
"#;
        let mut it = interp(src);
        assert_eq!(
            it.call_fn_by_name("tick_twice", vec![]).unwrap(),
            EvalOutcome::Return(Value::U64(4))
        );
        assert_eq!(
            it.call_fn_by_name("read_ticks", vec![]).unwrap(),
            EvalOutcome::Return(Value::U64(3))
        );
        assert_eq!(
            it.call_fn_by_name("test_borrowed_atomic", vec![]).unwrap(),
            EvalOutcome::Return(Value::U64(5))
        );
    }

    #[test]
    fn regression_sp2_plan3_whole_branch_review_runtime_fixes() {
        let src = r#"
pub enum RegErr {
    Boom,
}
pub cap Log {
    fn record(id: u64)
}
pub struct LogBuf {
    pub items: Vec<u64>,
}
impl Log for LogBuf {
    pub fn record(inout self, id: u64) uses [Alloc] {
        self.items.push(id)
    }
}

pub unique struct Token {
    pub id: u64,
}
impl Token {
    pub fn discard(take self) uses [Log] {
        Log.record(self.id)
    }
}

pub struct PubPos {
    pub v: i64,
    invariant v > 0
}
struct PrivPos {
    v: i64,
    invariant v > 0
}

fn open_tok() -> Token ! RegErr {
    return Token(id: 22)
}

fn step_fail() -> u64 ! RegErr {
    fail RegErr.Boom
}

// Critical #1a: `_` match arm on `unique` exiting via `fail` still runs `discard` once.
fn wildcard_match_fail_inner(take pair: (bool, Token)) -> u64 ! RegErr {
    return match pair {
        (true, t) => {
            t.discard()
            1
        },
        _ => fail RegErr.Boom,
    }
}
pub fn run_wildcard_match_fail(inout log: LogBuf) -> Option<u64> {
    with { Log: inout log } {
        return match wildcard_match_fail_inner((false, Token(id: 11))) {
            Ok(v) => Some(v),
            Err(_) => None,
        }
    }
}

// Critical #1b: `let r = open_tok(); let u = r?;` runs `discard` ONCE (no double-discard).
fn try_result_inner() -> u64 ! RegErr {
    let r = open_tok()
    let u = r?
    let _x = step_fail()?
    u.discard()
    return 1
}
pub fn run_try_result_single_discard(inout log: LogBuf) -> Option<u64> {
    with { Log: inout log } {
        return match try_result_inner() {
            Ok(v) => Some(v),
            Err(_) => None,
        }
    }
}

// Critical #2 + Important #1: Invariant check on `inout` before `fail` and `?`, plus PubOnly filtering.
pub fn break_inout_before_fail(inout p: PubPos) -> u64 ! RegErr {
    p.v = 0
    fail RegErr.Boom
}
pub fn break_inout_before_try(inout p: PubPos) -> u64 ! RegErr {
    p.v = 0
    return step_fail()?
}
pub fn test_pub_ctor_bad() -> PubPos {
    return PubPos(v: 0)
}
pub fn test_priv_ctor_bad() -> i64 {
    let p = PrivPos(v: 0)
    return p.v
}

// Critical #3: Generic `let` annotation & generic higher-order closure with `unique`.
pub fn make_vec<T>(take a: T) -> Vec<T> uses [Alloc] {
    let v: Vec<T> = Vec.new()
    let mut out = v
    out.push(a)
    return out
}
pub fn make_via<T>(f: fn() -> T) -> T {
    return f()
}
pub fn test_generic_let_and_closure(inout log: LogBuf) -> (usize, u64) uses [Alloc] {
    let a: i64 = 10
    let xs = make_vec(a)
    with { Log: inout log } {
        let tok = make_via(|| Token(id: 33))
        let id = tok.id
        tok.discard()
        return (xs.len(), id)
    }
}

// Important #3: Nested diverging `while ... decreases` inside outer `while` does NOT falsely trap.
pub fn nested_diverging_decreases() -> i64 {
    let mut outer: i64 = 3
    let mut total: i64 = 0
    while outer > 0 decreases outer {
        let mut inner: i64 = 5
        while inner > 0 decreases inner {
            if inner > 2 {
                total = total + 1
                break
            } else {
                break
            }
        }
        outer = outer - 1
    }
    return total
}

// Important #4: Oversized `ArrayRepeat` and `Vec.with_capacity` trap `StepLimitExceeded`.
pub fn test_huge_array_repeat() -> i64 {
    let a = [0; 10_000_000]
    return a[0]
}
pub fn test_huge_vec_with_capacity() -> usize uses [Alloc] {
    let v: Vec<i64> = Vec.with_capacity(10_000_000)
    return v.len()
}
"#;
        // ContractMode::All checks
        let mut all = interp_with(
            src,
            RuntimeConfig {
                contract_mode: ContractMode::All,
                ..RuntimeConfig::default()
            },
        );
        let log = Value::Struct {
            type_name: "LogBuf".into(),
            fields: BTreeMap::from([("items".into(), Value::Vec(vec![]))]),
        };
        let res1 = all
            .call_fn_by_name("run_wildcard_match_fail", vec![log])
            .unwrap();
        assert_eq!(res1, EvalOutcome::Return(Value::Option(None)));

        assert_eq!(
            all.call_fn_by_name(
                "break_inout_before_fail",
                vec![Value::Struct {
                    type_name: "PubPos".into(),
                    fields: BTreeMap::from([("v".into(), Value::I64(1))]),
                }],
            )
            .unwrap_err()
            .kind,
            TrapKind::InvariantViolation
        );
        assert_eq!(
            all.call_fn_by_name(
                "break_inout_before_try",
                vec![Value::Struct {
                    type_name: "PubPos".into(),
                    fields: BTreeMap::from([("v".into(), Value::I64(1))]),
                }],
            )
            .unwrap_err()
            .kind,
            TrapKind::InvariantViolation
        );
        assert_eq!(
            all.call_fn_by_name("test_pub_ctor_bad", vec![])
                .unwrap_err()
                .kind,
            TrapKind::InvariantViolation
        );
        assert_eq!(
            all.call_fn_by_name("test_priv_ctor_bad", vec![])
                .unwrap_err()
                .kind,
            TrapKind::InvariantViolation
        );
        assert_eq!(
            all.call_fn_by_name("nested_diverging_decreases", vec![])
                .unwrap(),
            EvalOutcome::Return(Value::I64(3))
        );
        assert_eq!(
            all.call_fn_by_name("test_huge_array_repeat", vec![])
                .unwrap_err()
                .kind,
            TrapKind::StepLimitExceeded
        );
        assert_eq!(
            all.call_fn_by_name("test_huge_vec_with_capacity", vec![])
                .unwrap_err()
                .kind,
            TrapKind::StepLimitExceeded
        );

        // ContractMode::PubOnly: checks `pub struct` ctor, skips private struct ctor & exit invariants!
        let mut pub_only = interp_with(
            src,
            RuntimeConfig {
                contract_mode: ContractMode::PubOnly,
                ..RuntimeConfig::default()
            },
        );
        assert_eq!(
            pub_only
                .call_fn_by_name("test_pub_ctor_bad", vec![])
                .unwrap_err()
                .kind,
            TrapKind::InvariantViolation
        );
        assert_eq!(
            pub_only
                .call_fn_by_name("test_priv_ctor_bad", vec![])
                .unwrap(),
            EvalOutcome::Return(Value::I64(0))
        );
        assert_eq!(
            pub_only
                .call_fn_by_name(
                    "break_inout_before_fail",
                    vec![Value::Struct {
                        type_name: "PubPos".into(),
                        fields: BTreeMap::from([("v".into(), Value::I64(1))]),
                    }],
                )
                .unwrap(),
            EvalOutcome::Fail(Value::Enum {
                enum_name: "RegErr".into(),
                variant: "Boom".into(),
                fields: vec![],
            })
        );
        assert_eq!(
            pub_only
                .call_fn_by_name(
                    "break_inout_before_try",
                    vec![Value::Struct {
                        type_name: "PubPos".into(),
                        fields: BTreeMap::from([("v".into(), Value::I64(1))]),
                    }],
                )
                .unwrap(),
            EvalOutcome::Fail(Value::Enum {
                enum_name: "RegErr".into(),
                variant: "Boom".into(),
                fields: vec![],
            })
        );

        // Verify exact discard counts & generic closure execution via return values.
        let log_src = format!(
            "{src}\n{}",
            r#"
pub fn verify_discards() -> (Vec<u64>, Vec<u64>, Vec<u64>, usize, u64) uses [Alloc] {
    let mut l1 = LogBuf(items: Vec.new())
    let _ = run_wildcard_match_fail(inout l1)
    let mut l2 = LogBuf(items: Vec.new())
    let _ = run_try_result_single_discard(inout l2)
    let mut l3 = LogBuf(items: Vec.new())
    let (len_xs, tok_id) = test_generic_let_and_closure(inout l3)
    return (l1.items, l2.items, l3.items, len_xs, tok_id)
}
"#
        );
        let mut it = interp(&log_src);
        assert_eq!(
            it.call_fn_by_name("verify_discards", vec![]).unwrap(),
            EvalOutcome::Return(Value::Tuple(vec![
                Value::Vec(vec![Value::U64(11)]),
                Value::Vec(vec![Value::U64(22)]),
                Value::Vec(vec![Value::U64(33)]),
                Value::Usize(1),
                Value::U64(33),
            ]))
        );
    }
}
