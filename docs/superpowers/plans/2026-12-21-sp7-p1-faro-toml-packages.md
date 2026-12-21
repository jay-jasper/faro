# SP7 Plan 1: `faro.toml` Package Manifest, Multi-Package Dependencies, & `faro init` CLI (§13.2)

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a zero-dependency `crates/faro-pkg` crate implementing `faro.toml` parsing, upward manifest discovery, topological multi-package `path` dependency resolution (with cycle detection), and project scaffolding, wired into `faro init` and manifest-aware `faro check|audit|run|test|build|fmt`.

**Architecture:** `crates/faro-pkg` parses a clean, strict subset of TOML (`[package]` and `[dependencies]` tables, strings, booleans, inline `{ path = "..." }` tables, `#` comments) using Rust `std` only. `resolve_project(root)` walks local `path` dependencies topologically, detects cycles and missing directories, and collects deterministic source and test `.faro` file lists. `faro-cli` adds `faro init [--bin|--lib|--freestanding] [dir]` and lets `check`, `audit`, `run`, `test`, `build`, and `fmt` auto-discover `faro.toml` when invoked with no positional file arguments.

**Tech Stack:** Rust 2021 stdlib only (`crates/faro-pkg`, `crates/faro-cli`).

## Global Constraints

- Zero third-party Rust crates across all workspace crates.
- All explicit positional `<file_or_dir>...` CLI invocations remain 100% backwards-compatible.
- Clean old build artifacts (`cargo clean`) after final verification.
- `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo test --workspace --locked`, and `cargo clippy --workspace --all-targets --locked -- -D warnings` must all pass cleanly.

---

### File Structure

- Modify: `Cargo.toml` — add `"crates/faro-pkg"` to workspace `members`.
- Create: `crates/faro-pkg/Cargo.toml` — zero external deps (`std` only).
- Create: `crates/faro-pkg/src/lib.rs` — `PackageKind`, `PackageManifest`, `PathDep`, `ResolvedProject`, `parse_manifest`, `find_manifest_upward`, `resolve_project`, `scaffold_project`.
- Modify: `crates/faro-cli/Cargo.toml`, `Cargo.lock`, `crates/faro-cli/src/main.rs`, `crates/faro-cli/tests/cli_tests.rs` — add `faro init` and zero-arg `faro.toml` project discovery across `check`, `audit`, `run`, `test`, `build`, `fmt`.

---

### Task 1: `crates/faro-pkg` Manifest Parser, Dependency Graph Resolver, & Project Scaffolder

**Files:**
- Modify: `Cargo.toml`
- Create: `crates/faro-pkg/Cargo.toml`
- Create: `crates/faro-pkg/src/lib.rs`

**Interfaces:**
- Produces:
  - `pub enum PackageKind { Bin, Lib, Freestanding }`
  - `pub struct PathDep { pub name: String, pub path: PathBuf }`
  - `pub struct PackageManifest { pub name: String, pub version: String, pub kind: PackageKind, pub contracts: Option<String>, pub verify_elide: bool, pub dependencies: Vec<PathDep> }`
  - `pub struct ResolvedPackage { pub root: PathBuf, pub manifest: PackageManifest, pub src_files: Vec<PathBuf>, pub test_files: Vec<PathBuf> }`
  - `pub struct ResolvedProject { pub root_pkg: ResolvedPackage, pub deps_topo: Vec<ResolvedPackage> }`
  - `pub fn parse_manifest(src: &str) -> Result<PackageManifest, String>`
  - `pub fn find_manifest_upward(start_dir: &Path) -> Option<PathBuf>`
  - `pub fn resolve_project(manifest_path: &Path) -> Result<ResolvedProject, String>`
  - `pub fn scaffold_project(dir: &Path, name: &str, kind: PackageKind) -> Result<Vec<PathBuf>, String>`

