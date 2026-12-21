use faro_check::{check_workspace_detailed, SourceFile};
use faro_diag::Span;
use faro_mir::{
    lower_workspace, ContractMode, EvalOutcome, Interpreter, MirArg, MirCallee, MirConst, MirFn,
    MirParam, MirProgram, MirStmt, MmioEvent, Operand, Place, Projection, RuntimeConfig, Rvalue,
    Terminator, TrapKind, Value, ViewNode,
};
use faro_syntax::ast::{BinaryOp, ParamMode};
use faro_types::ty::{PrimTy, Ty};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn read_repo_file(rel_path: &str) -> String {
    fs::read_to_string(repo_root().join(rel_path))
        .unwrap_or_else(|e| panic!("failed to read {rel_path}: {e}"))
}

fn compile_workspace(files: &[(&str, &str)]) -> MirProgram {
    let sources: Vec<SourceFile> = files
        .iter()
        .map(|(name, content)| SourceFile {
            name: (*name).to_string(),
            content: (*content).to_string(),
        })
        .collect();
    let checked = check_workspace_detailed(&sources);
    assert!(
        checked.diagnostics.is_empty(),
        "frontend diagnostics: {:#?}",
        checked.diagnostics
    );
    lower_workspace(&checked).expect("MIR lowering should succeed")
}

fn compile_single(name: &str, src: &str) -> MirProgram {
    compile_workspace(&[(name, src)])
}

fn make_account(id: u64, balance: u64, frozen: bool, updated_at: u64) -> Value {
    let mut fields = BTreeMap::new();
    fields.insert("id".to_string(), Value::U64(id));
    fields.insert("balance".to_string(), Value::U64(balance));
    fields.insert("frozen".to_string(), Value::Bool(frozen));
    fields.insert("updated_at".to_string(), Value::U64(updated_at));
    Value::Struct {
        type_name: "Account".to_string(),
        fields,
    }
}

fn some_word(text: &str) -> Value {
    let mut fields = BTreeMap::new();
    fields.insert("text".to_string(), Value::Str(text.to_string()));
    Value::Option(Some(Box::new(Value::Struct {
        type_name: "Word".to_string(),
        fields,
    })))
}

fn some_kv(key: &str, value: &str) -> Value {
    let mut fields = BTreeMap::new();
    fields.insert("key".to_string(), Value::Str(key.to_string()));
    fields.insert("value".to_string(), Value::Str(value.to_string()));
    Value::Option(Some(Box::new(Value::Struct {
        type_name: "KvToken".to_string(),
        fields,
    })))
}

fn header_struct(name: &str, value: &str) -> Value {
    let mut fields = BTreeMap::new();
    fields.insert("name".to_string(), Value::Str(name.to_string()));
    fields.insert("value".to_string(), Value::Str(value.to_string()));
    Value::Struct {
        type_name: "Header".to_string(),
        fields,
    }
}

// ---------------------------------------------------------------------------
// Domain 1: Ledger & Contracts (spec/examples/valid/01_ledger_contract.faro)
// ---------------------------------------------------------------------------

#[test]
fn domain1_ledger_contract_happy_path_onfail_rollback_and_violation() {
    let ledger_src = read_repo_file("spec/examples/valid/01_ledger_contract.faro");
    let wrapped_src = format!(
        r#"{ledger_src}

pub fn run_debit_with_state(
    id: u64,
    balance: u64,
    frozen: bool,
    updated_at: u64,
    amount: u64,
) -> (Option<u64>, Option<LedgerErr>, Account) uses [Clock] {{
    let mut acc = Account(id: id, balance: balance, frozen: frozen, updated_at: updated_at)
    return match debit(inout acc, amount) {{
        Ok(new_bal) => (Some(new_bal), None, acc),
        Err(e) => (None, Some(e), acc),
    }}
}}
"#
    );
    let prog = compile_single("01_ledger_contract.faro", &wrapped_src);
    let mut interp = Interpreter::new(
        prog,
        RuntimeConfig {
            contract_mode: ContractMode::All,
            max_steps: 100_000,
            clock_now: 9_999,
        },
    );

    // 1. Happy path: balance reduced, updated_at == clock_now, ensure passes.
    let ok = interp
        .call_fn_by_name(
            "run_debit_with_state",
            vec![
                Value::U64(1),
                Value::U64(100),
                Value::Bool(false),
                Value::U64(42),
                Value::U64(30),
            ],
        )
        .unwrap();
    assert_eq!(
        ok,
        EvalOutcome::Return(Value::Tuple(vec![
            Value::Option(Some(Box::new(Value::U64(70)))),
            Value::Option(None),
            make_account(1, 70, false, 9_999),
        ]))
    );

    // 2. Frozen error path: onfail passes and preserves balance + updated_at.
    let frozen_res = interp
        .call_fn_by_name(
            "run_debit_with_state",
            vec![
                Value::U64(2),
                Value::U64(100),
                Value::Bool(true),
                Value::U64(42),
                Value::U64(30),
            ],
        )
        .unwrap();
    assert_eq!(
        frozen_res,
        EvalOutcome::Return(Value::Tuple(vec![
            Value::Option(None),
            Value::Option(Some(Box::new(Value::Enum {
                enum_name: "LedgerErr".into(),
                variant: "Frozen".into(),
                fields: vec![],
            }))),
            make_account(2, 100, true, 42),
        ]))
    );

    // 3. Insufficient funds error path: onfail passes and preserves balance + updated_at.
    let insuff_res = interp
        .call_fn_by_name(
            "run_debit_with_state",
            vec![
                Value::U64(3),
                Value::U64(25),
                Value::Bool(false),
                Value::U64(77),
                Value::U64(50),
            ],
        )
        .unwrap();
    assert_eq!(
        insuff_res,
        EvalOutcome::Return(Value::Tuple(vec![
            Value::Option(None),
            Value::Option(Some(Box::new(Value::Enum {
                enum_name: "LedgerErr".into(),
                variant: "Insufficient".into(),
                fields: vec![],
            }))),
            make_account(3, 25, false, 77),
        ]))
    );

    // 4. Precondition `require amount > 0` traps ContractViolation.
    let req_trap = interp
        .call_fn_by_name("debit", vec![make_account(4, 100, false, 0), Value::U64(0)])
        .unwrap_err();
    assert_eq!(req_trap.kind, TrapKind::ContractViolation);

    // 5. Mutated/buggy `debit` that updates `updated_at` before failing -> traps on `onfail`!
    let buggy_src = r#"
pub enum LedgerErr { Insufficient, Frozen }

pub struct Account {
    pub id: u64,
    pub balance: u64,
    pub frozen: bool,
    pub updated_at: u64,
}

pub fn buggy_debit(inout acc: Account, amount: u64) -> u64 ! LedgerErr uses [Clock]
contract {
    require amount > 0
    ensure  result == old(acc.balance) - amount
    ensure  acc.balance == result
    onfail  acc.balance == old(acc.balance)
    onfail  acc.updated_at == old(acc.updated_at)
} {
    acc.updated_at = Clock.now()
    if acc.frozen { fail LedgerErr.Frozen }
    if acc.balance < amount { fail LedgerErr.Insufficient }
    acc.balance = acc.balance - amount
    return acc.balance
}
"#;
    let buggy_prog = compile_single("buggy_ledger.faro", buggy_src);
    let mut buggy_interp = Interpreter::new(
        buggy_prog,
        RuntimeConfig {
            contract_mode: ContractMode::All,
            max_steps: 100_000,
            clock_now: 9_999,
        },
    );
    let onfail_trap = buggy_interp
        .call_fn_by_name(
            "buggy_debit",
            vec![make_account(5, 100, true, 42), Value::U64(10)],
        )
        .unwrap_err();
    assert_eq!(onfail_trap.kind, TrapKind::ContractViolation);
}

