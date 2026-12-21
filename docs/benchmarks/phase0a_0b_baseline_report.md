# Phase 0a & Phase 0b Empirical Benchmark Report

- **Generated at:** `2026-12-21T13:28:03Z`
- **Phase 0a Corpus:** 15 paired tasks (`parsers`, `graphs`, `ui`)
- **Phase 0b Corpus:** 30 paired tasks (`algorithms`, `bare_metal`, `services`, `ui`; 6 `@verify` core-contract tasks, 9 third-party holdout tasks)
- **Human Audit Study Kit:** 4 paired modules, 11 seeded defects

## Executive Summary (Reference Baseline)

| Suite | Tasks / Modules | Faro LOC | Rust LOC | LOC Ratio (F/R) | Faro Tokens | Rust Tokens | Token Ratio (F/R) | Faro `uses [` | Faro `contract {` | Rust `unsafe` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Phase 0a (`phase0a-v1`) | 15 | 1122 | 1083 | 1.04x (+3.6%) | 8268 | 8192 | 1.01x (+0.9%) | 24 | 0 | 0 |
| Phase 0b (`phase0b-v1`) | 30 | 1305 | 2598 | 0.50x (-49.8%) | 9179 | 20806 | 0.44x (-55.9%) | 62 | 9 | 16 |
| Audit Study (`audit-study-v1`) | 4 | 201 | 204 | 0.99x (-1.5%) | 1495 | 1493 | 1.00x (+0.1%) | 10 | 5 | 3 |

> Static code LOC excludes blank lines and `//` comments; lexeme/token counts use `[A-Za-z0-9_]+|[^\sA-Za-z0-9_]`; Rust `unsafe` counts `\bunsafe\b` outside comments (so `#![forbid(unsafe_code)]` is not counted).

## Phase 0a Reference Baseline (15 Tasks: Faro vs Rust)

- Gate target: `min_pass_at_3 = 85%`, `max_repair_rounds = 3`.
- Faro reference solutions declare explicit capability boundaries without any `unsafe` blocks across all 15 tasks.

### Category & Overall Summary

| Category | Tasks | Faro LOC | Rust LOC | LOC Ratio (F/R) | Faro Tokens | Rust Tokens | Token Ratio (F/R) | Faro Bytes | Rust Bytes | Faro `uses [` | Faro `contract {` | Rust `unsafe` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `parsers` | 5 | 438 | 421 | 1.04x (+4.0%) | 3248 | 3314 | 0.98x (-2.0%) | 13908 | 12599 | 0 | 0 | 0 |
| `graphs` | 5 | 427 | 338 | 1.26x (+26.3%) | 2776 | 2286 | 1.21x (+21.4%) | 11831 | 8717 | 11 | 0 | 0 |
| `ui` | 5 | 257 | 324 | 0.79x (-20.7%) | 2244 | 2592 | 0.87x (-13.4%) | 8662 | 10042 | 13 | 0 | 0 |
| **Total** | **15** | **1122** | **1083** | **1.04x (+3.6%)** | **8268** | **8192** | **1.01x (+0.9%)** | **34401** | **31358** | **24** | **0** | **0** |

### Per-Task Static Metrics