- [ ] **Step 1: Scaffold `crates/faro-pkg` and implement `parse_manifest` + `find_manifest_upward` + `resolve_project` + `scaffold_project`**
  - Strict TOML subset parser: `#` comments, `[package]` (`name`, `version`, `kind`, optional `contracts`, optional `verify_elide`), `[dependencies]` (`dep_name = { path = "..." }` or `dep_name = "..."`), rejecting unknown keys / invalid `kind` / invalid `contracts` / invalid package names (`[a-zA-Z_][a-zA-Z0-9_-]*`) with line-numbered errors.
  - `resolve_project(manifest_path)`: canonicalizes package roots to detect cycles (`A -> B -> A`), resolves transitive `[dependencies]` in topological order (`deps_topo` before `root_pkg`), and recursively collects sorted `.faro` files under `src/` and `tests/`.
  - `scaffold_project(dir, name, kind)`: fails cleanly if `faro.toml` already exists; creates `faro.toml`, `src/main.faro` (for `Bin`) or `src/lib.faro` (for `Lib` / `Freestanding`), and `tests/basic_test.faro` (for `Bin` / `Lib`) with valid, canonically formatted Faro code!
  - Add thorough unit tests covering parsing, error reporting, upward discovery, diamond & cyclic dependency graphs, and scaffolding all 3 `PackageKind`s.

- [ ] **Step 2: Verify & commit**
  - Run `cargo test -p faro-pkg` once to update `Cargo.lock`, then verify `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test -p faro-pkg --locked && cargo clippy -p faro-pkg --all-targets --locked -- -D warnings`.
  - Commit: `feat(pkg): add faro-pkg manifest parser, path dependency resolver, and scaffolder`

---

### Task 2: `faro init` CLI & Manifest-Aware `check` / `audit` / `run` / `test` / `build` / `fmt`

**Files:**
- Modify: `crates/faro-cli/Cargo.toml`
- Modify: `Cargo.lock`
- Modify: `crates/faro-cli/src/main.rs`
- Modify: `crates/faro-cli/tests/cli_tests.rs`

**Interfaces:**
- Produces:
  - `faro init [--bin | --lib | --freestanding] [--name <pkg>] [dir]`
  - Zero-arg manifest auto-discovery in `check`, `audit`, `run`, `test`, `build`, and `fmt`:
    - When positional `<file_or_dir>...` is omitted AND `find_manifest_upward(current_dir)` finds `faro.toml`:
      - `check` / `audit` / `run` / `build`: load all dependency `src_files` + `root_pkg.src_files`.
      - `test`: load all dependency `src_files` + `root_pkg.src_files` + `root_pkg.test_files`.
      - `fmt`: load `root_pkg.src_files` + `root_pkg.test_files` (never silently reformatting external dependency directories!).
      - `build`: automatically applies `manifest.kind` (`Bin` -> `--emit=bin`, `Lib` -> `--emit=lib`, `Freestanding` -> `--freestanding --emit=obj`), `manifest.contracts` (if `--contracts` not passed), `manifest.verify_elide` (if `--verify-elide` not passed), and default `--prefix` / `--out` under `dist/` or package name!
    - When positional `<file_or_dir>...` is omitted AND NO `faro.toml` exists in current/ancestor dirs: preserves existing exit `2` usage error!

- [ ] **Step 1: Wire `faro-pkg` into `crates/faro-cli/src/main.rs`**
  - Update `USAGE`, add `cmd_init`, and add manifest fallback helpers for `check`, `audit`, `run`, `test`, `build`, `fmt`.

- [ ] **Step 2: Write end-to-end multi-package CLI tests in `crates/faro-cli/tests/cli_tests.rs`**
  - `init_bin_lib_and_freestanding_projects_check_fmt_test_and_build`:
    - `faro init --bin` -> zero-arg `faro check`, `faro fmt --check`, `faro test`, `faro test --backend=c11`, `faro build` (and run built binary!).
    - `faro init --lib` -> zero-arg `faro check`, `faro audit`, `faro test`, `faro build` (produces `.a` + `.h`!).
    - `faro init --freestanding` -> zero-arg `faro check`, `faro build` (produces freestanding `.o`!).
  - `multi_package_path_dependency_check_test_and_build`:
    - Create `pkg_math` (lib) and `pkg_app` (bin depending on `pkg_math = { path = "../pkg_math" }`), invoke zero-arg `faro check`, `faro test`, `faro test --backend=c11`, and `faro build` inside `pkg_app` (and from `pkg_app/src` subdirectory!), verifying cross-package function calls compile & run natively with 0 leaks!

- [ ] **Step 3: Verify & commit**
  - Run `cargo test -p faro-cli` once to update `Cargo.lock`, then verify `cargo fmt --all -- --check && RUSTFLAGS="-D warnings" cargo test --workspace --locked --quiet && cargo clippy --workspace --all-targets --locked -- -D warnings`.
  - Commit: `feat(cli): add faro init and faro.toml multi-package manifest discovery`