// ---------------------------------------------------------------------------
// Domain 2: Zero-Alloc Parsers & Store+Handle Graphs
// ---------------------------------------------------------------------------

#[test]
fn domain2_zero_alloc_parsers_view_lexer_kv_lexer_and_http_headers() {
    // 1. spec/examples/valid/02_view_lexer.faro
    let view_lexer_src = read_repo_file("spec/examples/valid/02_view_lexer.faro");
    let view_prog = compile_single("02_view_lexer.faro", &view_lexer_src);
    let mut view_interp = Interpreter::new(view_prog, RuntimeConfig::default());

    assert_eq!(
        view_interp
            .call_fn_by_name(
                "first_and_last",
                vec![Value::Str("alpha beta gamma".into())]
            )
            .unwrap(),
        EvalOutcome::Return(Value::Tuple(vec![some_word("alpha"), some_word("gamma")]))
    );
    assert_eq!(
        view_interp
            .call_fn_by_name("first_and_last", vec![Value::Str("  single  ".into())])
            .unwrap(),
        EvalOutcome::Return(Value::Tuple(
            vec![some_word("single"), some_word("single"),]
        ))
    );
    assert_eq!(
        view_interp
            .call_fn_by_name("first_and_last", vec![Value::Str("   ".into())])
            .unwrap(),
        EvalOutcome::Return(Value::Tuple(
            vec![Value::Option(None), Value::Option(None),]
        ))
    );

    // 2. bench/phase0a/references/faro/p01_kv_lexer.faro
    let kv_src = read_repo_file("bench/phase0a/references/faro/p01_kv_lexer.faro");
    let kv_prog = compile_single("p01_kv_lexer.faro", &kv_src);
    let mut kv_interp = Interpreter::new(kv_prog, RuntimeConfig::default());

    assert_eq!(
        kv_interp
            .call_fn_by_name(
                "first_and_last_tokens",
                vec![Value::Str("a=1 invalid =bad b=two\tc=3\n".into())],
            )
            .unwrap(),
        EvalOutcome::Return(Value::Tuple(vec![some_kv("a", "1"), some_kv("c", "3"),]))
    );
    assert_eq!(
        kv_interp
            .call_fn_by_name(
                "first_and_last_tokens",
                vec![Value::Str("no_equals =empty_key".into())],
            )
            .unwrap(),
        EvalOutcome::Return(Value::Tuple(
            vec![Value::Option(None), Value::Option(None),]
        ))
    );

    // 3. bench/phase0a/references/faro/p03_http_header_parser.faro
    let http_src = read_repo_file("bench/phase0a/references/faro/p03_http_header_parser.faro");
    let http_prog = compile_single("p03_http_header_parser.faro", &http_src);
    let mut http_interp = Interpreter::new(http_prog, RuntimeConfig::default());

    assert_eq!(
        http_interp
            .call_fn_by_name(
                "parse_header_line",
                vec![Value::Str("  Content-Type :  application/json \r".into())],
            )
            .unwrap(),
        EvalOutcome::Return(header_struct("Content-Type", "application/json"))
    );
    assert_eq!(
        http_interp
            .call_fn_by_name("parse_header_line", vec![Value::Str("   \t ".into())])
            .unwrap(),
        EvalOutcome::Fail(Value::Enum {
            enum_name: "HeaderErr".into(),
            variant: "EmptyLine".into(),
            fields: vec![],
        })
    );
    assert_eq!(
        http_interp
            .call_fn_by_name("parse_header_line", vec![Value::Str("BadLine".into())])
            .unwrap(),
        EvalOutcome::Fail(Value::Enum {
            enum_name: "HeaderErr".into(),
            variant: "MissingColon".into(),
            fields: vec![],
        })
    );
    assert_eq!(
        http_interp
            .call_fn_by_name("parse_header_line", vec![Value::Str(" : val".into())])
            .unwrap(),
        EvalOutcome::Fail(Value::Enum {
            enum_name: "HeaderErr".into(),
            variant: "EmptyName".into(),
            fields: vec![],
        })
    );

    let block = "Host: example.com\nX-Trace-Id: abc-123\nAccept: */*\n";
    assert_eq!(
        http_interp
            .call_fn_by_name(
                "find_header_value",
                vec![Value::Str(block.into()), Value::Str("X-Trace-Id".into())],
            )
            .unwrap(),
        EvalOutcome::Return(Value::Option(Some(Box::new(Value::Str("abc-123".into())))))
    );
    assert_eq!(
        http_interp
            .call_fn_by_name(
                "find_header_value",
                vec![Value::Str(block.into()), Value::Str("Authorization".into())],
            )
            .unwrap(),
        EvalOutcome::Return(Value::Option(None))
    );
}

