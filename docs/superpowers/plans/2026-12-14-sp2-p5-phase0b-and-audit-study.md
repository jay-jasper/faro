# SP2 Plan 5: Phase 0b AI Writability Benchmark (§12.2) & Human Audit Study Kit (§12.3)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver the complete **Phase 0b AI writability benchmark** (§12.2: 30 executable problems across 4 domains with hidden reference `@test` harnesses running on `faro test` / MIR interpreter, Rust/Zig baseline support, and §12.2 gate reporting) and the **Human Audit defect-seeding study kit** (§12.3: 4 cross-layer compiling modules with planted defects, `faro audit` views, Rust control equivalents, 4-question 60-second rubric, and scoring script).

**Architecture:**
- `spec/std/phase0a_prelude.faro` + `crates/faro-types/src/symbols.rs`: adds `TaskScope` and `mod task { pub fn scope(...) }` so source-level Domain 4 `task.scope` programs compile end-to-end through `faro check` -> `faro-mir` -> `faro test`.
- `bench/phase0b/`:
  - `manifest.json`: 30 problems across 4 categories (`bare_metal`: 7, `algorithms`: 8, `services`: 8, `ui`: 7), with `>= 30%` (9 problems) tagged `third_party_holdout: true` and core contract problems tagged `core_contract: true` (`>= 80%` kill-rate gate).
  - `prompts/*.md`: 30 clean language-neutral problem prompts.
  - `tests/*_test.faro`: 30 hidden reference `@test` suites executed via `faro test --json <candidate.faro> <hidden_test.faro>`.
  - `references/faro/*.faro`: 30 gold-standard Faro reference solutions verified via `faro test --json` (and `faro test --verify --json` for core contract problems).
- `crates/faro-mir/tests/phase0b_corpus_tests.rs`: binds all 30 Phase 0b gold references + hidden test harnesses into `cargo test --workspace --locked`.
- `tools/phase0b/`: pure Python 3 stdlib evaluation runner (`eval_runner.py`), checker (`checker.py`), §12.2 gate report (`gate_report.py`), and one-command verifier (`verify_suite.py`).
- `bench/audit_study/` + `tools/audit_study/score_study.py`: 4 cross-layer compiling Faro modules with 2–3 planted defects each, matching Rust control modules, `defects.json` ground truth + 4-question 60s rubric, and automated §12.3 study scorer.

**Tech Stack:** Pure Rust 2021 stdlib + Pure Python 3 stdlib (zero third-party crates or pip packages).

**Global Constraints:**
- Zero third-party Rust crates and zero third-party Python packages.
- All 30 Phase 0b Faro references + hidden tests MUST pass `faro test --json` with 0 diagnostics and 100% `@test` pass rate.
- Core contract Phase 0b references MUST achieve `>= 80%` Tier 2 contract kill rate under `faro test --verify --json`.
- All 4 Human Audit modules MUST compile cleanly under `faro check --json` (0 diagnostics — compiling planted defects!) while every planted defect is auditable from `faro audit`.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `python3 -B -m unittest discover -s tools/tests`, `tools/ll1_check.py`, `tools/check_primer_budget.py`, `tools/phase0a/verify_suite.py`, and `tools/phase0b/verify_suite.py` MUST all pass cleanly.

---

### Task 1: Prelude `task.scope` Support + Phase 0b Manifest & 30 Prompts

**Files:**
- Modify: `spec/std/phase0a_prelude.faro` (add `pub view struct TaskScope {}` with `spawn` / `spawn_parallel`, and `mod task { pub fn scope(...) }`)
- Modify: `crates/faro-mir/tests/interp_tests.rs` (optional: keep existing test passing; source-level `task.scope` test will also be verified!)
- Create: `bench/phase0b/manifest.json`
- Create: `bench/phase0b/prompts/{b01..b07,a01..a08,s01..s08,v01..v07}.md` (30 prompt files)

**Interfaces:**
- `bench/phase0b/manifest.json` schema:
  ```json
  {
    "version": "phase0b-v1",
    "gate": {
      "min_pass_at_3": 0.85,
      "min_repair_round_reduction_vs_rust": 0.30,
      "max_repeated_error_code_problems": 3,
      "min_core_contract_kill_rate": 0.80,
      "min_third_party_holdout_ratio": 0.30,
      "max_repair_rounds": 3,
      "min_samples_per_problem": 5
    },
    "problems": [ ... 30 entries ... ]
  }
  ```
- 30 problems:
  - `bare_metal` (`b01`–`b07`, 7): `b01_uart_tx_driver`, `b02_gpio_pin_ctrl`, `b03_timer_compare`, `b04_spi_shift_reg`, `b05_dma_ring_desc`, `b06_irq_mask_ack`, `b07_watchdog_feeder`.
  - `algorithms` (`a01`–`a08`, 8): `a01_binary_search_verified`, `a02_rle_codec`, `a03_csv_field_count`, `a04_http_status_line`, `a05_bounded_ring_buf`, `a06_topo_ready_count`, `a07_interval_overlap`, `a08_bracket_balance`.
  - `services` (`s01`–`s08`, 8): `s01_order_service_db`, `s02_ledger_transfer_atomic`, `s03_rate_limiter_clock`, `s04_cache_aside_service`, `s05_retry_backoff_rpc`, `s06_task_scope_fanout`, `s07_circuit_breaker`, `s08_unique_lease_guard`.
  - `ui` (`v01`–`v07`, 7): `v01_counter_panel`, `v02_login_validation`, `v03_todo_filter_view`, `v04_step_wizard`, `v05_cart_totals`, `v06_settings_dirty_reset`, `v07_tab_banner_view`.