| Task ID | Category | Faro LOC | Rust LOC | LOC Ratio | Faro Tokens | Rust Tokens | Token Ratio | Faro Bytes | Rust Bytes | Faro `uses [` | Faro `contract {` | Rust `unsafe` |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `p01_kv_lexer` | `parsers` | 55 | 58 | 0.95x | 385 | 463 | 0.83x | 1637 | 1708 | 0 | 0 | 0 |
| `p02_csv_row_splitter` | `parsers` | 62 | 72 | 0.86x | 486 | 554 | 0.88x | 2063 | 2163 | 0 | 0 | 0 |
| `p03_http_header_parser` | `parsers` | 79 | 55 | 1.44x | 475 | 437 | 1.09x | 2033 | 1510 | 0 | 0 | 0 |
| `p04_ini_section_scanner` | `parsers` | 85 | 85 | 1.00x | 603 | 685 | 0.88x | 2666 | 2556 | 0 | 0 | 0 |
| `p05_json_token_cursor` | `parsers` | 157 | 151 | 1.04x | 1299 | 1175 | 1.11x | 5509 | 4662 | 0 | 0 | 0 |
| `g01_directed_weighted_graph` | `graphs` | 42 | 42 | 1.00x | 317 | 318 | 1.00x | 1241 | 1108 | 2 | 0 | 0 |
| `g02_parent_child_tree` | `graphs` | 107 | 84 | 1.27x | 722 | 550 | 1.31x | 3048 | 2159 | 3 | 0 | 0 |
| `g03_doubly_linked_store_list` | `graphs` | 77 | 64 | 1.20x | 435 | 383 | 1.14x | 1983 | 1514 | 1 | 0 | 0 |
| `g04_dag_dependency_resolver` | `graphs` | 96 | 69 | 1.39x | 617 | 504 | 1.22x | 2636 | 1873 | 3 | 0 | 0 |
| `g05_entity_scene_graph` | `graphs` | 105 | 79 | 1.33x | 685 | 531 | 1.29x | 2923 | 2063 | 2 | 0 | 0 |
| `u01_login_form` | `ui` | 44 | 51 | 0.86x | 379 | 438 | 0.87x | 1468 | 1611 | 3 | 0 | 0 |
| `u02_signup_wizard` | `ui` | 58 | 77 | 0.75x | 525 | 604 | 0.87x | 1953 | 2384 | 3 | 0 | 0 |
| `u03_todo_filter_panel` | `ui` | 54 | 65 | 0.83x | 418 | 483 | 0.87x | 1744 | 1935 | 2 | 0 | 0 |
| `u04_settings_editor` | `ui` | 56 | 69 | 0.81x | 474 | 564 | 0.84x | 1827 | 2154 | 3 | 0 | 0 |
| `u05_cart_checkout_form` | `ui` | 45 | 62 | 0.73x | 448 | 503 | 0.89x | 1670 | 1958 | 2 | 0 | 0 |

## Phase 0b Reference Baseline (30 Tasks: Faro vs Rust)

- Gate targets: `min_pass_at_3 = 85%`, `min_repair_round_reduction_vs_rust = 30%`, `min_core_contract_kill_rate = 80%`.
- Includes 6 `@verify` core-contract tasks and 9 third-party holdout tasks.

### Category & Overall Summary

| Category | Tasks | Faro LOC | Rust LOC | LOC Ratio (F/R) | Faro Tokens | Rust Tokens | Token Ratio (F/R) | Faro Bytes | Rust Bytes | Faro `uses [` | Faro `contract {` | Rust `unsafe` |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `algorithms` | 8 | 405 | 402 | 1.01x (+0.7%) | 2637 | 2939 | 0.90x (-10.3%) | 11111 | 11216 | 6 | 6 | 0 |
| `bare_metal` | 7 | 251 | 297 | 0.85x (-15.5%) | 1828 | 3253 | 0.56x (-43.8%) | 7397 | 13139 | 21 | 0 | 16 |
| `services` | 8 | 318 | 398 | 0.80x (-20.1%) | 1837 | 2671 | 0.69x (-31.2%) | 9117 | 10964 | 18 | 3 | 0 |
| `ui` | 7 | 331 | 1501 | 0.22x (-77.9%) | 2877 | 11943 | 0.24x (-75.9%) | 11297 | 43198 | 17 | 0 | 0 |
| **Total** | **30** | **1305** | **2598** | **0.50x (-49.8%)** | **9179** | **20806** | **0.44x (-55.9%)** | **38922** | **78517** | **62** | **9** | **16** |

### Per-Task Static Metrics