#[test]
fn domain2_store_handle_graph_tree_and_doubly_linked_list() {
    // 1. g01_directed_weighted_graph.faro
    let g01_src = read_repo_file("bench/phase0a/references/faro/g01_directed_weighted_graph.faro");
    let g01_wrapped = format!(
        r#"{g01_src}

pub fn test_graph() -> (bool, bool, u64, u64, bool, bool) uses [Alloc] {{
    let mut st: Store<GraphNode> = Store.new()
    let n1 = add_node(inout st, 10)
    let n2 = add_node(inout st, 20)
    let n3 = add_node(inout st, 30)
    let ok12 = add_edge(inout st, n1, n2, 15)
    let ok13 = add_edge(inout st, n1, n3, 27)
    let _ = st.remove(n3)
    let stale_edge = add_edge(inout st, n1, n3, 99)
    return (
        ok12 && ok13,
        stale_edge,
        total_neighbor_weight(st, n1),
        total_neighbor_weight(st, n2),
        has_outgoing(st, n1),
        has_outgoing(st, n2),
    )
}}
"#
    );
    let mut g01_interp = Interpreter::new(
        compile_single("g01_directed_weighted_graph.faro", &g01_wrapped),
        RuntimeConfig::default(),
    );
    assert_eq!(
        g01_interp.call_fn_by_name("test_graph", vec![]).unwrap(),
        EvalOutcome::Return(Value::Tuple(vec![
            Value::Bool(true),
            Value::Bool(false),
            Value::U64(42),
            Value::U64(0),
            Value::Bool(true),
            Value::Bool(false),
        ]))
    );

    // 2. g02_parent_child_tree.faro
    let g02_src = read_repo_file("bench/phase0a/references/faro/g02_parent_child_tree.faro");
    let g02_wrapped = format!(
        r#"{g02_src}

pub fn test_tree() -> (Option<usize>, Option<usize>, bool, bool, Option<usize>, Option<usize>) uses [Alloc] {{
    let mut st: Store<TreeNode> = Store.new()
    let root = create_root(inout st, 1)
    let c1 = match add_child(inout st, root, 2) {{
        Some(h) => h,
        None => root,
    }}
    let c2 = match add_child(inout st, root, 3) {{
        Some(h) => h,
        None => root,
    }}
    let gc = match add_child(inout st, c1, 4) {{
        Some(h) => h,
        None => root,
    }}
    let d_gc_before = depth_to_root(st, gc)
    let cycle_rejected = reparent(inout st, c1, gc)
    let reparent_ok = reparent(inout st, c1, c2)
    let d_gc_after = depth_to_root(st, gc)

    let _ = st.remove(c2)
    let missing = add_child(inout st, c2, 99)
    let missing_depth = match missing {{
        Some(h) => depth_to_root(st, h),
        None => None,
    }}
    return (
        depth_to_root(st, root),
        d_gc_before,
        cycle_rejected,
        reparent_ok,
        d_gc_after,
        missing_depth,
    )
}}
"#
    );
    let mut g02_interp = Interpreter::new(
        compile_single("g02_parent_child_tree.faro", &g02_wrapped),
        RuntimeConfig::default(),
    );
    assert_eq!(
        g02_interp.call_fn_by_name("test_tree", vec![]).unwrap(),
        EvalOutcome::Return(Value::Tuple(vec![
            Value::Option(Some(Box::new(Value::Usize(0)))),
            Value::Option(Some(Box::new(Value::Usize(2)))),
            Value::Bool(false),
            Value::Bool(true),
            Value::Option(Some(Box::new(Value::Usize(3)))),
            Value::Option(None),
        ]))
    );

    // 3. g03_doubly_linked_store_list.faro
    let g03_src = read_repo_file("bench/phase0a/references/faro/g03_doubly_linked_store_list.faro");
    let g03_wrapped = format!(
        r#"{g03_src}

pub fn test_list() -> (usize, usize, usize, bool, usize, usize) uses [Alloc] {{
    let mut st: Store<ListNode> = Store.new()
    let h1 = push_front(inout st, None, 10)
    let h2 = push_front(inout st, Some(h1), 20)
    let h3 = push_front(inout st, Some(h2), 30)
    let head0: Option<Handle<ListNode>> = Some(h3)
    let len0 = list_len(st, head0)

    // Unlink middle node (h2).
    let head1 = unlink(inout st, head0, h2)
    let len1 = list_len(st, head1)

    // Unlink stale handle (h2 again): must return head1 unchanged.
    let head2 = unlink(inout st, head1, h2)
    let stale_preserved = head2 == head1
    let len2 = list_len(st, head2)

    // Unlink head (h3), leaving [h1].
    let head3 = unlink(inout st, head2, h3)
    let len3 = list_len(st, head3)

    // Unlink tail/last node (h1), leaving empty list.
    let head4 = unlink(inout st, head3, h1)
    let len4 = list_len(st, head4)

    return (len0, len1, len2, stale_preserved, len3, len4)
}}
"#
    );
    let mut g03_interp = Interpreter::new(
        compile_single("g03_doubly_linked_store_list.faro", &g03_wrapped),
        RuntimeConfig::default(),
    );
    assert_eq!(
        g03_interp.call_fn_by_name("test_list", vec![]).unwrap(),
        EvalOutcome::Return(Value::Tuple(vec![
            Value::Usize(3),
            Value::Usize(2),
            Value::Usize(2),
            Value::Bool(true),
            Value::Usize(1),
            Value::Usize(0),
        ]))
    );
}

// ---------------------------------------------------------------------------
// Domain 3: Bare-Metal MMIO Driver & Static Atomic ISR
// ---------------------------------------------------------------------------

#[test]
fn domain3_bare_metal_uart_mmio_and_static_atomic_timer_isr() {
    // 1. spec/examples/valid/06_kernel_uart.faro
    let uart_src = read_repo_file("spec/examples/valid/06_kernel_uart.faro");
    let uart_driver = format!(
        r#"{uart_src}

pub fn send_byte_65() -> Ns16550 uses [Hardware] {{
    let regs: Mmio<Ns16550Regs> = unsafe {{ Hardware.map(0x1000_0000) }}
    let mut uart0 = Ns16550.new(regs)
    with {{ Uart: inout uart0 }} {{
        Uart.write_byte(65)
    }}
    return uart0
}}
"#
    );
    let uart_prog = compile_single("06_kernel_uart.faro", &uart_driver);
    let mut uart_interp = Interpreter::new(uart_prog, RuntimeConfig::default());
    uart_interp
        .mmio_mut()
        .seed_reads(0x1000_0005, vec![0x00, 0x20]);

    let out = uart_interp.call_fn_by_name("send_byte_65", vec![]).unwrap();
    assert!(matches!(
        out,
        EvalOutcome::Return(Value::Struct { ref type_name, .. }) if type_name == "Ns16550"
    ));
    assert_eq!(
        uart_interp.mmio().trace(),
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
                value: 65,
            },
        ]
    );

    // 2. spec/examples/valid/05_systems_static_ffi.faro
    let ffi_src = read_repo_file("spec/examples/valid/05_systems_static_ffi.faro");
    let ffi_driver = format!(
        r#"{ffi_src}

pub fn read_ticks() -> u64 uses [Global] {{
    return TICKS.load(Ordering.Relaxed)
}}
"#
    );
    let ffi_prog = compile_single("05_systems_static_ffi.faro", &ffi_driver);
    let mut ffi_interp = Interpreter::new(ffi_prog, RuntimeConfig::default());

    assert_eq!(
        ffi_interp.call_fn_by_name("read_ticks", vec![]).unwrap(),
        EvalOutcome::Return(Value::U64(0))
    );
    assert_eq!(
        ffi_interp.call_fn_by_name("timer_isr", vec![]).unwrap(),
        EvalOutcome::Return(Value::Unit)
    );
    assert_eq!(
        ffi_interp.call_fn_by_name("timer_isr", vec![]).unwrap(),
        EvalOutcome::Return(Value::Unit)
    );
    assert_eq!(
        ffi_interp.call_fn_by_name("timer_isr", vec![]).unwrap(),
        EvalOutcome::Return(Value::Unit)
    );
    assert_eq!(
        ffi_interp.call_fn_by_name("read_ticks", vec![]).unwrap(),
        EvalOutcome::Return(Value::U64(3))
    );
}

