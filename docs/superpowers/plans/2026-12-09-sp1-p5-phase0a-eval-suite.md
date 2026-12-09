# SP1 Plan 5: Phase 0a Stress-Test Suite, Rust Baseline & Evaluation Gate Harness

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver the complete **Phase 0a early validation suite** (§12.1 of `docs/superpowers/specs/2026-12-08-faro-language-design.md`): 15 targeted stress problems (5 zero-alloc parsers, 5 `Store+Handle` graphs, 5 UI `Signal` forms), a token-budget-matched Rust comparison baseline, 15 gold-standard Faro references + 15 gold-standard Rust references, a workaround-frequency detector, and a stdlib-only Python evaluation runner & gate report generator.

**Architecture:**
- `bench/phase0a/` holds the benchmark corpus:
  - `manifest.json` (master index of 15 problems with structural compliance constraints)
  - `prompts/{p01..p05,g01..g05,u01..u05}.md` (clear problem specs shared across Faro & Rust)
  - `rust_baseline/` (fair token-budget-matched `rust-primer.md` <= 7,500 tokens + zero-dependency Rust baseline crate providing matching `Store<T>`/`Handle<T>`/`Ui`/`Signal<T>`/`View` APIs)
  - `references/faro/*.faro` (15 reference solutions verified by `faro check --json` with 0 diagnostics and `< 50ms`)
  - `references/rust/*.rs` (15 reference solutions verified by `cargo check --message-format=json` with 0 errors and 0 warnings)
- `tools/phase0a/` holds the zero-dependency Python 3 harness:
  - `checker.py` (invokes `faro check --json` or isolated temp `cargo check --message-format=json`, plus structural compliance verification)
  - `workarounds.py` (detects & counts §12.1 workaround patterns: index-instead-of-view, redundant `.copy()`/`.to_string()`, unnecessary `unsafe`, missing `inout` whole-struct clones)
  - `eval_runner.py` (pluggable LLM providers: `mock`, `replay`, `openai`, `anthropic`, `gemini` via stdlib `urllib.request`; implements §12.1 3-round JSON-feedback repair loop & `samples >= 5`)
  - `gate_report.py` (evaluates §12.1 pass@3 >= 85%, Faro <= Rust repair rounds on parsers & graphs, workaround frequency flags, error-code histogram, and final `PASS`/`FAIL` gate verdict)
  - `verify_suite.py` (one-command full benchmark integrity + reference suite + replay dry-run verification)
- `crates/faro-check/tests/phase0a_corpus_tests.rs` binds all 15 Faro references into `cargo test --workspace --locked`.

**Tech Stack:** Rust 2021 (zero third-party crates across workspace AND `bench/phase0a/rust_baseline`), Python 3 stdlib only (zero third-party pip packages).