| Task ID | Category | Faro LOC | Rust LOC | LOC Ratio | Faro Tokens | Rust Tokens | Token Ratio | Faro Bytes | Rust Bytes | Faro `uses [` | Faro `contract {` | Rust `unsafe` |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `b01_uart_tx_driver` | `bare_metal` | 35 | 41 | 0.85x | 238 | 393 | 0.61x | 902 | 1479 | 3 | 0 | 1 |
| `b02_gpio_pin_ctrl` | `bare_metal` | 32 | 36 | 0.89x | 248 | 461 | 0.54x | 975 | 1768 | 4 | 0 | 3 |
| `b03_timer_compare` | `bare_metal` | 33 | 40 | 0.82x | 243 | 430 | 0.57x | 992 | 1774 | 3 | 0 | 2 |
| `b04_spi_shift_reg` | `bare_metal` | 25 | 30 | 0.83x | 216 | 344 | 0.63x | 801 | 1314 | 2 | 0 | 1 |
| `b05_dma_ring_desc` | `bare_metal` | 40 | 51 | 0.78x | 263 | 513 | 0.51x | 1183 | 2204 | 2 | 0 | 3 |
| `b06_irq_mask_ack` | `bare_metal` | 47 | 49 | 0.96x | 351 | 544 | 0.65x | 1436 | 2236 | 4 | 0 | 3 |
| `b07_watchdog_feeder` | `bare_metal` | 39 | 50 | 0.78x | 269 | 568 | 0.47x | 1108 | 2364 | 3 | 0 | 3 |
| `a01_binary_search_verified` | `algorithms` | 30 | 30 | 1.00x | 243 | 281 | 0.86x | 802 | 898 | 0 | 1 | 0 |
| `a02_rle_codec` | `algorithms` | 47 | 40 | 1.18x | 280 | 262 | 1.07x | 1072 | 944 | 2 | 0 | 0 |
| `a03_csv_field_count` | `algorithms` | 74 | 80 | 0.93x | 439 | 546 | 0.80x | 2340 | 2431 | 0 | 0 | 0 |
| `a04_http_status_line` | `algorithms` | 66 | 70 | 0.94x | 395 | 498 | 0.79x | 1714 | 1839 | 0 | 0 | 0 |
| `a05_bounded_ring_buf` | `algorithms` | 60 | 66 | 0.91x | 395 | 480 | 0.82x | 1551 | 1877 | 1 | 3 | 0 |
| `a06_topo_ready_count` | `algorithms` | 54 | 43 | 1.26x | 345 | 331 | 1.04x | 1504 | 1187 | 1 | 0 | 0 |
| `a07_interval_overlap` | `algorithms` | 38 | 33 | 1.15x | 312 | 305 | 1.02x | 1029 | 992 | 1 | 2 | 0 |
| `a08_bracket_balance` | `algorithms` | 36 | 40 | 0.90x | 228 | 236 | 0.97x | 1099 | 1048 | 1 | 0 | 0 |
| `s01_order_service_db` | `services` | 40 | 50 | 0.80x | 229 | 376 | 0.61x | 991 | 1409 | 3 | 0 | 0 |
| `s02_ledger_transfer_atomic` | `services` | 42 | 47 | 0.89x | 285 | 281 | 1.01x | 1341 | 1113 | 1 | 1 | 0 |
| `s03_rate_limiter_clock` | `services` | 37 | 52 | 0.71x | 255 | 338 | 0.75x | 1205 | 1469 | 2 | 1 | 0 |
| `s04_cache_aside_service` | `services` | 24 | 29 | 0.83x | 155 | 200 | 0.78x | 626 | 709 | 4 | 0 | 0 |
| `s05_retry_backoff_rpc` | `services` | 38 | 39 | 0.97x | 208 | 262 | 0.79x | 1057 | 1129 | 3 | 0 | 0 |
| `s06_task_scope_fanout` | `services` | 40 | 42 | 0.95x | 220 | 303 | 0.73x | 1139 | 1245 | 2 | 0 | 0 |
| `s07_circuit_breaker` | `services` | 66 | 73 | 0.90x | 323 | 429 | 0.75x | 1996 | 2176 | 1 | 1 | 0 |
| `s08_unique_lease_guard` | `services` | 31 | 66 | 0.47x | 162 | 482 | 0.34x | 762 | 1714 | 2 | 0 | 0 |
| `v01_counter_panel` | `ui` | 34 | 196 | 0.17x | 288 | 1562 | 0.18x | 1079 | 5561 | 2 | 0 | 0 |
| `v02_login_validation` | `ui` | 45 | 211 | 0.21x | 392 | 1698 | 0.23x | 1591 | 6162 | 3 | 0 | 0 |
| `v03_todo_filter_view` | `ui` | 54 | 224 | 0.24x | 418 | 1722 | 0.24x | 1770 | 6373 | 2 | 0 | 0 |
| `v04_step_wizard` | `ui` | 61 | 228 | 0.27x | 577 | 1871 | 0.31x | 1958 | 6501 | 3 | 0 | 0 |
| `v05_cart_totals` | `ui` | 55 | 220 | 0.25x | 472 | 1765 | 0.27x | 1835 | 6332 | 2 | 0 | 0 |
| `v06_settings_dirty_reset` | `ui` | 39 | 210 | 0.19x | 324 | 1625 | 0.20x | 1456 | 6088 | 3 | 0 | 0 |
| `v07_tab_banner_view` | `ui` | 43 | 212 | 0.20x | 406 | 1700 | 0.24x | 1608 | 6181 | 2 | 0 | 0 |