// ---------------------------------------------------------------------------
// Domain 4: Async Services, `with` Capability Doubles, `task.scope`, `unique`
// ---------------------------------------------------------------------------

#[test]
fn domain4_async_service_with_fakedb_and_test_suite() {
    let caps_src = r#"
pub cap Db {
    fn find_user(self, id: u64) -> User ! DbErr uses [Alloc, Async]
    fn insert_order(self, user_id: u64, amount_cents: u64) -> OrderId ! DbErr uses [Alloc, Async]
}

pub cap Backend = [Alloc, Async, Db]
"#;
    let service_src = read_repo_file("spec/examples/valid/07_service_order_test.faro");
    let fakedb_src = r#"
pub struct FakeDb {
    pub has_user: bool,
    pub seeded_user: User,
    pub force_timeout: bool,
    pub next_order_id: u64,
}

impl FakeDb {
    pub fn empty() -> FakeDb {
        return FakeDb(
            has_user: false,
            seeded_user: User(id: 0, name: ""),
            force_timeout: false,
            next_order_id: 1,
        )
    }

    pub fn with_user(id: u64, name: String) -> FakeDb uses [Alloc] {
        return FakeDb(
            has_user: true,
            seeded_user: User(id: id, name: name),
            force_timeout: false,
            next_order_id: 42,
        )
    }

    pub fn timing_out() -> FakeDb {
        return FakeDb(
            has_user: false,
            seeded_user: User(id: 0, name: ""),
            force_timeout: true,
            next_order_id: 1,
        )
    }
}

impl Db for FakeDb {
    fn find_user(self, id: u64) -> User ! DbErr uses [Alloc, Async] {
        if self.force_timeout {
            fail DbErr.Timeout
        }
        if self.has_user && self.seeded_user.id == id {
            return self.seeded_user
        }
        fail DbErr.NotFound
    }

    fn insert_order(self, user_id: u64, amount_cents: u64) -> OrderId ! DbErr uses [Alloc, Async] {
        let _ = user_id
        let _ = amount_cents
        return OrderId(raw: self.next_order_id)
    }
}

@test
fn create_order_succeeds_with_seeded_user() {
    let db = FakeDb.with_user(7, "Alice")
    with { Db: db } {
        let oid = create_order(OrderReq(user_id: 7, amount_cents: 2500)).await
        assert(oid == Ok(OrderId(raw: 42)))
    }
}

@test
fn db_timeout_propagates_through_create_order() {
    let db = FakeDb.timing_out()
    with { Db: db } {
        let r = create_order(OrderReq(user_id: 7, amount_cents: 100)).await
        assert(r == Err(DbErr.Timeout))
    }
}
"#;

    let prog = compile_workspace(&[
        ("caps.faro", caps_src),
        ("07_service_order_test.faro", &service_src),
        ("fake_db.faro", fakedb_src),
    ]);
    let mut interp = Interpreter::new(prog, RuntimeConfig::default());
    let report = interp.run_tests(None);
    assert!(report.ok, "expected all @tests to pass: {report:#?}");
    assert_eq!(report.passed, 3);
    assert_eq!(report.failed, 0);
}

#[test]
fn domain4_unique_auto_discard_on_fail_and_try() {
    let src = r#"
pub enum StepErr { Boom }

pub cap Trace {
    fn log(inout self, tag: u64)
}

pub struct TraceBuf {
    pub tags: Vec<u64>,
}

impl Trace for TraceBuf uses [Alloc] {
    fn log(inout self, tag: u64) {
        self.tags.push(tag)
    }
}

pub unique struct Lease {
    pub id: u64,
}

impl Lease {
    pub fn acquire(id: u64) -> Lease {
        return Lease(id: id)
    }

    pub fn discard(take self) uses [Trace] {
        Trace.log(self.id)
    }
}

fn fallible_step(should_fail: bool) -> u64 ! StepErr {
    let inner = Lease.acquire(99)
    if should_fail {
        fail StepErr.Boom
    }
    inner.discard()
    return 1
}

pub fn run_unwind(should_fail: bool) -> (Option<u64>, Vec<u64>) uses [Alloc] {
    let mut buf = TraceBuf(tags: Vec.new())
    let mut out: Option<u64> = None
    with { Trace: inout buf } {
        let res = run_with_leases(should_fail)
        out = match res {
            Ok(v) => Some(v),
            Err(_) => None,
        }
    }
    return (out, buf.tags)
}

fn run_with_leases(should_fail: bool) -> u64 ! StepErr {
    let a = Lease.acquire(1)
    let b = Lease.acquire(2)
    let v = fallible_step(should_fail)?
    b.discard()
    a.discard()
    return v
}
"#;
    let prog = compile_single("unique_discard.faro", src);
    let mut interp = Interpreter::new(prog, RuntimeConfig::default());

    // Failure path: `inner` (99) discarded inside `fallible_step`, then `b` (2) and `a` (1)
    // discarded in reverse LIFO order during `?` unwind in `run_with_leases`.
    assert_eq!(
        interp
            .call_fn_by_name("run_unwind", vec![Value::Bool(true)])
            .unwrap(),
        EvalOutcome::Return(Value::Tuple(vec![
            Value::Option(None),
            Value::Vec(vec![Value::U64(99), Value::U64(2), Value::U64(1)]),
        ]))
    );

    // Success path: explicit discards in order 99, 2, 1.
    assert_eq!(
        interp
            .call_fn_by_name("run_unwind", vec![Value::Bool(false)])
            .unwrap(),
        EvalOutcome::Return(Value::Tuple(vec![
            Value::Option(Some(Box::new(Value::U64(1)))),
            Value::Vec(vec![Value::U64(99), Value::U64(2), Value::U64(1)]),
        ]))
    );
}