**Global Constraints:**
- Zero third-party Rust crates and zero third-party Python packages.
- All 15 Faro references MUST pass full `faro check --json` with 0 diagnostics, `< 50ms` each, and 0 detected workarounds.
- All 15 Rust references MUST compile cleanly against `bench/phase0a/rust_baseline` with 0 errors and 0 warnings (`RUSTFLAGS="-D warnings"`).
- Rust baseline primer (`bench/phase0a/rust_baseline/rust-primer.md`) token budget MUST NOT exceed Faro's combined primer + std-card cap (`<= 7500` tokens using `tools/check_primer_budget.py`'s `estimate_tokens`).
- Every existing test (`cargo test --workspace --locked`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo fmt --all -- --check`, `python3 -B -m unittest discover -s tools/tests`) MUST remain green.

---

### Task 1: Phase 0a Manifest, 15 Problem Prompts & Rust Baseline Crate/Primer

**Files:**
- Create: `bench/phase0a/manifest.json`
- Create: `bench/phase0a/prompts/p01_kv_lexer.md`
- Create: `bench/phase0a/prompts/p02_csv_row_splitter.md`
- Create: `bench/phase0a/prompts/p03_http_header_parser.md`
- Create: `bench/phase0a/prompts/p04_ini_section_scanner.md`
- Create: `bench/phase0a/prompts/p05_json_token_cursor.md`
- Create: `bench/phase0a/prompts/g01_directed_weighted_graph.md`
- Create: `bench/phase0a/prompts/g02_parent_child_tree.md`
- Create: `bench/phase0a/prompts/g03_doubly_linked_store_list.md`
- Create: `bench/phase0a/prompts/g04_dag_dependency_resolver.md`
- Create: `bench/phase0a/prompts/g05_entity_scene_graph.md`
- Create: `bench/phase0a/prompts/u01_login_form.md`
- Create: `bench/phase0a/prompts/u02_signup_wizard.md`
- Create: `bench/phase0a/prompts/u03_todo_filter_panel.md`
- Create: `bench/phase0a/prompts/u04_settings_editor.md`
- Create: `bench/phase0a/prompts/u05_cart_checkout_form.md`
- Create: `bench/phase0a/rust_baseline/Cargo.toml`
- Create: `bench/phase0a/rust_baseline/Cargo.lock`
- Create: `bench/phase0a/rust_baseline/src/lib.rs`
- Create: `bench/phase0a/rust_baseline/rust-primer.md`

**Interfaces:**
- `bench/phase0a/manifest.json` schema:
  ```json
  {
    "version": "phase0a-v1",
    "gate": {
      "min_pass_at_3": 0.85,
      "max_repair_rounds": 3,
      "min_samples_per_problem": 5,
      "rust_baseline_categories": ["parsers", "graphs"],
      "workaround_flag_threshold": 0.20
    },
    "problems": [
      {
        "id": "p01_kv_lexer",
        "category": "parsers",
        "title": "Zero-Alloc Key-Value Lexer",
        "risk_focus": ["§4.4 content-origin derivation", "§4.4 multi-view retention across inout self"],
        "prompt_file": "prompts/p01_kv_lexer.md",
        "faro_reference": "references/faro/p01_kv_lexer.faro",
        "rust_reference": "references/rust/p01_kv_lexer.rs",
        "faro_compliance": {
          "required_types": ["KvLexer", "KvToken"],
          "required_fns": ["first_and_last_tokens"],
          "require_view_struct": true,
          "forbid_caps": ["Alloc", "Unsafe"],
          "forbid_unsafe": true
        },
        "rust_compliance": {
          "required_types": ["KvLexer", "KvToken"],
          "required_fns": ["first_and_last_tokens"],
          "forbid_unsafe": true
        }
      }
    ]
  }
  ```
- `bench/phase0a/rust_baseline/` is a standalone Cargo package (NOT added to root `[workspace]`, so `cargo test --workspace` stays focused on Faro crates) with zero external crates. Its `src/lib.rs` exports `Store<T>`, `Handle<T>`, `Ui`, `Signal<T>`, `View`, and `pub mod ui` matching the exact semantics and method signatures of `spec/std/phase0a_prelude.faro` so Rust baseline solutions compile cleanly with `cargo check --message-format=json --offline`.

- [ ] **Step 1: Create `bench/phase0a/manifest.json` covering all 15 problems (5 parsers, 5 graphs, 5 UI forms)**
  - `parsers` (`p01`–`p05`): all require `require_view_struct: true`, `forbid_caps: ["Alloc"]`, `forbid_unsafe: true`.
    1. `p01_kv_lexer`: `KvLexer`, `KvToken`, `KvLexer.new`, `KvLexer.next`, `first_and_last_tokens`.
    2. `p02_csv_row_splitter`: `CsvCursor`, `CsvField`, `CsvCursor.new`, `CsvCursor.next_field`, `first_two_fields`.
    3. `p03_http_header_parser`: `Header`, `HeaderErr`, `parse_header_line`, `find_header_value`.
    4. `p04_ini_section_scanner`: `IniScanner`, `IniEntry`, `IniScanner.new`, `IniScanner.next_entry`, `first_and_last_entry`.
    5. `p05_json_token_cursor`: `JsonTokKind`, `JsonToken`, `JsonErr`, `JsonCursor`, `JsonCursor.new`, `JsonCursor.next`, `scan_pair`.
  - `graphs` (`g01`–`g05`): all use `Store<T>` + `Handle<T>`, `forbid_unsafe: true`.
    6. `g01_directed_weighted_graph`: `GraphNode`, `add_node`, `add_edge`, `total_neighbor_weight`, `has_outgoing`.
    7. `g02_parent_child_tree`: `TreeNode`, `create_root`, `add_child`, `reparent`, `depth_to_root`.
    8. `g03_doubly_linked_store_list`: `ListNode`, `push_front`, `unlink`, `list_len`.
    9. `g04_dag_dependency_resolver`: `TaskNode`, `add_task`, `add_dep`, `ready_count`, `mark_done`.
    10. `g05_entity_scene_graph`: `SceneNode`, `spawn_entity`, `attach_child`, `translate_node`, `world_x`.
  - `ui` (`u01`–`u05`): all use `Signal<T>` + `Ui` + `ui.*` + `View`, `forbid_unsafe: true`.
    11. `u01_login_form`: `LoginState`, `init_login_state`, `is_login_valid`, `login_view`.
    12. `u02_signup_wizard`: `WizardState`, `init_wizard`, `can_advance`, `wizard_view`.
    13. `u03_todo_filter_panel`: `TodoFilter`, `TodoPanelState`, `remaining_count`, `todo_panel_view`.
    14. `u04_settings_editor`: `SettingsState`, `is_port_valid`, `reset_settings`, `settings_view`.
    15. `u05_cart_checkout_form`: `CartState`, `total_cents`, `checkout_view`.

- [ ] **Step 2: Author all 15 problem prompt files in `bench/phase0a/prompts/`**
  - Each prompt contains:
    - Problem Goal & Constraints (explicitly forbidding workarounds like returning index pairs instead of borrowed views on parser tasks, or using `unsafe`).
    - Exact Faro API Contract (using ONLY types/methods in `spec/std/phase0a_prelude.faro` and `spec/ai-std-card.md`).
    - Exact Rust API Contract (using standard Rust slices/lifetimes + `faro_rust_baseline::{Store, Handle, Ui, Signal, View, ui}` so comparison is apples-to-apples).

- [ ] **Step 3: Create `bench/phase0a/rust_baseline/` crate (`Cargo.toml`, `Cargo.lock`, `src/lib.rs`) and `rust-primer.md`**
  - Verify `cargo check --manifest-path bench/phase0a/rust_baseline/Cargo.toml --locked` passes with 0 warnings under `RUSTFLAGS="-D warnings"`.
  - Verify `bench/phase0a/rust_baseline/rust-primer.md` token count (via `tools/check_primer_budget.py`'s `estimate_tokens`) is `<= 5500` tokens (comparable to Faro's ~5,070 combined tokens for `ai-primer.md` + `ai-std-card.md`).

- [ ] **Step 4: Commit Task 1**

---

### Task 2: 15 Gold-Standard Faro Reference Solutions & Workspace Corpus Test

**Files:**
- Create: `bench/phase0a/references/faro/p01_kv_lexer.faro` ... `u05_cart_checkout_form.faro` (15 files)
- Create: `crates/faro-check/tests/phase0a_corpus_tests.rs`
- (Modify if any genuine frontend/prelude bug is discovered while authoring references — keep changes minimal and tested.)

**Interfaces:**
- Each `.faro` reference must:
  - Strictly implement every required type, method, and function specified in its `bench/phase0a/prompts/<id>.md` and `manifest.json`.
  - Pass `faro_check::check_single_source` AND `faro check --json` with **0 diagnostics** and `< 50ms`.
  - Contain **0 workarounds** (genuine `view struct`s returning borrowed `str` views on `p01`–`p05` with zero `Alloc`; genuine `Store<T>`/`Handle<T>` with `inout store` on `g01`–`g05`; genuine `Signal<T>` + `Ui` + `ui.*` callbacks on `u01`–`u05`; zero `unsafe`).

- [ ] **Step 1: Write `crates/faro-check/tests/phase0a_corpus_tests.rs` loading all 15 `bench/phase0a/references/faro/*.faro` files and asserting 0 diagnostics and `< 50ms` each** (TDD: fails before references exist).
- [ ] **Step 2: Implement all 5 parser references (`p01`–`p05`), verifying each with `faro check --json`**
- [ ] **Step 3: Implement all 5 graph references (`g01`–`g05`), verifying each with `faro check --json`**
- [ ] **Step 4: Implement all 5 UI form references (`u01`–`u05`), verifying each with `faro check --json`**
- [ ] **Step 5: Run `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings`**
- [ ] **Step 6: Commit Task 2**

---

### Task 3: 15 Gold-Standard Rust Reference Solutions

**Files:**
- Create: `bench/phase0a/references/rust/p01_kv_lexer.rs` ... `u05_cart_checkout_form.rs` (15 files)

**Interfaces:**
- Each `.rs` reference is compiled as a module (`pub mod solution;`) inside a temporary copy of `bench/phase0a/rust_baseline` (importing `use crate::{Handle, Signal, Store, Ui, View, ui};` when needed) via `RUSTFLAGS="-D warnings" cargo check --message-format=json --offline`.
- Each reference must strictly implement the Rust API contract from `bench/phase0a/prompts/<id>.md` with idiomatic Rust (explicit lifetimes `'a` on zero-alloc parser views `p01`–`p05`, `Store<T>`/`Handle<T>` on `g01`–`g05`, `Signal<T>` + `&mut Ui` + `ui::*` on `u01`–`u05`), 0 `unsafe`, 0 errors, and 0 warnings.

- [ ] **Step 1: Implement `p01`–`p05` Rust references and verify each compiles cleanly with 0 errors and 0 warnings**
- [ ] **Step 2: Implement `g01`–`g05` Rust references and verify each compiles cleanly with 0 errors and 0 warnings**
- [ ] **Step 3: Implement `u01`–`u05` Rust references and verify each compiles cleanly with 0 errors and 0 warnings**
- [ ] **Step 4: Commit Task 3**

---

### Task 4: Checker Wrapper, Structural Compliance & Workaround Detector (`tools/phase0a/`)

**Files:**
- Create: `tools/phase0a/__init__.py`
- Create: `tools/phase0a/checker.py`
- Create: `tools/phase0a/workarounds.py`
- Create: `tools/tests/test_phase0a_checker.py`

**Interfaces:**
- `tools/phase0a/checker.py`:
  - `CheckOutcome(ok: bool, elapsed_ms: int, compiler_ok: bool, compliance_errors: list[str], diagnostics: list[dict], raw_feedback: str)`
  - `check_faro_source(source: str, problem: dict, faro_bin: Path, filename: str = "solution.faro") -> CheckOutcome`: writes source to a temp file, invokes `faro check --json <file>`, parses JSON diagnostics, runs structural compliance checks (`required_types`, `required_fns`, `require_view_struct`, `forbid_caps`, `forbid_unsafe`), returns unified `CheckOutcome`.
  - `check_rust_source(source: str, problem: dict, baseline_dir: Path) -> CheckOutcome`: copies/links `bench/phase0a/rust_baseline` into a temp dir with a shared Cargo target dir (for fast `< 300ms` incremental checks without polluting the repo!), writes `src/solution.rs` + `pub mod solution;`, runs `cargo check --message-format=json --offline`, parses rustc JSON diagnostics, runs structural compliance checks (`required_types`, `required_fns`, `forbid_unsafe`), returns `CheckOutcome`.
  - `check_compliance(source: str, lang: str, compliance: dict) -> list[str]`: comment-stripped regex/token verification that required `pub` types/fns exist and forbidden capabilities/`unsafe` are absent.
- `tools/phase0a/workarounds.py`:
  - `WorkaroundFinding(rule_family: str, pattern: str, count: int, detail: str)`
  - `detect_workarounds(source: str, category: str, lang: str = "faro") -> list[WorkaroundFinding]`:
    - `index_bypass_view` (§4.4 views): on `parsers` problems, flags functions returning `(usize, usize)` / `Option<(usize, usize)>` or structs storing only `start`/`end` offsets without any `str`/`Slice<u8>`/`view struct` field.
    - `redundant_copy` (§4.2/§4.4 ownership): flags `.copy()` calls or `.to_string()` inside `parsers` / `graphs` (or `uses [Alloc]` on `parsers`).
    - `unsafe_escape_hatch` (§5.7 safety): flags `unsafe` blocks in safe Phase 0a problems.
    - `whole_store_clone` (§4.6 Store+Handle): flags returning/cloning `Store<...>` instead of taking `inout store: Store<...>`.

- [ ] **Step 1: Write failing unit tests in `tools/tests/test_phase0a_checker.py`** covering compliance checks (pass + missing symbol + forbidden cap + forbidden unsafe), workaround detection (clean references = 0 workarounds; synthetic workaround snippets detected accurately), and live `check_faro_source` / `check_rust_source` calls.
- [ ] **Step 2: Implement `tools/phase0a/__init__.py`, `tools/phase0a/checker.py`, and `tools/phase0a/workarounds.py`**
- [ ] **Step 3: Run `python3 -B -m unittest discover -s tools/tests` and verify all tests pass**
- [ ] **Step 4: Commit Task 4**

---

### Task 5: Evaluation Runner, Gate Report Generator & Suite Verifier (`tools/phase0a/`)

**Files:**
- Create: `tools/phase0a/eval_runner.py`
- Create: `tools/phase0a/gate_report.py`
- Create: `tools/phase0a/verify_suite.py`
- Create: `tools/tests/test_phase0a_eval.py`
- Modify: `.gitignore` (add `results/` for untracked eval run outputs)

**Interfaces:**
- `tools/phase0a/eval_runner.py`:
  - `Provider` base class with `generate(system_prompt: str, messages: list[dict[str, str]], model: str) -> str`.
  - Built-in providers (stdlib only):
    - `MockProvider` (for tests: scripted per-round responses)
    - `ReferenceProvider` (returns the gold reference solutions — useful for end-to-end pipeline dry runs)
    - `OpenAICompatProvider` (`OPENAI_API_KEY`, optional `OPENAI_BASE_URL`)
    - `AnthropicProvider` (`ANTHROPIC_API_KEY`)
    - `GeminiProvider` (`GEMINI_API_KEY`)
  - `extract_code_block(response: str, lang: str) -> str` (strips markdown fences robustly).
  - `run_trial(problem, lang, model, sample_idx, provider, checker_fn, system_prompt, max_rounds=3) -> dict`: runs initial generation (round 0) + up to `max_rounds` compiler-JSON repair rounds, recording per-round diagnostics, error codes, verified-patch counts, elapsed ms, workaround findings, final pass/fail, and `repair_rounds` (0..3 if passed, `None` if failed).
  - CLI: `python3 tools/phase0a/eval_runner.py --provider reference|openai|anthropic|gemini --models ... --lang faro|rust|both --samples 5 --max-rounds 3 --out results/phase0a/<run>/trials.jsonl`.
- `tools/phase0a/gate_report.py`:
  - `compute_gate_report(trials: list[dict], manifest: dict) -> dict`:
    - Computes overall & per-category (`parsers`, `graphs`, `ui`) `pass@1`, `pass@3`, mean repair rounds (both among passing trials and penalized `max_rounds + 1` for failed trials — reporting both clearly, and using penalized mean repair rounds for the Rust comparison so failed trials can never make a language look artificially faster!).
    - Computes error-code histogram (overall + `E_RUSTISM_*` subset + verified-patch availability/verification rates).
    - Computes workaround frequency per rule family and flags any family `>= threshold` (`0.20`).
    - Evaluates the 3 §12.1 gate conditions:
      1. `faro_pass_at_3 >= 0.85`
      2. For each Rust-compared category (`parsers`, `graphs`) when Rust trials are present: `faro_mean_repair_rounds <= rust_mean_repair_rounds` (when Rust trials are absent, marks comparison `pending_rust_baseline` and overall verdict `INCOMPLETE` rather than falsely `PASS`!).
      3. No workaround rule family exceeds `workaround_flag_threshold`.
  - `render_markdown(report: dict) -> str`: clean human-readable Phase 0a Gate Report table.
  - CLI: `python3 tools/phase0a/gate_report.py --trials <path.jsonl> [--out-md <report.md>] [--out-json <report.json>]`.
- `tools/phase0a/verify_suite.py`:
  - Verifies:
    1. `manifest.json` has 15 problems (5 `parsers`, 5 `graphs`, 5 `ui`) and all files exist.
    2. Faro primer (`<= 6000`) + std-card (`<= 1500`) and Rust baseline primer (`<= 7500`) stay within budget.
    3. All 15 Faro references pass `check_faro_source` with 0 diagnostics, `< 50ms`, and 0 workarounds.
    4. All 15 Rust references pass `check_rust_source` with 0 errors and 0 warnings.
    5. End-to-end dry run using `ReferenceProvider` (`samples=1`, `lang=both`) produces a `PASS` gate report with 100% pass@1 and 0.0 repair rounds.

- [ ] **Step 1: Update `.gitignore` to ignore `results/`**
- [ ] **Step 2: Write failing unit tests in `tools/tests/test_phase0a_eval.py`** covering:
  - Code fence extraction (` ```faro `, ` ```rust `, raw code).
  - Multi-round repair loop (`MockProvider`: round 0 has `E_MISSING_INOUT` -> JSON feedback sent -> round 1 succeeds with `repair_rounds == 1`; exhausted 3 rounds -> `passed == False`).
  - Gate report math: PASS case (`>= 85%`, Faro rounds `<=` Rust rounds, low workarounds), FAIL on `< 85%`, FAIL on Faro rounds `>` Rust rounds, FAIL on high workaround frequency, INCOMPLETE when Rust trials are missing, error-code histogram & Markdown rendering.
- [ ] **Step 3: Implement `eval_runner.py`, `gate_report.py`, and `verify_suite.py`**
- [ ] **Step 4: Run `python3 -B -m unittest discover -s tools/tests` and `python3 -B tools/phase0a/verify_suite.py`**
- [ ] **Step 5: Commit Task 5**

---

### Task 6: Final Whole-Branch Review & Full SP1 + Phase 0a Verification

**Files:**
- Review all changes across `bench/phase0a/`, `tools/phase0a/`, `tools/tests/`, `crates/faro-check/tests/phase0a_corpus_tests.rs`, and `.gitignore`.

- [ ] **Step 1: Generate whole-branch review package and run `pro` final code review**
- [ ] **Step 2: Fix any Critical, Important, or triaged Fix-Now Minor findings in one clean commit**
- [ ] **Step 3: Run complete final verification:**
  - `cargo fmt --all -- --check`
  - `RUSTFLAGS="-D warnings" cargo test --workspace --locked`
  - `cargo clippy --workspace --all-targets --locked -- -D warnings`
  - `RUSTFLAGS="-D warnings" cargo check --manifest-path bench/phase0a/rust_baseline/Cargo.toml --locked`
  - `python3 -B -m unittest discover -s tools/tests`
  - `python3 -B tools/check_primer_budget.py`
  - `python3 -B tools/ll1_check.py spec/grammar/faro.ebnf`
  - `python3 -B tools/phase0a/verify_suite.py`
  - `git status -s` (clean)