## Human Audit Study Kit Summary (`bench/audit_study/`)

- **Kit Version:** `audit-study-v1` (4 modules, 11 seeded defects)
- **Gate Parameters:** `min_reviewers = 6`, `max_time_ratio_vs_control = 0.50`, `min_four_question_accuracy = 95%`

### Seeded Defects by Kind

| Defect Kind | Count |
|---|---:|
| `weak_contract` | 4 |
| `capability_over_declared` | 3 |
| `swallowed_error` | 2 |
| `unguarded_unsafe` | 1 |
| `missing_onfail` | 1 |

### Audit Study Modules & Ground-Truth Facts

| Module | Title | Defects | Faro LOC / Tokens | Rust LOC / Tokens | Faro `uses [` / `contract {` | Rust `unsafe` | Alloc | Suspends | External Caps |
|---|---|---:|---:|---:|---:|---:|---|---|---|
| `01_uart_driver` | UART MMIO Driver | 3 | 59 / 437 | 57 / 410 | 5 / 2 | 3 | yes | no | Alloc, Hardware |
| `02_ledger_service` | Atomic Ledger Transfer Service | 3 | 61 / 396 | 68 / 483 | 1 / 1 | 0 | no | no | Clock |
| `03_task_scheduler` | Bounded Concurrent Task Scheduler | 3 | 38 / 250 | 43 / 320 | 3 / 1 | 0 | yes | yes | Alloc, Async, Clock, WorkerRunner |
| `04_ui_checkout_form` | Reactive UI Checkout Form | 2 | 43 / 412 | 36 / 280 | 1 / 1 | 0 | yes | no | Alloc, Clock, Ui |

## Live LLM Evaluation

**Status:** Reference baseline only (no live LLM JSONL provided).

### Running Live LLM Evaluations

Run Phase 0a and Phase 0b against Gemini, OpenAI, or Anthropic, then feed the JSONL files back into `tools/bench_report.py`:

```bash
# 1. Gemini
GEMINI_API_KEY=... python3 tools/phase0a/eval_runner.py --provider gemini --models gemini-2.5-pro --lang both --samples 5 --max-rounds 3 --out results/phase0a/gemini.jsonl
GEMINI_API_KEY=... python3 tools/phase0b/eval_runner.py --provider gemini --models gemini-2.5-pro --lang both --samples 5 --max-rounds 3 --out results/phase0b/gemini.jsonl

# 2. OpenAI
OPENAI_API_KEY=... python3 tools/phase0a/eval_runner.py --provider openai --models gpt-4.1 --lang both --samples 5 --max-rounds 3 --out results/phase0a/openai.jsonl
OPENAI_API_KEY=... python3 tools/phase0b/eval_runner.py --provider openai --models gpt-4.1 --lang both --samples 5 --max-rounds 3 --out results/phase0b/openai.jsonl

# 3. Anthropic
ANTHROPIC_API_KEY=... python3 tools/phase0a/eval_runner.py --provider anthropic --models claude-sonnet-4-20250514 --lang both --samples 5 --max-rounds 3 --out results/phase0a/anthropic.jsonl
ANTHROPIC_API_KEY=... python3 tools/phase0b/eval_runner.py --provider anthropic --models claude-sonnet-4-20250514 --lang both --samples 5 --max-rounds 3 --out results/phase0b/anthropic.jsonl

# 4. Generate combined empirical report
python3 tools/bench_report.py --phase0a-jsonl results/phase0a/gemini.jsonl --phase0b-jsonl results/phase0b/gemini.jsonl --out docs/benchmarks/phase0a_0b_live_report.md
```