#[test]
fn domain4_task_scope_cooperative_spawn_and_error_cancellation() {
    let sp = Span::new("task_scope.faro", 0, 0);
    let base_src = r#"
pub enum ScopeErr { Aborted }

pub static mut CANCEL_LOG: Vec<u64> = Vec.new()

pub unique struct Resource {
    pub id: u64,
}

impl Resource {
    pub fn discard(take self) uses [Global, RawMem, Alloc] {
        unsafe {
            CANCEL_LOG.push(self.id)
        }
    }
}

pub fn read_cancel_log() -> Vec<u64> uses [Global, RawMem, Alloc] {
    unsafe {
        return CANCEL_LOG.copy()
    }
}
"#;
    let mut prog = compile_single("task_scope.faro", base_src);

    // Helper: closure `add_n(inout total, delta)`
    let make_adder_task = |prog: &mut MirProgram, name: &str, delta: i64| {
        let mut f = MirFn::new(name, "task_scope.faro", Ty::Prim(PrimTy::Unit), sp.clone());
        f.is_closure = true;
        let cap = f.alloc_local(
            Some("total".into()),
            Ty::Named {
                name: "MutRef".into(),
                args: vec![Ty::Prim(PrimTy::I64)],
            },
            true,
            false,
        );
        f.params.push(MirParam {
            local: cap,
            name: "total".into(),
            mode: ParamMode::Borrow,
            ty: Ty::Named {
                name: "MutRef".into(),
                args: vec![Ty::Prim(PrimTy::I64)],
            },
        });
        let cur = f.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
        let next = f.alloc_local(None, Ty::Prim(PrimTy::I64), false, false);
        f.push_stmt(
            f.entry_block(),
            MirStmt::Assign(
                Place::local(cur),
                Rvalue::Use(Operand::Copy(
                    Place::local(cap).with_projection(Projection::Deref),
                )),
            ),
        );
        f.push_stmt(
            f.entry_block(),
            MirStmt::Assign(
                Place::local(next),
                Rvalue::Binary(
                    BinaryOp::Add,
                    Operand::Copy(Place::local(cur)),
                    Operand::Const(MirConst::Int(delta.into(), Ty::Prim(PrimTy::I64))),
                ),
            ),
        );
        f.push_stmt(
            f.entry_block(),
            MirStmt::Assign(
                Place::local(cap).with_projection(Projection::Deref),
                Rvalue::Use(Operand::Move(Place::local(next))),
            ),
        );
        f.set_terminator(
            f.entry_block(),
            Terminator::Return(Operand::Const(MirConst::Unit)),
        );
        prog.alloc_fn(f)
    };

    let t1_id = make_adder_task(&mut prog, "task_add_10", 10);
    let t2_id = make_adder_task(&mut prog, "task_add_25", 25);

    // Cooperative success `scope_body_ok(total_ref, s)` spawning t1 and t2.
    let mut body_ok = MirFn::new(
        "scope_body_ok",
        "task_scope.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    body_ok.is_closure = true;
    let b_cap = body_ok.alloc_local(
        Some("total_ref".into()),
        Ty::Named {
            name: "MutRef".into(),
            args: vec![Ty::Prim(PrimTy::I64)],
        },
        false,
        false,
    );
    let b_scope = body_ok.alloc_local(
        Some("s".into()),
        Ty::Named {
            name: "TaskScope".into(),
            args: vec![],
        },
        false,
        false,
    );
    body_ok.params.push(MirParam {
        local: b_cap,
        name: "total_ref".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Named {
            name: "MutRef".into(),
            args: vec![Ty::Prim(PrimTy::I64)],
        },
    });
    body_ok.params.push(MirParam {
        local: b_scope,
        name: "s".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Named {
            name: "TaskScope".into(),
            args: vec![],
        },
    });
    let c1 = body_ok.alloc_local(None, Ty::Error, false, false);
    let c2 = body_ok.alloc_local(None, Ty::Error, false, false);
    let d1 = body_ok.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let d2 = body_ok.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    body_ok.push_stmt(
        body_ok.entry_block(),
        MirStmt::Assign(
            Place::local(c1),
            Rvalue::Closure {
                fn_id: t1_id,
                captures: vec![("total".into(), Operand::Copy(Place::local(b_cap)))],
            },
        ),
    );
    body_ok.push_stmt(
        body_ok.entry_block(),
        MirStmt::Assign(
            Place::local(c2),
            Rvalue::Closure {
                fn_id: t2_id,
                captures: vec![("total".into(), Operand::Copy(Place::local(b_cap)))],
            },
        ),
    );
    let bb_spawn2 = body_ok.alloc_block();
    let bb_ret = body_ok.alloc_block();
    body_ok.set_terminator(
        body_ok.entry_block(),
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "TaskScope".into(),
                method: "spawn".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(b_scope)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Move(Place::local(c1)),
                    inout_place: None,
                },
            ],
            dst: Place::local(d1),
            next_bb: bb_spawn2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    body_ok.set_terminator(
        bb_spawn2,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "TaskScope".into(),
                method: "spawn_parallel".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(b_scope)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Move(Place::local(c2)),
                    inout_place: None,
                },
            ],
            dst: Place::local(d2),
            next_bb: bb_ret,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    body_ok.set_terminator(bb_ret, Terminator::Return(Operand::Const(MirConst::Unit)));
    let body_ok_id = prog.alloc_fn(body_ok);

    let mut run_ok = MirFn::new(
        "run_scope_ok",
        "task_scope.faro",
        Ty::Prim(PrimTy::I64),
        sp.clone(),
    );
    run_ok.is_pub = true;
    let total = run_ok.alloc_local(Some("total".into()), Ty::Prim(PrimTy::I64), true, false);
    let total_ref = run_ok.alloc_local(
        None,
        Ty::Named {
            name: "MutRef".into(),
            args: vec![Ty::Prim(PrimTy::I64)],
        },
        false,
        false,
    );
    let closure = run_ok.alloc_local(None, Ty::Error, false, false);
    let dst = run_ok.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    run_ok.push_stmt(
        run_ok.entry_block(),
        MirStmt::Assign(
            Place::local(total),
            Rvalue::Use(Operand::Const(MirConst::Int(5, Ty::Prim(PrimTy::I64)))),
        ),
    );
    run_ok.push_stmt(
        run_ok.entry_block(),
        MirStmt::Assign(
            Place::local(total_ref),
            Rvalue::PlaceRef {
                place: Place::local(total),
                is_mut: true,
            },
        ),
    );
    run_ok.push_stmt(
        run_ok.entry_block(),
        MirStmt::Assign(
            Place::local(closure),
            Rvalue::Closure {
                fn_id: body_ok_id,
                captures: vec![("total_ref".into(), Operand::Move(Place::local(total_ref)))],
            },
        ),
    );
    let ok_done = run_ok.alloc_block();
    run_ok.set_terminator(
        run_ok.entry_block(),
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "task".into(),
                method: "scope".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(closure)),
                inout_place: None,
            }],
            dst: Place::local(dst),
            next_bb: ok_done,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    run_ok.set_terminator(
        ok_done,
        Terminator::Return(Operand::Copy(Place::local(total))),
    );
    prog.alloc_fn(run_ok);

    // Cancellation path: first task fails with ScopeErr.Aborted; queued tasks capturing
    // Resource(101) and Resource(202) are cancelled in reverse order and auto-discarded.
    let mut task_fail = MirFn::new(
        "task_fail",
        "task_scope.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    task_fail.is_closure = true;
    task_fail.is_fallible = true;
    let err_l = task_fail.alloc_local(
        None,
        Ty::Named {
            name: "ScopeErr".into(),
            args: vec![],
        },
        false,
        false,
    );
    task_fail.push_stmt(
        task_fail.entry_block(),
        MirStmt::Assign(
            Place::local(err_l),
            Rvalue::Enum {
                enum_name: "ScopeErr".into(),
                variant: "Aborted".into(),
                fields: vec![],
            },
        ),
    );
    task_fail.set_terminator(
        task_fail.entry_block(),
        Terminator::Fail(Operand::Move(Place::local(err_l))),
    );
    let task_fail_id = prog.alloc_fn(task_fail);

    let mut task_held = MirFn::new(
        "task_held",
        "task_scope.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    task_held.is_closure = true;
    let res_param = task_held.alloc_local(
        Some("res".into()),
        Ty::Named {
            name: "Resource".into(),
            args: vec![],
        },
        false,
        true,
    );
    task_held.params.push(MirParam {
        local: res_param,
        name: "res".into(),
        mode: ParamMode::Take,
        ty: Ty::Named {
            name: "Resource".into(),
            args: vec![],
        },
    });
    task_held.set_terminator(
        task_held.entry_block(),
        Terminator::Return(Operand::Const(MirConst::Unit)),
    );
    let task_held_id = prog.alloc_fn(task_held);

    let mut body_cancel = MirFn::new(
        "scope_body_cancel",
        "task_scope.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    body_cancel.is_closure = true;
    let bc_scope = body_cancel.alloc_local(
        Some("s".into()),
        Ty::Named {
            name: "TaskScope".into(),
            args: vec![],
        },
        false,
        false,
    );
    body_cancel.params.push(MirParam {
        local: bc_scope,
        name: "s".into(),
        mode: ParamMode::Borrow,
        ty: Ty::Named {
            name: "TaskScope".into(),
            args: vec![],
        },
    });
    let r1 = body_cancel.alloc_local(
        None,
        Ty::Named {
            name: "Resource".into(),
            args: vec![],
        },
        false,
        true,
    );
    let r2 = body_cancel.alloc_local(
        None,
        Ty::Named {
            name: "Resource".into(),
            args: vec![],
        },
        false,
        true,
    );
    let cf = body_cancel.alloc_local(None, Ty::Error, false, false);
    let ch1 = body_cancel.alloc_local(None, Ty::Error, false, false);
    let ch2 = body_cancel.alloc_local(None, Ty::Error, false, false);
    let sd1 = body_cancel.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let sd2 = body_cancel.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let sd3 = body_cancel.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    body_cancel.push_stmt(
        body_cancel.entry_block(),
        MirStmt::Assign(
            Place::local(r1),
            Rvalue::Struct {
                type_name: "Resource".into(),
                fields: vec![(
                    "id".into(),
                    Operand::Const(MirConst::Int(101, Ty::Prim(PrimTy::U64))),
                )],
            },
        ),
    );
    body_cancel.push_stmt(
        body_cancel.entry_block(),
        MirStmt::Assign(
            Place::local(r2),
            Rvalue::Struct {
                type_name: "Resource".into(),
                fields: vec![(
                    "id".into(),
                    Operand::Const(MirConst::Int(202, Ty::Prim(PrimTy::U64))),
                )],
            },
        ),
    );
    body_cancel.push_stmt(
        body_cancel.entry_block(),
        MirStmt::Assign(
            Place::local(cf),
            Rvalue::Closure {
                fn_id: task_fail_id,
                captures: vec![],
            },
        ),
    );
    body_cancel.push_stmt(
        body_cancel.entry_block(),
        MirStmt::Assign(
            Place::local(ch1),
            Rvalue::Closure {
                fn_id: task_held_id,
                captures: vec![("res".into(), Operand::Move(Place::local(r1)))],
            },
        ),
    );
    body_cancel.push_stmt(
        body_cancel.entry_block(),
        MirStmt::Assign(
            Place::local(ch2),
            Rvalue::Closure {
                fn_id: task_held_id,
                captures: vec![("res".into(), Operand::Move(Place::local(r2)))],
            },
        ),
    );
    let sbb2 = body_cancel.alloc_block();
    let sbb3 = body_cancel.alloc_block();
    let sbb_ret = body_cancel.alloc_block();
    body_cancel.set_terminator(
        body_cancel.entry_block(),
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "TaskScope".into(),
                method: "spawn".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(bc_scope)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Move(Place::local(cf)),
                    inout_place: None,
                },
            ],
            dst: Place::local(sd1),
            next_bb: sbb2,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    body_cancel.set_terminator(
        sbb2,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "TaskScope".into(),
                method: "spawn".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(bc_scope)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Move(Place::local(ch1)),
                    inout_place: None,
                },
            ],
            dst: Place::local(sd2),
            next_bb: sbb3,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    body_cancel.set_terminator(
        sbb3,
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "TaskScope".into(),
                method: "spawn_parallel".into(),
            },
            args: vec![
                MirArg {
                    operand: Operand::Copy(Place::local(bc_scope)),
                    inout_place: None,
                },
                MirArg {
                    operand: Operand::Move(Place::local(ch2)),
                    inout_place: None,
                },
            ],
            dst: Place::local(sd3),
            next_bb: sbb_ret,
            unwind_fail_bb: None,
            span: sp.clone(),
        },
    );
    body_cancel.set_terminator(sbb_ret, Terminator::Return(Operand::Const(MirConst::Unit)));
    let body_cancel_id = prog.alloc_fn(body_cancel);

    let mut run_cancel = MirFn::new(
        "run_scope_cancel",
        "task_scope.faro",
        Ty::Prim(PrimTy::Unit),
        sp.clone(),
    );
    run_cancel.is_pub = true;
    run_cancel.is_fallible = true;
    let rc_closure = run_cancel.alloc_local(None, Ty::Error, false, false);
    let rc_dst = run_cancel.alloc_local(None, Ty::Prim(PrimTy::Unit), false, false);
    let rc_err = run_cancel.alloc_local(None, Ty::Error, false, false);
    run_cancel.push_stmt(
        run_cancel.entry_block(),
        MirStmt::Assign(
            Place::local(rc_closure),
            Rvalue::Closure {
                fn_id: body_cancel_id,
                captures: vec![],
            },
        ),
    );
    let rc_ok = run_cancel.alloc_block();
    let rc_fail = run_cancel.alloc_block();
    run_cancel.set_terminator(
        run_cancel.entry_block(),
        Terminator::Call {
            callee: MirCallee::Builtin {
                target: "task".into(),
                method: "scope".into(),
            },
            args: vec![MirArg {
                operand: Operand::Move(Place::local(rc_closure)),
                inout_place: None,
            }],
            dst: Place::local(rc_dst),
            next_bb: rc_ok,
            unwind_fail_bb: Some(rc_fail),
            span: sp,
        },
    );
    run_cancel.set_terminator(rc_ok, Terminator::Return(Operand::Const(MirConst::Unit)));
    run_cancel.push_stmt(
        rc_fail,
        MirStmt::Assign(
            Place::local(rc_err),
            Rvalue::Use(Operand::Move(Place::local(rc_dst))),
        ),
    );
    run_cancel.set_terminator(
        rc_fail,
        Terminator::Fail(Operand::Move(Place::local(rc_err))),
    );
    prog.alloc_fn(run_cancel);

    let mut interp = Interpreter::new(prog, RuntimeConfig::default());
    assert_eq!(
        interp.call_fn_by_name("run_scope_ok", vec![]).unwrap(),
        EvalOutcome::Return(Value::I64(40))
    );
    assert_eq!(
        interp.call_fn_by_name("run_scope_cancel", vec![]).unwrap(),
        EvalOutcome::Fail(Value::Enum {
            enum_name: "ScopeErr".into(),
            variant: "Aborted".into(),
            fields: vec![],
        })
    );
    assert_eq!(
        interp.call_fn_by_name("read_cancel_log", vec![]).unwrap(),
        EvalOutcome::Return(Value::Vec(vec![Value::U64(202), Value::U64(101)]))
    );
}