- Mark 9 problems (`30%`) `"third_party_holdout": true`, and mark 6 core contract problems (`a01`, `a05`, `a07`, `s02`, `s03`, `s07`) `"core_contract": true`.

- [ ] **Step 1: Add `TaskScope` and `mod task` to `spec/std/phase0a_prelude.faro` and verify `ll1_check.py`, `check_primer_budget.py`, `cargo test --workspace --locked`, and `tools/phase0a/verify_suite.py` stay 100% green**
- [ ] **Step 2: Create `bench/phase0b/manifest.json` and all 30 problem prompts in `bench/phase0b/prompts/`**
- [ ] **Step 3: Commit Task 1**

---

### Task 2: 30 Hidden `@test` Harnesses, 30 Gold Faro References & `phase0b_corpus_tests.rs`

**Files:**
- Create: `bench/phase0b/tests/{id}_test.faro` (30 hidden reference `@test` harnesses)
- Create: `bench/phase0b/references/faro/{id}.faro` (30 gold-standard Faro reference solutions)
- Create: `crates/faro-mir/tests/phase0b_corpus_tests.rs`

**Interfaces:**
- Every pair `(references/faro/{id}.faro, tests/{id}_test.faro)` MUST pass:
  - `check_workspace_detailed` with 0 diagnostics
  - `lower_workspace` + `Interpreter::run_tests(None)` with `report.ok == true` and `report.passed >= 2` (real behavioral assertions, not trivial `assert(true)`!)
- Every `"core_contract": true` problem (`a01`, `a05`, `a07`, `s02`, `s03`, `s07`) MUST ALSO pass `faro_verify::verify_workspace` (with its reference + hidden test) achieving `VerifyStatus::Passed` and `kill_rate_pct >= 80`!
- `crates/faro-mir/tests/phase0b_corpus_tests.rs` runs all 30 problems inside `cargo test --workspace --locked`.

- [ ] **Step 1: Implement `bare_metal` (`b01`–`b07`) and `algorithms` (`a01`–`a08`) references + hidden tests**
- [ ] **Step 2: Implement `services` (`s01`–`s08`, including source-compiled `s06_task_scope_fanout`!) and `ui` (`v01`–`v07`) references + hidden tests**
- [ ] **Step 3: Create `crates/faro-mir/tests/phase0b_corpus_tests.rs` verifying all 30 pairs execute cleanly and all 6 core contract problems reach `>= 80%` kill rate**
- [ ] **Step 4: Verify `cargo fmt`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, `clippy`**
- [ ] **Step 5: Commit Task 2**

---

### Task 3: Phase 0b Evaluation Harness, Gate Report & Suite Verifier (`tools/phase0b/`)

**Files:**
- Create: `tools/phase0b/__init__.py`
- Create: `tools/phase0b/checker.py`
- Create: `tools/phase0b/eval_runner.py`
- Create: `tools/phase0b/gate_report.py`
- Create: `tools/phase0b/verify_suite.py`
- Create: `tools/tests/test_phase0b.py`

**Interfaces:**
- `tools/phase0b/checker.py`:
  - `check_faro_phase0b(candidate_source, problem, repo_root, faro_bin)`: writes candidate to temp file, invokes `faro test [--verify for core_contract] --json <candidate.faro> <hidden_test.faro>`, parses `ok`, `passed`, `failed`, `diagnostics`, `verification` (`kill_rate_pct`).
  - `check_rust_phase0b(...)` / `check_zig_phase0b(...)`: clean baseline runner hooks (checking `rustc`/`cargo` or `zig` availability cleanly).
- `tools/phase0b/eval_runner.py`:
  - Reuses `tools.phase0a.eval_runner` providers (`MockProvider`, `OpenAICompatProvider`, `AnthropicProvider`, `GeminiProvider`) + `Phase0bReferenceProvider` for deterministic offline dry runs; tracks per-round token usage estimate, `pass@1`, `pass@3`, `repair_rounds`, `error_codes`, `E_RUSTISM_*`, and `contract_kill_rate_pct`.
- `tools/phase0b/gate_report.py`:
  - Enforces all 4 §12.2 gate criteria:
    1. `faro_pass_at_3 >= 0.85` AND (`faro_pass_at_3 >= rust_pass_at_3` when Rust baseline present, else `INCOMPLETE`)
    2. `faro_mean_repair_rounds <= 0.70 * rust_mean_repair_rounds` (at least 30% reduction; when Rust baseline is 0.0 in reference dry-run, `faro <= 0.0` passes cleanly!)
    3. `repeated_error_codes`: lists any error code appearing in `> 3` distinct problems (flags for **spec revision**!)
    4. `core_contract_kill_rate >= 0.80` across `core_contract: true` problems.
  - `render_markdown(report)` + CLI (`--trials`, `--manifest`, `--out-md`, `--out-json`).