// ---------------------------------------------------------------------------
// Domain 5: UI Signal<T> & View Tree
// ---------------------------------------------------------------------------

#[test]
fn domain5_ui_counter_view_and_login_form() {
    // 1. spec/examples/valid/08_ui_counter_view.faro
    let counter_src = read_repo_file("spec/examples/valid/08_ui_counter_view.faro");
    let counter_prog = compile_single("08_ui_counter_view.faro", &counter_src);
    let mut counter_interp = Interpreter::new(counter_prog, RuntimeConfig::default());

    let sig = counter_interp.ui_mut().create(Value::I32(0), "i32".into());
    let EvalOutcome::Return(Value::View(view0)) = counter_interp
        .call_fn_by_name("counter_view", vec![sig.clone()])
        .unwrap()
    else {
        panic!("expected ViewNode from counter_view");
    };
    let ViewNode::VStack { gap, children } = &view0 else {
        panic!("expected ViewNode::VStack, got {view0:?}");
    };
    assert_eq!(*gap, 12);
    assert_eq!(children.len(), 2);
    assert_eq!(
        children[0],
        ViewNode::Text {
            content: "Count: 0".into(),
        }
    );
    assert!(matches!(
        &children[1],
        ViewNode::Button { label, .. } if label == "Increment"
    ));

    assert!(counter_interp
        .fire_button_click(&view0, "Increment")
        .unwrap());
    let EvalOutcome::Return(Value::View(view1)) = counter_interp
        .call_fn_by_name("counter_view", vec![sig])
        .unwrap()
    else {
        panic!("expected ViewNode from counter_view after click");
    };
    let ViewNode::VStack { children, .. } = &view1 else {
        panic!("expected ViewNode::VStack, got {view1:?}");
    };
    assert_eq!(
        children[0],
        ViewNode::Text {
            content: "Count: 1".into(),
        }
    );

    // 2. bench/phase0a/references/faro/u01_login_form.faro
    let login_src = read_repo_file("bench/phase0a/references/faro/u01_login_form.faro");
    let login_prog = compile_single("u01_login_form.faro", &login_src);
    let mut login_interp = Interpreter::new(login_prog, RuntimeConfig::default());

    let EvalOutcome::Return(state) = login_interp
        .call_fn_by_name("init_login_state", vec![])
        .unwrap()
    else {
        panic!("expected LoginState");
    };
    assert_eq!(
        login_interp
            .call_fn_by_name("is_login_valid", vec![state.clone()])
            .unwrap(),
        EvalOutcome::Return(Value::Bool(false))
    );

    let EvalOutcome::Return(Value::View(lview0)) = login_interp
        .call_fn_by_name("login_view", vec![state.clone()])
        .unwrap()
    else {
        panic!("expected ViewNode from login_view");
    };
    let ViewNode::VStack {
        gap: lgap,
        children: lchildren,
    } = &lview0
    else {
        panic!("expected VStack, got {lview0:?}");
    };
    assert_eq!(*lgap, 8);
    assert_eq!(
        lchildren.last().unwrap(),
        &ViewNode::Text {
            content: "Invalid".into(),
        }
    );

    assert!(login_interp
        .fire_input_change(&lview0, 0, "alice@faro.dev".into())
        .unwrap());
    assert!(login_interp
        .fire_input_change(&lview0, 1, "secret123".into())
        .unwrap());

    assert_eq!(
        login_interp
            .call_fn_by_name("is_login_valid", vec![state.clone()])
            .unwrap(),
        EvalOutcome::Return(Value::Bool(true))
    );

    let EvalOutcome::Return(Value::View(lview1)) = login_interp
        .call_fn_by_name("login_view", vec![state.clone()])
        .unwrap()
    else {
        panic!("expected ViewNode from login_view after valid input");
    };
    let ViewNode::VStack {
        children: lchildren1,
        ..
    } = &lview1
    else {
        panic!("expected VStack");
    };
    assert_eq!(
        lchildren1.last().unwrap(),
        &ViewNode::Text {
            content: "Valid".into(),
        }
    );

    assert!(login_interp.fire_checkbox_toggle(&lview1, 0, true).unwrap());
    assert!(login_interp.fire_button_click(&lview1, "Sign In").unwrap());

    let EvalOutcome::Return(Value::View(lview2)) = login_interp
        .call_fn_by_name("login_view", vec![state])
        .unwrap()
    else {
        panic!("expected ViewNode from login_view after submit");
    };
    let ViewNode::VStack {
        children: lchildren2,
        ..
    } = &lview2
    else {
        panic!("expected VStack");
    };
    assert_eq!(
        lchildren2.last().unwrap(),
        &ViewNode::Text {
            content: "Submitted".into(),
        }
    );
}

// ---------------------------------------------------------------------------
// Domain 6: Verified Pure Functions (spec/examples/valid/09_verify_find.faro)
// ---------------------------------------------------------------------------

#[test]
fn domain6_verified_find_quantifier_loop_invariants_and_decreases() {
    let find_src = read_repo_file("spec/examples/valid/09_verify_find.faro");
    let find_prog = compile_single("09_verify_find.faro", &find_src);
    let mut interp = Interpreter::new(find_prog, RuntimeConfig::default());

    let slice = Value::slice_from_vec(vec![Value::U32(10), Value::U32(20), Value::U32(30)]);
    assert_eq!(
        interp
            .call_fn_by_name("find", vec![slice.clone(), Value::U32(20)])
            .unwrap(),
        EvalOutcome::Return(Value::Option(Some(Box::new(Value::Usize(1)))))
    );
    assert_eq!(
        interp
            .call_fn_by_name("find", vec![slice, Value::U32(99)])
            .unwrap(),
        EvalOutcome::Return(Value::Option(None))
    );

    let empty = Value::slice_from_vec(vec![]);
    assert_eq!(
        interp
            .call_fn_by_name("find", vec![empty, Value::U32(42)])
            .unwrap(),
        EvalOutcome::Return(Value::Option(None))
    );

    let dups = Value::slice_from_vec(vec![Value::U32(7), Value::U32(7), Value::U32(9)]);
    assert_eq!(
        interp
            .call_fn_by_name("find", vec![dups, Value::U32(7)])
            .unwrap(),
        EvalOutcome::Return(Value::Option(Some(Box::new(Value::Usize(0)))))
    );
}