- `tools/phase0b/verify_suite.py`: verifies manifest (30 problems, `>= 30%` holdout), all 30 Faro refs + hidden tests via `faro test --json`, core contract `>= 80%` kill rate, and dry-run `gate_report` -> `PASS`.

- [ ] **Step 1: Write unit tests in `tools/tests/test_phase0b.py`** covering all 4 §12.2 gate conditions (PASS, FAIL on `< 85%`, FAIL on `< 30%` repair reduction, FAIL on error code appearing in `> 3` distinct problems, FAIL on `< 80%` core contract kill rate, INCOMPLETE without Rust baseline) + `eval_runner` repair loop + `verify_suite`.
- [ ] **Step 2: Implement `tools/phase0b/{__init__,checker,eval_runner,gate_report,verify_suite}.py`**
- [ ] **Step 3: Run `python3 -B -m unittest discover -s tools/tests` and `python3 -B tools/phase0b/verify_suite.py`**
- [ ] **Step 4: Commit Task 3**

---

### Task 4: §12.3 Human Audit Defect-Seeding Study Kit (`bench/audit_study/` & `tools/audit_study/`)

**Files:**
- Create: `bench/audit_study/defects.json` (ground truth of 10 planted defects across 4 modules + 4 factual 60s questions & answers per module)
- Create: `bench/audit_study/faro/01_uart_driver.faro` (2–3 compiling planted defects: e.g., over-declared `Alloc` cap, missing `require` on baud divisor, unguarded MMIO write in `unsafe`)
- Create: `bench/audit_study/faro/02_ledger_service.faro` (2–3 compiling planted defects: missing `onfail` rollback of `updated_at`, weak `ensure` missing balance conservation, swallowed/mishandled `LedgerErr.Frozen` variant)
- Create: `bench/audit_study/faro/03_task_scheduler.faro` (2–3 compiling planted defects: over-declared `Async`/`Clock` cap, weak `ensure` on queue capacity, mishandled `SchedErr.Timeout` variant)
- Create: `bench/audit_study/faro/04_ui_checkout_form.faro` (2–3 compiling planted defects: missing `require` on unit price, over-declared `Clock` cap, weak derived total contract)
- Create: `bench/audit_study/rust_baseline/{01_uart_driver,02_ledger_service,03_task_scheduler,04_ui_checkout_form}.rs` (equivalent Rust control-group modules with the exact same planted defects!)
- Create: `tools/audit_study/__init__.py`
- Create: `tools/audit_study/score_study.py` (validates all 4 Faro modules compile cleanly with 0 diagnostics, generates `faro audit` views, and scores reviewer study JSONL against §12.3 gates: `>= 6` reviewers, Faro defect detection rate `>=` control, Faro review time `<= 50%` of control, 4-question 60s factual accuracy `>= 95%`)
- Create: `tools/tests/test_audit_study.py`

- [ ] **Step 1: Author the 4 compiling Faro modules (`bench/audit_study/faro/*.faro`), 4 matching Rust control modules (`bench/audit_study/rust_baseline/*.rs`), and `bench/audit_study/defects.json`**
- [ ] **Step 2: Verify every Faro module passes `faro check --json` with 0 diagnostics AND `faro audit` exposes the planted defects clearly**
- [ ] **Step 3: Implement `tools/audit_study/score_study.py` and unit tests in `tools/tests/test_audit_study.py`**
- [ ] **Step 4: Run `python3 -B -m unittest discover -s tools/tests` and `python3 -B tools/audit_study/score_study.py --verify-kit`**
- [ ] **Step 5: Commit Task 4**

---

### Task 5: SP2 Plan 5 Final Whole-Branch Review (`pro`) & Full SP1+SP2 Verification

- [ ] **Step 1: Generate whole-branch review package and dispatch `pro` Final Whole-Branch Reviewer**
- [ ] **Step 2: Fix any Critical, Important, or triaged Fix-Now Minor findings in one clean commit**
- [ ] **Step 3: Run complete direct verification across the entire repository:**
  - `cargo fmt --all -- --check`
  - `RUSTFLAGS="-D warnings" cargo test --workspace --locked`
  - `cargo clippy --workspace --all-targets --locked -- -D warnings`
  - `RUSTFLAGS="-D warnings" cargo check --manifest-path bench/phase0a/rust_baseline/Cargo.toml --locked`
  - `python3 -B -m unittest discover -s tools/tests`
  - `python3 -B tools/ll1_check.py spec/grammar/faro.ebnf`
  - `python3 -B tools/check_primer_budget.py`
  - `python3 -B tools/phase0a/verify_suite.py`
  - `python3 -B tools/phase0b/verify_suite.py`
  - `python3 -B tools/audit_study/score_study.py --verify-kit`
  - `git status -s` (clean)