#[test]
fn domain4_source_level_task_scope_and_spawn() {
    let src = r#"
pub fn async_bump(x: u64) -> u64 uses [Async] {
    return x + 1
}

pub fn add_pair(a: u64, b: u64) -> u64 uses [Async] {
    let mut sum: u64 = 0
    let done: u64 = task.scope(|s| {
        s.spawn(|| {
            sum = sum + async_bump(a).await
        })
        s.spawn_parallel(|| {
            sum = sum + b
        })
        return 1
    }).await
    return sum + done
}
"#;
    let prog = compile_single("task_scope_source.faro", src);
    let mut interp = Interpreter::new(prog, RuntimeConfig::default());
    assert_eq!(
        interp
            .call_fn_by_name("add_pair", vec![Value::U64(17), Value::U64(25)])
            .unwrap(),
        EvalOutcome::Return(Value::U64(44))
    );
}

// ---------------------------------------------------------------------------
// Hosted OS Capabilities & StringBuilder
// ---------------------------------------------------------------------------

#[test]
fn string_builder_lifecycle_and_operations() {
    let src = r#"
pub fn build_greeting(name: str) -> (bool, usize, bool, String) uses [Alloc] {
    let mut sb = StringBuilder.new()
    let empty_before = sb.is_empty()
    sb.push_str("hello, ")
    sb.push_str(name)
    sb.push_byte(33)
    let len_after = sb.len()
    let empty_after = sb.is_empty()
    let result = sb.finish()
    return (empty_before, len_after, empty_after, result)
}
"#;
    let prog = compile_single("string_builder.faro", src);
    let mut interp = Interpreter::new(prog, RuntimeConfig::default());
    assert_eq!(
        interp
            .call_fn_by_name("build_greeting", vec![Value::Str("faro".into())])
            .unwrap(),
        EvalOutcome::Return(Value::Tuple(vec![
            Value::Bool(true),
            Value::Usize(12),
            Value::Bool(false),
            Value::Str("hello, faro!".into()),
        ]))
    );
}

#[test]
fn hosted_main_os_capabilities_fs_env_process_and_io() {
    let tmp_dir = std::env::temp_dir().join(format!("faro_mir_os_caps_{}", std::process::id()));
    fs::create_dir_all(&tmp_dir).unwrap();
    let file_path = tmp_dir.join("sample.txt");
    let missing_path = tmp_dir.join("does_not_exist.txt");
    let file_path_str = file_path.to_str().unwrap().replace('\\', "\\\\");
    let tmp_dir_str = tmp_dir.to_str().unwrap().replace('\\', "\\\\");
    let missing_path_str = missing_path.to_str().unwrap().replace('\\', "\\\\");

    let src = format!(
        r#"
pub fn main() -> i32 uses [Alloc, Fs, Env, Process, Io] {{
    let mut sb = StringBuilder.new()
    sb.push_str("hello")
    sb.push_byte(32)
    sb.push_str("world")
    let content = sb.finish()

    match Fs.write("{file_path_str}", content.as_str()) {{
        Ok(_) => {{}}
        Err(_) => {{ return 10 }}
    }}

    if !Fs.exists("{file_path_str}") || Fs.is_dir("{file_path_str}") {{
        return 11
    }}
    if !Fs.is_dir("{tmp_dir_str}") {{
        return 12
    }}

    let read_back = match Fs.read_to_string("{file_path_str}") {{
        Ok(s) => s,
        Err(_) => {{ return 13 }}
    }}
    if read_back != "hello world" {{
        return 14
    }}

    let missing_ok = match Fs.read_to_string("{missing_path_str}") {{
        Ok(_) => false,
        Err(e) => match e {{
            IoErr.NotFound => true,
            _ => false,
        }},
    }}
    if !missing_ok {{
        return 15
    }}

    let argv = Env.args()
    if argv.is_empty() {{
        return 16
    }}
    match Env.var("PATH") {{
        Some(v) => {{
            if v.is_empty() {{
                return 17
            }}
        }}
        None => {{ return 18 }}
    }}

    let out = match Process.exec("/bin/echo", ["faro-mir-ok"]) {{
        Ok(o) => o,
        Err(_) => {{ return 19 }}
    }}
    if out.code != 0 || out.stdout.as_str().trim() != "faro-mir-ok" {{
        return 20
    }}

    Io.print("")
    Io.eprint("")
    return 0
}}
"#
    );

    let prog = compile_single("os_caps_main.faro", &src);
    let mut interp = Interpreter::new(prog, RuntimeConfig::default());
    let res = interp.run_main().unwrap();
    let _ = fs::remove_dir_all(&tmp_dir);
    assert_eq!(res, EvalOutcome::Return(Value::I32(0)));
}

#[test]
fn os_capabilities_support_with_fake_override_and_io_exit_trap() {
    let src = r#"
pub struct FakeFs {
    pub content: String,
}

impl Fs for FakeFs {
    fn read_to_string(self, _path: str) -> String ! IoErr uses [Alloc] {
        return self.content
    }
    fn write(self, _path: str, _content: str) -> () ! IoErr {}
    fn exists(self, _path: str) -> bool { return true }
    fn is_dir(self, _path: str) -> bool { return false }
}

pub fn read_via_fake() -> String ! IoErr uses [Alloc] {
    let fake = FakeFs(content: String.concat(["mock", "-data"]))
    with { Fs: fake } {
        return Fs.read_to_string("/nonexistent/path")?
    }
}

pub fn main() -> Never uses [Io] {
    Io.exit(42)
}
"#;
    let prog = compile_single("fake_fs_and_exit.faro", src);
    let mut interp = Interpreter::new(prog, RuntimeConfig::default());
    assert_eq!(
        interp.call_fn_by_name("read_via_fake", vec![]).unwrap(),
        EvalOutcome::Return(Value::Str("mock-data".into()))
    );
    let exit_err = interp.run_main().unwrap_err();
    assert!(
        exit_err.message.contains("Io.exit(42)"),
        "unexpected trap: {exit_err}"
    );
}
