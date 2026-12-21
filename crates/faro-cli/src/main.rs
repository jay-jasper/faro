use faro_audit::audit_workspace;
use faro_c11::{
    compile_c11_exe, compile_c11_freestanding_obj, compile_c11_obj, compile_c11_static_lib,
    emit_c11, emit_c_abi_library, test_matches_filter, write_freestanding_runtime_header,
    write_runtime_files, CAbiOptions, CcConfig, CodegenOptions,
};
use faro_check::{check_workspace, check_workspace_detailed, CheckedWorkspace, SourceFile};
use faro_diag::{escape_json_str, write_diagnostic, CheckReport, Diagnostic, Span};
use faro_fmt::{format_source, FormatOptions, FormatResult};
use faro_mir::{
    lower_workspace, ContractMode, EvalOutcome, Interpreter, MirProgram, RuntimeConfig,
    TestCaseResult, TestSuiteReport, Value,
};
use faro_pkg::{
    find_manifest_upward, is_valid_pkg_name, resolve_project, scaffold_project, PackageKind,
    ResolvedProject,
};
use faro_syntax::{ast, parse_file_with_verified_patches};
use faro_types::{check_files, CheckUnit};
use faro_verify::{
    prove_workspace_tier3, verify_workspace, SmtFnReport, SmtStatus, VerifyConfig, VerifyStatus,
    WorkspaceVerifyReport,
};
use std::collections::{BTreeSet, HashSet};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

const AI_PRIMER: &str = include_str!("../../../spec/ai-primer.md");

const USAGE: &str = "Usage:\n  faro init [--bin | --lib | --freestanding] [--name <pkg>] [dir]\n  faro check [--json] [--syntax-only | --types-only] [file_or_dir...]\n  faro fmt [--check] [--stdout] [file_or_dir...]\n  faro audit [--verify] [--json] [--show-private] [file_or_dir...]\n  faro run [--contracts=all|pub|none] [file_or_dir...]\n  faro build [--freestanding] [--verify-elide] [--emit=bin|lib|obj|c|wasm] [--contracts=pub|all|none] [--opt=0|2] [--out <path>] [--header <path>] [--prefix <name>] [--cc <compiler>] [file_or_dir...]\n  faro test [--backend=mir|c11] [--verify] [--tier3] [--json] [--filter <substr>] [--contracts=all|pub|none] [file_or_dir...]\n  faro mcp [--root <dir>]\n  faro lsp\n  faro spec --ai\n  faro --version\n  faro --help";

fn print_usage_stderr() {
    eprintln!("{USAGE}");
}

fn print_diagnostics_stderr(diagnostics: &[Diagnostic]) {
    for d in diagnostics {
        eprintln!(
            "{} [{}] {}:{}-{}: {}",
            d.severity.as_str(),
            d.code,
            d.span.file,
            d.span.start,
            d.span.end,
            d.message
        );
    }
}

fn parse_value_option<'a>(
    args: &'a [String],
    idx: &mut usize,
    name: &str,
    cmd: &str,
) -> Result<Option<&'a str>, ExitCode> {
    let arg = &args[*idx];
    if arg == name {
        let Some(val) = args.get(*idx + 1) else {
            eprintln!("Missing value after `{name}` for `faro {cmd}`.");
            print_usage_stderr();
            return Err(ExitCode::from(2));
        };
        if val.is_empty() {
            eprintln!("Empty value for `{name}` in `faro {cmd}`.");
            print_usage_stderr();
            return Err(ExitCode::from(2));
        }
        *idx += 2;
        return Ok(Some(val.as_str()));
    }
    if let Some(val) = arg
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('='))
    {
        if val.is_empty() {
            eprintln!("Empty value for `{name}` in `faro {cmd}`.");
            print_usage_stderr();
            return Err(ExitCode::from(2));
        }
        *idx += 1;
        return Ok(Some(val));
    }
    Ok(None)
}

fn parse_contract_mode(val: &str, cmd: &str) -> Result<ContractMode, ExitCode> {
    ContractMode::parse(val).ok_or_else(|| {
        eprintln!(
            "Invalid `--contracts` mode `{val}` for `faro {cmd}` (expected all, pub, or none)."
        );
        print_usage_stderr();
        ExitCode::from(2)
    })
}

fn parse_contract_option(
    args: &[String],
    idx: &mut usize,
    slot: &mut Option<ContractMode>,
    cmd: &str,
) -> Result<bool, ExitCode> {
    let Some(val) = parse_value_option(args, idx, "--contracts", cmd)? else {
        return Ok(false);
    };
    if slot.is_some() {
        eprintln!("Duplicate `--contracts` option for `faro {cmd}`.");
        print_usage_stderr();
        return Err(ExitCode::from(2));
    }
    *slot = Some(parse_contract_mode(val, cmd)?);
    Ok(true)
}

fn parse_unique_str_option(
    args: &[String],
    idx: &mut usize,
    name: &str,
    slot: &mut Option<String>,
    cmd: &str,
) -> Result<bool, ExitCode> {
    let Some(val) = parse_value_option(args, idx, name, cmd)? else {
        return Ok(false);
    };
    if slot.is_some() {
        eprintln!("Duplicate `{name}` option for `faro {cmd}`.");
        print_usage_stderr();
        return Err(ExitCode::from(2));
    }
    *slot = Some(val.to_string());
    Ok(true)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmitKind {
    Bin,
    Lib,
    Obj,
    C,
    Wasm,
}

impl EmitKind {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "bin" => Some(Self::Bin),
            "lib" => Some(Self::Lib),
            "obj" => Some(Self::Obj),
            "c" => Some(Self::C),
            "wasm" => Some(Self::Wasm),
            _ => None,
        }
    }
}

static BUILD_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

struct BuildTempDir {
    path: PathBuf,
}

impl BuildTempDir {
    fn new(prefix: &str) -> Result<Self, String> {
        let pid = std::process::id();
        let seq = BUILD_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("{prefix}_{pid}_{seq}"));
        fs::create_dir_all(&path)
            .map_err(|err| format!("failed to create temp directory {}: {err}", path.display()))?;
        Ok(Self { path })
    }
}

impl Drop for BuildTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn parent_dir_or_dot(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn write_file_with_parent(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create directory {}: {err}", parent.display()))?;
        }
    }
    fs::write(path, content).map_err(|err| format!("failed to write {}: {err}", path.display()))
}

fn sanitize_c_ident(raw: &str) -> Option<String> {
    let sanitized: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if sanitized
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        Some(sanitized)
    } else {
        None
    }
}

fn default_build_prefix(inputs: &[String]) -> String {
    if inputs.len() == 1 {
        let path = Path::new(&inputs[0]);
        if path.is_file() {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                if let Some(sanitized) = sanitize_c_ident(stem) {
                    return sanitized;
                }
            }
        }
    }
    "faro_lib".to_string()
}

fn try_discover_project() -> Result<Option<ResolvedProject>, String> {
    let cwd = env::current_dir()
        .map_err(|err| format!("failed to determine current directory: {err}"))?;
    let Some(manifest_path) = find_manifest_upward(&cwd) else {
        return Ok(None);
    };
    resolve_project(&manifest_path).map(Some)
}

fn discover_project_or_usage_error(cmd: &str) -> Result<ResolvedProject, ExitCode> {
    match try_discover_project() {
        Ok(Some(proj)) => Ok(proj),
        Ok(None) => {
            eprintln!("`faro {cmd}` requires at least one file or directory.");
            print_usage_stderr();
            Err(ExitCode::from(2))
        }
        Err(err) => {
            eprintln!("error: {err}");
            Err(ExitCode::from(1))
        }
    }
}

fn load_source_files(files: &[PathBuf]) -> Result<Vec<SourceFile>, String> {
    let mut source_files = Vec::with_capacity(files.len());
    for path in files {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        source_files.push(SourceFile {
            name: path.to_string_lossy().to_string(),
            content,
        });
    }
    Ok(source_files)
}

fn load_project_sources(
    proj: &ResolvedProject,
    include_tests: bool,
) -> Result<Vec<SourceFile>, ExitCode> {
    let files = if include_tests {
        proj.all_test_files()
    } else {
        proj.all_src_files()
    };
    if files.is_empty() {
        let kind = if include_tests {
            "source or test "
        } else {
            "source "
        };
        eprintln!(
            "error: no `.faro` {kind}files found in package `{}`",
            proj.root_pkg.manifest.name
        );
        return Err(ExitCode::from(1));
    }
    load_source_files(&files).map_err(|err| {
        eprintln!("error: {err}");
        ExitCode::from(1)
    })
}

fn collect_and_check(inputs: &[String]) -> Result<CheckedWorkspace, ExitCode> {
    let source_files = match collect_workspace_sources(inputs) {
        Ok(files) => files,
        Err(err) => {
            eprintln!("error: {err}");
            print_usage_stderr();
            return Err(ExitCode::from(2));
        }
    };
    Ok(check_workspace_detailed(&source_files))
}

fn collect_faro_paths(input: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if !input.exists() {
        return Err(format!("Path does not exist: {}", input.display()));
    }
    if input.is_file() {
        out.push(input.to_path_buf());
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(input)
        .map_err(|e| format!("Failed to read directory {}: {e}", input.display()))?
        .map(|res| res.map(|e| e.path()))
        .collect::<Result<_, _>>()
        .map_err(|e| format!("Failed to iterate {}: {e}", input.display()))?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_faro_paths(&path, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some("faro") {
            out.push(path);
        }
    }
    Ok(())
}

fn collect_unique_faro_paths(paths: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut raw_files = Vec::new();
    for input in paths {
        collect_faro_paths(Path::new(input), &mut raw_files)?;
    }
    let mut seen = HashSet::new();
    let mut files = Vec::with_capacity(raw_files.len());
    for path in raw_files {
        let key = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        if seen.insert(key) {
            files.push(path);
        }
    }
    if files.is_empty() {
        return Err("no `.faro` files found in specified path(s).".to_string());
    }
    Ok(files)
}

fn collect_workspace_sources(paths: &[String]) -> Result<Vec<SourceFile>, String> {
    let files = collect_unique_faro_paths(paths)?;
    load_source_files(&files)
}

fn run_check(args: &[String]) -> ExitCode {
    let mut json_mode = false;
    let mut syntax_only = false;
    let mut types_only = false;
    let mut inputs: Vec<String> = Vec::new();
    for arg in args {
        if arg == "--json" {
            json_mode = true;
        } else if arg == "--syntax-only" {
            syntax_only = true;
        } else if arg == "--types-only" {
            types_only = true;
        } else if arg.starts_with('-') {
            eprintln!("Unknown option for `faro check`: {arg}");
            print_usage_stderr();
            return ExitCode::from(2);
        } else {
            inputs.push(arg.clone());
        }
    }
    if syntax_only && types_only {
        eprintln!("Cannot combine `--syntax-only` and `--types-only`.");
        print_usage_stderr();
        return ExitCode::from(2);
    }

    let source_files = if inputs.is_empty() {
        let proj = match discover_project_or_usage_error("check") {
            Ok(p) => p,
            Err(code) => return code,
        };
        match load_project_sources(&proj, false) {
            Ok(files) => files,
            Err(code) => return code,
        }
    } else {
        match collect_workspace_sources(&inputs) {
            Ok(files) => files,
            Err(err) => {
                eprintln!("error: {err}");
                return ExitCode::from(2);
            }
        }
    };

    let start = Instant::now();
    let all_diags: Vec<Diagnostic> = if syntax_only {
        let mut diags = Vec::new();
        for sf in &source_files {
            diags.extend(parse_file_with_verified_patches(&sf.name, &sf.content).diagnostics);
        }
        diags
    } else if types_only {
        let mut diags = Vec::new();
        let mut parsed: Vec<(String, ast::File)> = Vec::new();
        for sf in &source_files {
            let res = parse_file_with_verified_patches(&sf.name, &sf.content);
            diags.extend(res.diagnostics);
            parsed.push((sf.name.clone(), res.file));
        }
        if diags.is_empty() {
            let units: Vec<CheckUnit<'_>> = parsed
                .iter()
                .map(|(name, file)| CheckUnit {
                    module_id: name.as_str(),
                    file,
                })
                .collect();
            diags.extend(check_files(&units).diagnostics);
        }
        diags
    } else {
        check_workspace(&source_files).diagnostics
    };

    let elapsed_ms = start.elapsed().as_millis() as u64;
    let ok = all_diags.is_empty();

    if json_mode {
        let report = CheckReport {
            ok,
            elapsed_ms,
            diagnostics: all_diags,
        };
        println!("{}", report.to_json());
    } else if ok {
        println!(
            "OK: checked {} file(s) in {elapsed_ms}ms",
            source_files.len()
        );
    } else {
        print_diagnostics_stderr(&all_diags);
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn run_audit(args: &[String]) -> ExitCode {
    let mut verify = false;
    let mut json_mode = false;
    let mut show_private = false;
    let mut inputs: Vec<String> = Vec::new();
    for arg in args {
        if arg == "--verify" {
            verify = true;
        } else if arg == "--json" {
            json_mode = true;
        } else if arg == "--show-private" {
            show_private = true;
        } else if arg.starts_with('-') {
            eprintln!("Unknown option for `faro audit`: {arg}");
            print_usage_stderr();
            return ExitCode::from(2);
        } else {
            inputs.push(arg.clone());
        }
    }
    let source_files = if inputs.is_empty() {
        let proj = match discover_project_or_usage_error("audit") {
            Ok(p) => p,
            Err(code) => return code,
        };
        match load_project_sources(&proj, false) {
            Ok(files) => files,
            Err(code) => return code,
        }
    } else {
        match collect_workspace_sources(&inputs) {
            Ok(files) => files,
            Err(err) => {
                eprintln!("error: {err}");
                print_usage_stderr();
                return ExitCode::from(2);
            }
        }
    };

    let mut report = audit_workspace(&source_files);
    if verify && report.ok {
        let verify_report = verify_workspace(&source_files, None, &VerifyConfig::default());
        let updates: Vec<_> = verify_report
            .results
            .iter()
            .filter_map(|r| {
                let (passed, kill_rate) = match r.status {
                    VerifyStatus::Passed => (true, r.mutation.as_ref().map(|m| m.kill_rate_pct)),
                    VerifyStatus::Failed => (false, None),
                    VerifyStatus::Skipped => return None,
                };
                let (audit_module, audit_owner) = match r.module.split_once("::") {
                    Some((file_mod, inline_mod)) => (
                        file_mod.to_string(),
                        r.owner
                            .clone()
                            .or_else(|| Some(inline_mod.replace("::", "."))),
                    ),
                    None => (r.module.clone(), r.owner.clone()),
                };
                Some((
                    audit_module,
                    r.fn_name.clone(),
                    audit_owner,
                    passed,
                    kill_rate,
                ))
            })
            .collect();
        report.apply_verification_results(&updates);
    }
    if json_mode {
        println!("{}", report.to_json());
    } else {
        let rendered = report.to_text(show_private);
        if report.ok {
            print!("{rendered}");
        } else {
            eprint!("{rendered}");
        }
    }

    if report.ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn run_run(args: &[String]) -> ExitCode {
    let mut contract_mode: Option<ContractMode> = None;
    let mut inputs: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match parse_contract_option(args, &mut i, &mut contract_mode, "run") {
            Ok(true) => continue,
            Ok(false) => {}
            Err(code) => return code,
        }
        let arg = &args[i];
        if arg.starts_with('-') {
            eprintln!("Unknown option for `faro run`: {arg}");
            print_usage_stderr();
            return ExitCode::from(2);
        }
        inputs.push(arg.clone());
        i += 1;
    }
    let contract_mode = contract_mode.unwrap_or(ContractMode::All);

    let checked = if inputs.is_empty() {
        let proj = match discover_project_or_usage_error("run") {
            Ok(p) => p,
            Err(code) => return code,
        };
        let source_files = match load_project_sources(&proj, false) {
            Ok(files) => files,
            Err(code) => return code,
        };
        check_workspace_detailed(&source_files)
    } else {
        match collect_and_check(&inputs) {
            Ok(c) => c,
            Err(code) => return code,
        }
    };
    if !checked.diagnostics.is_empty() {
        print_diagnostics_stderr(&checked.diagnostics);
        return ExitCode::from(1);
    }

    let program = match lower_workspace(&checked) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(1);
        }
    };

    let mut interp = Interpreter::new(
        program,
        RuntimeConfig {
            contract_mode,
            ..RuntimeConfig::default()
        },
    );
    match interp.run_main() {
        Ok(EvalOutcome::Return(val)) => {
            if val != Value::Unit {
                println!("{val}");
            }
            ExitCode::SUCCESS
        }
        Ok(EvalOutcome::Fail(err)) => {
            eprintln!("error: main failed with: {err}");
            ExitCode::from(1)
        }
        Err(trap) => {
            eprintln!("error: {trap}");
            ExitCode::from(1)
        }
    }
}

fn cmd_build(args: &[String]) -> ExitCode {
    let mut freestanding = false;
    let mut verify_elide = false;
    let mut emit_kind: Option<EmitKind> = None;
    let mut contract_mode: Option<ContractMode> = None;
    let mut opt_level: Option<u8> = None;
    let mut out_opt: Option<String> = None;
    let mut header_opt: Option<String> = None;
    let mut prefix_opt: Option<String> = None;
    let mut cc_opt: Option<String> = None;
    let mut inputs: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        if args[i] == "--freestanding" {
            freestanding = true;
            i += 1;
            continue;
        }
        if args[i] == "--verify-elide" {
            verify_elide = true;
            i += 1;
            continue;
        }
        if let Some(val) = match parse_value_option(args, &mut i, "--emit", "build") {
            Ok(v) => v,
            Err(code) => return code,
        } {
            if emit_kind.is_some() {
                eprintln!("Duplicate `--emit` option for `faro build`.");
                print_usage_stderr();
                return ExitCode::from(2);
            }
            let Some(kind) = EmitKind::parse(val) else {
                eprintln!(
                    "Invalid `--emit` target `{val}` for `faro build` (expected bin, lib, obj, c, or wasm)."
                );
                print_usage_stderr();
                return ExitCode::from(2);
            };
            emit_kind = Some(kind);
            continue;
        }
        match parse_contract_option(args, &mut i, &mut contract_mode, "build") {
            Ok(true) => continue,
            Ok(false) => {}
            Err(code) => return code,
        }
        if let Some(val) = match parse_value_option(args, &mut i, "--opt", "build") {
            Ok(v) => v,
            Err(code) => return code,
        } {
            if opt_level.is_some() {
                eprintln!("Duplicate `--opt` option for `faro build`.");
                print_usage_stderr();
                return ExitCode::from(2);
            }
            let opt = match val {
                "0" => 0,
                "2" => 2,
                _ => {
                    eprintln!("Invalid `--opt` level `{val}` for `faro build` (expected 0 or 2).");
                    print_usage_stderr();
                    return ExitCode::from(2);
                }
            };
            opt_level = Some(opt);
            continue;
        }
        match parse_unique_str_option(args, &mut i, "--out", &mut out_opt, "build") {
            Ok(true) => continue,
            Ok(false) => {}
            Err(code) => return code,
        }
        match parse_unique_str_option(args, &mut i, "-o", &mut out_opt, "build") {
            Ok(true) => continue,
            Ok(false) => {}
            Err(code) => return code,
        }
        match parse_unique_str_option(args, &mut i, "--header", &mut header_opt, "build") {
            Ok(true) => continue,
            Ok(false) => {}
            Err(code) => return code,
        }
        match parse_unique_str_option(args, &mut i, "--prefix", &mut prefix_opt, "build") {
            Ok(true) => continue,
            Ok(false) => {}
            Err(code) => return code,
        }
        match parse_unique_str_option(args, &mut i, "--cc", &mut cc_opt, "build") {
            Ok(true) => continue,
            Ok(false) => {}
            Err(code) => return code,
        }
        let arg = &args[i];
        if arg.starts_with('-') {
            eprintln!("Unknown option for `faro build`: {arg}");
            print_usage_stderr();
            return ExitCode::from(2);
        }
        inputs.push(arg.clone());
        i += 1;
    }

    let proj = if inputs.is_empty() {
        match discover_project_or_usage_error("build") {
            Ok(p) => Some(p),
            Err(code) => return code,
        }
    } else {
        None
    };

    if let Some(ref p) = proj {
        if !freestanding && p.root_pkg.manifest.kind == PackageKind::Freestanding {
            freestanding = true;
        }
        if !verify_elide && p.root_pkg.manifest.verify_elide {
            verify_elide = true;
        }
        if contract_mode.is_none() {
            if let Some(ref raw_contracts) = p.root_pkg.manifest.contracts {
                let Some(parsed) = ContractMode::parse(raw_contracts) else {
                    eprintln!(
                        "error: invalid `contracts` mode `{raw_contracts}` in manifest `{}`",
                        p.root_pkg.manifest.name
                    );
                    return ExitCode::from(1);
                };
                contract_mode = Some(parsed);
            }
        }
    }

    let emit_kind = emit_kind.unwrap_or(if freestanding {
        EmitKind::Obj
    } else if let Some(ref p) = proj {
        match p.root_pkg.manifest.kind {
            PackageKind::Bin => EmitKind::Bin,
            PackageKind::Lib => EmitKind::Lib,
            PackageKind::Freestanding => EmitKind::Obj,
        }
    } else {
        EmitKind::Bin
    });
    if freestanding {
        match emit_kind {
            EmitKind::Bin => {
                eprintln!(
                    "--freestanding cannot be combined with --emit=bin (use --emit=obj or --emit=c)."
                );
                print_usage_stderr();
                return ExitCode::from(2);
            }
            EmitKind::Lib | EmitKind::Wasm => {
                eprintln!("--freestanding currently supports --emit=obj and --emit=c.");
                print_usage_stderr();
                return ExitCode::from(2);
            }
            EmitKind::Obj | EmitKind::C => {}
        }
        if header_opt.is_some() {
            eprintln!("--header is not supported with --freestanding.");
            print_usage_stderr();
            return ExitCode::from(2);
        }
    }
    let contract_mode = contract_mode.unwrap_or(ContractMode::PubOnly);
    let opt_level = opt_level.unwrap_or(0);
    let prefix = match prefix_opt {
        Some(p) => {
            let valid = !p.is_empty()
                && p.bytes().enumerate().all(|(idx, b)| {
                    matches!(
                        (idx, b),
                        (0, b'a'..=b'z' | b'A'..=b'Z' | b'_')
                            | (1.., b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_')
                    )
                });
            if !valid {
                eprintln!(
                    "Invalid `--prefix` value `{p}` for `faro build` (expected C identifier [A-Za-z_][A-Za-z0-9_]*)."
                );
                print_usage_stderr();
                return ExitCode::from(2);
            }
            p
        }
        None => match &proj {
            Some(p) => sanitize_c_ident(&p.root_pkg.manifest.name)
                .unwrap_or_else(|| "faro_lib".to_string()),
            None => default_build_prefix(&inputs),
        },
    };

    let checked = if let Some(ref p) = proj {
        let source_files = match load_project_sources(p, false) {
            Ok(files) => files,
            Err(code) => return code,
        };
        check_workspace_detailed(&source_files)
    } else {
        match collect_and_check(&inputs) {
            Ok(c) => c,
            Err(code) => return code,
        }
    };
    if !checked.diagnostics.is_empty() {
        print_diagnostics_stderr(&checked.diagnostics);
        return ExitCode::from(1);
    }

    let mir = match lower_workspace(&checked) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(1);
        }
    };

    let proven_fns = if verify_elide {
        let reports = prove_workspace_tier3(&mir, 5_000);
        let mut proven = BTreeSet::new();
        for report in reports {
            match report.status {
                SmtStatus::Proved => {
                    proven.insert(report.fn_id);
                }
                SmtStatus::Counterexample(ce) => {
                    eprintln!(
                        "error: Tier 3 verification counterexample for `{}`: {ce}",
                        report.fn_name
                    );
                    return ExitCode::from(1);
                }
                SmtStatus::Unknown(_) | SmtStatus::SolverUnavailable => {}
            }
        }
        proven
    } else {
        BTreeSet::new()
    };

    let mut cc_cfg = CcConfig::default();
    if let Some(cc) = cc_opt {
        cc_cfg.compiler = cc;
    }
    cc_cfg = cc_cfg.with_opt(opt_level);

    let default_out_dir = proj.as_ref().map(|p| p.root_pkg.root.join("dist"));

    match emit_kind {
        EmitKind::Bin => {
            if mir.entry_main.is_none() {
                eprintln!(
                    "No `main` function found for `faro build --emit=bin` (use `--emit=lib` or `--emit=c` for libraries)."
                );
                return ExitCode::from(1);
            }
            let output = match emit_c11(
                &mir,
                &CodegenOptions {
                    emit_main: true,
                    emit_tests: false,
                    check_leaks: false,
                    contract_mode,
                    test_filter: None,
                    freestanding: false,
                    proven_fns: proven_fns.clone(),
                },
            ) {
                Ok(out) => out,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
            };
            let tmp = match BuildTempDir::new("faro_build_bin") {
                Ok(t) => t,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
            };
            let tmp_c = tmp.path.join("main.c");
            if let Err(err) = fs::write(&tmp_c, &output.c_source) {
                eprintln!(
                    "error: failed to write temporary C source {}: {err}",
                    tmp_c.display()
                );
                return ExitCode::from(1);
            }
            let out_path =
                out_opt
                    .map(PathBuf::from)
                    .unwrap_or_else(|| match (&default_out_dir, &proj) {
                        (Some(dist), Some(p)) => dist.join(&p.root_pkg.manifest.name),
                        _ => PathBuf::from("a.out"),
                    });
            if let Err(err) = compile_c11_exe(&tmp_c, &out_path, &cc_cfg) {
                eprintln!("error: {err}");
                return ExitCode::from(1);
            }
            println!("OK: built {}", out_path.display());
            ExitCode::SUCCESS
        }
        EmitKind::Lib => {
            let bundle = match emit_c_abi_library(
                &mir,
                &CAbiOptions {
                    header_guard: format!("{}_H", prefix.to_uppercase()),
                    lib_prefix: prefix.clone(),
                    contract_mode,
                    proven_fns: proven_fns.clone(),
                },
            ) {
                Ok(b) => b,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
            };
            let tmp = match BuildTempDir::new("faro_build_lib") {
                Ok(t) => t,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
            };
            let tmp_c = tmp.path.join("lib.c");
            if let Err(err) = fs::write(&tmp_c, &bundle.source_c) {
                eprintln!(
                    "error: failed to write temporary C source {}: {err}",
                    tmp_c.display()
                );
                return ExitCode::from(1);
            }
            let out_path = out_opt.map(PathBuf::from).unwrap_or_else(|| {
                let file_name = format!("lib{prefix}.a");
                match &default_out_dir {
                    Some(dist) => dist.join(file_name),
                    None => PathBuf::from(file_name),
                }
            });
            if let Err(err) = compile_c11_static_lib(&tmp_c, &out_path, &cc_cfg) {
                eprintln!("error: {err}");
                return ExitCode::from(1);
            }
            let header_path = header_opt
                .map(PathBuf::from)
                .unwrap_or_else(|| parent_dir_or_dot(&out_path).join(format!("{prefix}.h")));
            if let Err(err) = write_file_with_parent(&header_path, &bundle.header_h) {
                eprintln!("error: {err}");
                return ExitCode::from(1);
            }
            println!(
                "OK: built {} and {}",
                out_path.display(),
                header_path.display()
            );
            ExitCode::SUCCESS
        }
        EmitKind::Obj => {
            let output = match emit_c11(
                &mir,
                &CodegenOptions {
                    emit_main: false,
                    emit_tests: false,
                    check_leaks: false,
                    contract_mode,
                    test_filter: None,
                    freestanding,
                    proven_fns: proven_fns.clone(),
                },
            ) {
                Ok(out) => out,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
            };
            let tmp = match BuildTempDir::new("faro_build_obj") {
                Ok(t) => t,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
            };
            let tmp_c = tmp.path.join(format!("{prefix}.c"));
            if let Err(err) = fs::write(&tmp_c, &output.c_source) {
                eprintln!(
                    "error: failed to write temporary C source {}: {err}",
                    tmp_c.display()
                );
                return ExitCode::from(1);
            }
            let out_path = out_opt.map(PathBuf::from).unwrap_or_else(|| {
                let file_name = format!("{prefix}.o");
                match &default_out_dir {
                    Some(dist) => dist.join(file_name),
                    None => PathBuf::from(file_name),
                }
            });
            let compile_res = if freestanding {
                compile_c11_freestanding_obj(&tmp_c, &out_path, &cc_cfg)
            } else {
                compile_c11_obj(&tmp_c, &out_path, &cc_cfg)
            };
            if let Err(err) = compile_res {
                eprintln!("error: {err}");
                return ExitCode::from(1);
            }
            println!("OK: built {}", out_path.display());
            ExitCode::SUCCESS
        }
        EmitKind::C => {
            let out_path = out_opt.map(PathBuf::from).unwrap_or_else(|| {
                let file_name = format!("{prefix}.c");
                match &default_out_dir {
                    Some(dist) => dist.join(file_name),
                    None => PathBuf::from(file_name),
                }
            });
            let rt_dir = parent_dir_or_dot(&out_path);
            if let Some(header_path_str) = header_opt {
                let bundle = match emit_c_abi_library(
                    &mir,
                    &CAbiOptions {
                        header_guard: format!("{}_H", prefix.to_uppercase()),
                        lib_prefix: prefix.clone(),
                        contract_mode,
                        proven_fns: proven_fns.clone(),
                    },
                ) {
                    Ok(b) => b,
                    Err(err) => {
                        eprintln!("error: {err}");
                        return ExitCode::from(1);
                    }
                };
                if let Err(err) = write_file_with_parent(&out_path, &bundle.source_c) {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
                if let Err(err) = write_runtime_files(rt_dir) {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
                let header_path = PathBuf::from(header_path_str);
                if let Err(err) = write_file_with_parent(&header_path, &bundle.header_h) {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
                println!(
                    "OK: wrote {} and {}",
                    out_path.display(),
                    header_path.display()
                );
            } else {
                let output = match emit_c11(
                    &mir,
                    &CodegenOptions {
                        emit_main: !freestanding && mir.entry_main.is_some(),
                        emit_tests: false,
                        check_leaks: false,
                        contract_mode,
                        test_filter: None,
                        freestanding,
                        proven_fns: proven_fns.clone(),
                    },
                ) {
                    Ok(out) => out,
                    Err(err) => {
                        eprintln!("error: {err}");
                        return ExitCode::from(1);
                    }
                };
                if let Err(err) = write_file_with_parent(&out_path, &output.c_source) {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
                if freestanding {
                    if let Err(err) = write_freestanding_runtime_header(rt_dir) {
                        eprintln!("error: {err}");
                        return ExitCode::from(1);
                    }
                } else if let Err(err) = write_runtime_files(rt_dir) {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
                println!("OK: wrote {}", out_path.display());
            }
            ExitCode::SUCCESS
        }
        EmitKind::Wasm => {
            let wasm_bytes = match faro_wasm::emit_wasm_module(&mir) {
                Ok(bytes) => bytes,
                Err(err) => {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
            };
            let out_path = out_opt.map(PathBuf::from).unwrap_or_else(|| {
                let file_name = format!("{prefix}.wasm");
                match &default_out_dir {
                    Some(dist) => dist.join(file_name),
                    None => PathBuf::from(file_name),
                }
            });
            if let Some(parent) = out_path.parent() {
                if !parent.as_os_str().is_empty() {
                    if let Err(err) = fs::create_dir_all(parent) {
                        eprintln!(
                            "error: failed to create directory {}: {err}",
                            parent.display()
                        );
                        return ExitCode::from(1);
                    }
                }
            }
            if let Err(err) = fs::write(&out_path, &wasm_bytes) {
                eprintln!("error: failed to write {}: {err}", out_path.display());
                return ExitCode::from(1);
            }
            if let Some(header_path_str) = header_opt {
                let bundle = match emit_c_abi_library(
                    &mir,
                    &CAbiOptions {
                        header_guard: format!("{}_H", prefix.to_uppercase()),
                        lib_prefix: prefix.clone(),
                        contract_mode,
                        proven_fns,
                    },
                ) {
                    Ok(b) => b,
                    Err(err) => {
                        eprintln!("error: {err}");
                        return ExitCode::from(1);
                    }
                };
                let header_path = PathBuf::from(header_path_str);
                if let Err(err) = write_file_with_parent(&header_path, &bundle.header_h) {
                    eprintln!("error: {err}");
                    return ExitCode::from(1);
                }
            }
            println!("OK: built {}", out_path.display());
            ExitCode::SUCCESS
        }
    }
}

fn format_test_diagnostics_json(elapsed_ms: u64, diagnostics: &[Diagnostic]) -> String {
    let mut out = String::new();
    let _ = write!(
        out,
        r#"{{"ok":false,"elapsed_ms":{elapsed_ms},"passed":0,"failed":0,"diagnostics":["#
    );
    for (idx, diag) in diagnostics.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        write_diagnostic(&mut out, diag);
    }
    out.push_str(r#"],"tests":[]}"#);
    out
}

fn format_test_suite_json(
    report: &TestSuiteReport,
    verify_report: Option<&WorkspaceVerifyReport>,
    tier3_reports: Option<&[SmtFnReport]>,
) -> String {
    let tier3_ok = tier3_reports.is_none_or(|rs| {
        !rs.iter()
            .any(|r| matches!(r.status, SmtStatus::Counterexample(_)))
    });
    let overall_ok = report.ok && verify_report.is_none_or(|vr| vr.ok) && tier3_ok;
    let tier3_elapsed_ms = tier3_reports.map_or(0, |rs| rs.iter().map(|r| r.elapsed_ms).sum());
    let elapsed_ms =
        report.elapsed_ms + verify_report.map_or(0, |vr| vr.elapsed_ms) + tier3_elapsed_ms;
    let mut out = String::new();
    let _ = write!(
        out,
        r#"{{"ok":{},"elapsed_ms":{},"passed":{},"failed":{},"tests":["#,
        if overall_ok { "true" } else { "false" },
        elapsed_ms,
        report.passed,
        report.failed,
    );
    for (idx, case) in report.tests.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(
            out,
            r#"{{"name":{},"module":{},"passed":{},"elapsed_ms":{}"#,
            escape_json_str(&case.name),
            escape_json_str(&case.module),
            if case.passed { "true" } else { "false" },
            case.elapsed_ms,
        );
        if let Some(ref err) = case.error {
            let _ = write!(out, r#","error":{}"#, escape_json_str(err));
        }
        out.push('}');
    }
    out.push(']');
    if let Some(vr) = verify_report {
        out.push_str(r#","verification":["#);
        for (idx, r) in vr.results.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let owner_json = match &r.owner {
                Some(owner) => escape_json_str(owner),
                None => "null".to_string(),
            };
            let status_str = match r.status {
                VerifyStatus::Passed => "passed",
                VerifyStatus::Failed => "failed",
                VerifyStatus::Skipped => "skipped",
            };
            let (kill_rate_json, total_mut_json, killed_mut_json, survived_mut_json) =
                match &r.mutation {
                    Some(m) => (
                        m.kill_rate_pct.to_string(),
                        m.total_mutants.to_string(),
                        m.killed_mutants.to_string(),
                        m.survived_mutants.to_string(),
                    ),
                    None => (
                        "null".to_string(),
                        "null".to_string(),
                        "null".to_string(),
                        "null".to_string(),
                    ),
                };
            let _ = write!(
                out,
                r#"{{"fn_name":{},"owner":{},"module":{},"status":{},"cases_run":{},"passed_cases":{},"fail_cases":{},"kill_rate_pct":{},"total_mutants":{},"killed_mutants":{},"survived_mutants":{}"#,
                escape_json_str(&r.fn_name),
                owner_json,
                escape_json_str(&r.module),
                escape_json_str(status_str),
                r.property.cases_run,
                r.property.passed_cases,
                r.property.fail_cases,
                kill_rate_json,
                total_mut_json,
                killed_mut_json,
                survived_mut_json,
            );
            if let Some(ref ce) = r.property.counterexample {
                out.push_str(r#","counterexample":{"args":["#);
                for (arg_idx, arg) in ce.args.iter().enumerate() {
                    if arg_idx > 0 {
                        out.push(',');
                    }
                    out.push_str(&escape_json_str(arg));
                }
                let _ = write!(
                    out,
                    r#"],"trap_kind":{},"message":{}}}"#,
                    escape_json_str(&ce.trap_kind),
                    escape_json_str(&ce.message),
                );
            }
            out.push('}');
        }
        out.push(']');
    }
    if let Some(t3) = tier3_reports {
        out.push_str(r#","tier3":["#);
        for (idx, r) in t3.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            let (status_str, detail_json) = match &r.status {
                SmtStatus::Proved => ("proved", "null".to_string()),
                SmtStatus::Counterexample(ce) => ("counterexample", escape_json_str(ce)),
                SmtStatus::Unknown(reason) => ("unknown", escape_json_str(reason)),
                SmtStatus::SolverUnavailable => {
                    ("solver_unavailable", escape_json_str("z3 binary not found"))
                }
            };
            let _ = write!(
                out,
                r#"{{"fn_name":{},"module":{},"status":{},"obligations_checked":{},"elapsed_ms":{},"detail":{}}}"#,
                escape_json_str(&r.fn_name),
                escape_json_str(&r.module),
                escape_json_str(status_str),
                r.obligations_checked,
                r.elapsed_ms,
                detail_json,
            );
        }
        out.push(']');
    }
    out.push('}');
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TestBackend {
    Mir,
    C11,
}

impl TestBackend {
    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "mir" => Some(Self::Mir),
            "c11" => Some(Self::C11),
            _ => None,
        }
    }
}

fn run_c11_tests(
    program: &MirProgram,
    contract_mode: ContractMode,
    filter: Option<&str>,
) -> Result<TestSuiteReport, String> {
    let suite_start = Instant::now();
    let selected_tests: Vec<(String, String)> = program
        .tests
        .iter()
        .filter_map(|&fn_id| program.get_fn(fn_id))
        .filter(|func| test_matches_filter(func, filter))
        .map(|func| (func.module_id.clone(), func.name.clone()))
        .collect();

    let output = emit_c11(
        program,
        &CodegenOptions {
            emit_main: false,
            emit_tests: true,
            check_leaks: true,
            contract_mode,
            test_filter: filter.map(str::to_string),
            freestanding: false,
            ..Default::default()
        },
    )?;

    let tmp = BuildTempDir::new("faro_test_c11")?;
    let tmp_c = tmp.path.join("faro_tests.c");
    fs::write(&tmp_c, &output.c_source).map_err(|err| {
        format!(
            "failed to write temporary C source {}: {err}",
            tmp_c.display()
        )
    })?;
    let exe_name = format!("faro_tests{}", std::env::consts::EXE_SUFFIX);
    let tmp_exe = tmp.path.join(exe_name);
    compile_c11_exe(&tmp_c, &tmp_exe, &CcConfig::default())?;

    let exec_out = std::process::Command::new(&tmp_exe)
        .output()
        .map_err(|err| {
            format!(
                "failed to execute C11 test runner {}: {err}",
                tmp_exe.display()
            )
        })?;

    let stdout_str = String::from_utf8_lossy(&exec_out.stdout);
    let stderr_str = String::from_utf8_lossy(&exec_out.stderr).trim().to_string();
    let passed_names: Vec<&str> = stdout_str
        .lines()
        .filter_map(|line| line.trim_end_matches('\r').strip_prefix("FARO_TEST_PASS "))
        .collect();

    let mut cases = Vec::new();
    let mut passed_count = 0usize;
    let mut failed_count = 0usize;
    let mut pass_idx = 0usize;
    let exit_ok = exec_out.status.success();
    let exit_code = exec_out.status.code();

    for (module, name) in &selected_tests {
        if passed_names.get(pass_idx) == Some(&name.as_str()) {
            pass_idx += 1;
            passed_count += 1;
            cases.push(TestCaseResult {
                name: name.clone(),
                module: module.clone(),
                passed: true,
                elapsed_ms: 0,
                error: None,
            });
        } else {
            failed_count += 1;
            let err_msg = if !stderr_str.is_empty() {
                stderr_str.clone()
            } else if let Some(code) = exit_code {
                format!("C11 test runner exited with status {code}")
            } else {
                "C11 test runner terminated by signal".to_string()
            };
            cases.push(TestCaseResult {
                name: name.clone(),
                module: module.clone(),
                passed: false,
                elapsed_ms: 0,
                error: Some(err_msg),
            });
            break;
        }
    }

    if !exit_ok && failed_count == 0 {
        failed_count += 1;
        let case_name = if exit_code == Some(102) {
            "<leak-check>"
        } else {
            "<runtime>"
        };
        let err_msg = if !stderr_str.is_empty() {
            stderr_str
        } else if let Some(code) = exit_code {
            format!("C11 test runner exited with status {code}")
        } else {
            "C11 test runner terminated by signal".to_string()
        };
        cases.push(TestCaseResult {
            name: case_name.to_string(),
            module: "<c11>".to_string(),
            passed: false,
            elapsed_ms: 0,
            error: Some(err_msg),
        });
    }

    Ok(TestSuiteReport {
        ok: exit_ok && failed_count == 0,
        elapsed_ms: suite_start.elapsed().as_millis() as u64,
        passed: passed_count,
        failed: failed_count,
        tests: cases,
    })
}

fn run_test(args: &[String]) -> ExitCode {
    let mut backend: Option<TestBackend> = None;
    let mut verify = false;
    let mut tier3 = false;
    let mut json_mode = false;
    let mut filter: Option<String> = None;
    let mut contract_mode: Option<ContractMode> = None;
    let mut inputs: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if let Some(val) = match parse_value_option(args, &mut i, "--backend", "test") {
            Ok(v) => v,
            Err(code) => return code,
        } {
            if backend.is_some() {
                eprintln!("Duplicate `--backend` option for `faro test`.");
                print_usage_stderr();
                return ExitCode::from(2);
            }
            let Some(kind) = TestBackend::parse(val) else {
                eprintln!(
                    "Invalid `--backend` value `{val}` for `faro test` (expected mir or c11)."
                );
                print_usage_stderr();
                return ExitCode::from(2);
            };
            backend = Some(kind);
            continue;
        }
        if let Some(val) = match parse_value_option(args, &mut i, "--filter", "test") {
            Ok(v) => v,
            Err(code) => return code,
        } {
            if filter.is_some() {
                eprintln!("Duplicate `--filter` option for `faro test`.");
                print_usage_stderr();
                return ExitCode::from(2);
            }
            filter = Some(val.to_string());
            continue;
        }
        match parse_contract_option(args, &mut i, &mut contract_mode, "test") {
            Ok(true) => continue,
            Ok(false) => {}
            Err(code) => return code,
        }
        let arg = &args[i];
        if arg == "--verify" {
            verify = true;
            i += 1;
        } else if arg == "--tier3" {
            tier3 = true;
            i += 1;
        } else if arg == "--json" {
            json_mode = true;
            i += 1;
        } else if arg.starts_with('-') {
            eprintln!("Unknown option for `faro test`: {arg}");
            print_usage_stderr();
            return ExitCode::from(2);
        } else {
            inputs.push(arg.clone());
            i += 1;
        }
    }
    let backend = backend.unwrap_or(TestBackend::Mir);
    let contract_mode = contract_mode.unwrap_or(ContractMode::All);

    if backend == TestBackend::C11 && verify {
        eprintln!("--verify is only supported with --backend=mir.");
        print_usage_stderr();
        return ExitCode::from(2);
    }

    let start = Instant::now();
    let source_files = if inputs.is_empty() {
        let proj = match discover_project_or_usage_error("test") {
            Ok(p) => p,
            Err(code) => return code,
        };
        match load_project_sources(&proj, true) {
            Ok(files) => files,
            Err(code) => return code,
        }
    } else {
        match collect_workspace_sources(&inputs) {
            Ok(files) => files,
            Err(err) => {
                eprintln!("error: {err}");
                print_usage_stderr();
                return ExitCode::from(2);
            }
        }
    };
    let mut checked = check_workspace_detailed(&source_files);
    if !checked.diagnostics.is_empty() {
        if json_mode {
            faro_check::patches::verify_workspace_patches(&checked.files, &mut checked.diagnostics);
            let elapsed_ms = start.elapsed().as_millis() as u64;
            println!(
                "{}",
                format_test_diagnostics_json(elapsed_ms, &checked.diagnostics)
            );
        } else {
            print_diagnostics_stderr(&checked.diagnostics);
        }
        return ExitCode::from(1);
    }

    let program = match lower_workspace(&checked) {
        Ok(p) => p,
        Err(err) => {
            let elapsed_ms = start.elapsed().as_millis() as u64;
            if json_mode {
                let diag = Diagnostic::error("E_LOWER", Span::new("", 0, 0), err);
                println!("{}", format_test_diagnostics_json(elapsed_ms, &[diag]));
            } else {
                eprintln!("error: {err}");
            }
            return ExitCode::from(1);
        }
    };

    let tier3_reports = if tier3 {
        let mut reports = prove_workspace_tier3(&program, 5_000);
        if let Some(pat) = filter.as_deref() {
            reports.retain(|r| {
                let qualified = format!("{}::{}", r.module, r.fn_name);
                r.fn_name.contains(pat) || qualified.contains(pat)
            });
        }
        Some(reports)
    } else {
        None
    };

    let (report, verify_report) = match backend {
        TestBackend::Mir => {
            let mut interp = Interpreter::new(
                program,
                RuntimeConfig {
                    contract_mode,
                    ..RuntimeConfig::default()
                },
            );
            let report = interp.run_tests(filter.as_deref());
            let verify_report = if verify {
                let mut vr = verify_workspace(&source_files, None, &VerifyConfig::default());
                if let Some(pat) = filter.as_deref() {
                    vr.results.retain(|r| {
                        let owner_qualified = match &r.owner {
                            Some(owner) => format!("{owner}.{}", r.fn_name),
                            None => r.fn_name.clone(),
                        };
                        let full_qualified = format!("{}::{owner_qualified}", r.module);
                        r.fn_name.contains(pat)
                            || owner_qualified.contains(pat)
                            || full_qualified.contains(pat)
                    });
                    vr.ok = vr.diagnostics.is_empty()
                        && vr.results.iter().all(|r| r.status != VerifyStatus::Failed);
                }
                Some(vr)
            } else {
                None
            };
            (report, verify_report)
        }
        TestBackend::C11 => match run_c11_tests(&program, contract_mode, filter.as_deref()) {
            Ok(report) => (report, None),
            Err(err) => {
                let elapsed_ms = start.elapsed().as_millis() as u64;
                if json_mode {
                    let diag = Diagnostic::error("E_C11", Span::new("", 0, 0), err);
                    println!("{}", format_test_diagnostics_json(elapsed_ms, &[diag]));
                } else {
                    eprintln!("error: {err}");
                }
                return ExitCode::from(1);
            }
        },
    };
    let tier3_ok = tier3_reports.as_ref().is_none_or(|rs| {
        !rs.iter()
            .any(|r| matches!(r.status, SmtStatus::Counterexample(_)))
    });
    let overall_ok = report.ok && verify_report.as_ref().is_none_or(|vr| vr.ok) && tier3_ok;

    if json_mode {
        println!(
            "{}",
            format_test_suite_json(&report, verify_report.as_ref(), tier3_reports.as_deref())
        );
    } else {
        for case in &report.tests {
            if case.passed {
                println!(
                    "PASS {}::{} ({}ms)",
                    case.module, case.name, case.elapsed_ms
                );
            } else {
                let err = case.error.as_deref().unwrap_or("unknown error");
                println!(
                    "FAIL {}::{} ({}ms): {err}",
                    case.module, case.name, case.elapsed_ms
                );
            }
        }
        let status = if report.ok { "ok" } else { "FAILED" };
        println!(
            "test result: {status}. {} passed; {} failed ({}ms)",
            report.passed, report.failed, report.elapsed_ms
        );
        if let Some(ref vr) = verify_report {
            for r in &vr.results {
                let fn_label = match &r.owner {
                    Some(owner) => format!("{}::{owner}.{}", r.module, r.fn_name),
                    None => format!("{}::{}", r.module, r.fn_name),
                };
                match r.status {
                    VerifyStatus::Passed => {
                        let kill_str = match &r.mutation {
                            Some(m) => format!("kill_rate={}%", m.kill_rate_pct),
                            None => "kill_rate=n/a".to_string(),
                        };
                        println!(
                            "VERIFY PASS {fn_label} (cases={}, {kill_str}, {}ms)",
                            r.property.cases_run, r.elapsed_ms
                        );
                    }
                    VerifyStatus::Failed => {
                        let ce_str = match &r.property.counterexample {
                            Some(ce) => format!(
                                "args=[{}], {}: {}",
                                ce.args.join(", "),
                                ce.trap_kind,
                                ce.message
                            ),
                            None => "property check failed".to_string(),
                        };
                        println!("VERIFY FAIL {fn_label}: {ce_str} ({}ms)", r.elapsed_ms);
                    }
                    VerifyStatus::Skipped => {
                        let reason = r.property.skipped_reason.as_deref().unwrap_or("skipped");
                        println!("VERIFY SKIP {fn_label}: {reason}");
                    }
                }
            }
            let v_passed = vr
                .results
                .iter()
                .filter(|r| r.status == VerifyStatus::Passed)
                .count();
            let v_failed = vr
                .results
                .iter()
                .filter(|r| r.status == VerifyStatus::Failed)
                .count();
            let v_skipped = vr
                .results
                .iter()
                .filter(|r| r.status == VerifyStatus::Skipped)
                .count();
            let v_status = if vr.ok { "ok" } else { "FAILED" };
            println!(
                "verify result: {v_status}. {v_passed} passed; {v_failed} failed; {v_skipped} skipped ({}ms)",
                vr.elapsed_ms
            );
        }
        if let Some(ref t3) = tier3_reports {
            for r in t3 {
                match &r.status {
                    SmtStatus::Proved => {
                        println!(
                            "tier3: {} -> proved ({} obligations, {}ms)",
                            r.fn_name, r.obligations_checked, r.elapsed_ms
                        );
                    }
                    SmtStatus::Counterexample(ce) => {
                        println!(
                            "tier3: {} -> counterexample ({} obligations, {}ms): {ce}",
                            r.fn_name, r.obligations_checked, r.elapsed_ms
                        );
                    }
                    SmtStatus::Unknown(reason) => {
                        println!(
                            "tier3: {} -> unknown ({} obligations, {}ms): {reason}",
                            r.fn_name, r.obligations_checked, r.elapsed_ms
                        );
                    }
                    SmtStatus::SolverUnavailable => {
                        println!(
                            "tier3: {} -> solver_unavailable ({} obligations, {}ms)",
                            r.fn_name, r.obligations_checked, r.elapsed_ms
                        );
                    }
                }
            }
        }
    }

    if overall_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn run_mcp(args: &[String]) -> ExitCode {
    let mut root_arg: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--root" {
            if root_arg.is_some() {
                eprintln!("Duplicate `--root` option for `faro mcp`.");
                print_usage_stderr();
                return ExitCode::from(2);
            }
            let Some(val) = args.get(i + 1) else {
                eprintln!("Missing directory after `--root` for `faro mcp`.");
                print_usage_stderr();
                return ExitCode::from(2);
            };
            if val.is_empty() {
                eprintln!("Empty directory for `--root` in `faro mcp`.");
                print_usage_stderr();
                return ExitCode::from(2);
            }
            root_arg = Some(PathBuf::from(val));
            i += 2;
        } else if let Some(val) = arg.strip_prefix("--root=") {
            if root_arg.is_some() {
                eprintln!("Duplicate `--root` option for `faro mcp`.");
                print_usage_stderr();
                return ExitCode::from(2);
            }
            if val.is_empty() {
                eprintln!("Empty directory for `--root` in `faro mcp`.");
                print_usage_stderr();
                return ExitCode::from(2);
            }
            root_arg = Some(PathBuf::from(val));
            i += 1;
        } else if arg.starts_with('-') {
            eprintln!("Unknown option for `faro mcp`: {arg}");
            print_usage_stderr();
            return ExitCode::from(2);
        } else {
            eprintln!("Unexpected positional argument for `faro mcp`: {arg}");
            print_usage_stderr();
            return ExitCode::from(2);
        }
    }

    let root = match root_arg {
        Some(path) => path,
        None => match env::current_dir() {
            Ok(cwd) => cwd,
            Err(e) => {
                eprintln!("error: failed to determine current directory: {e}");
                return ExitCode::from(1);
            }
        },
    };

    if !root.exists() {
        eprintln!("error: --root path does not exist: {}", root.display());
        print_usage_stderr();
        return ExitCode::from(2);
    }
    if !root.is_dir() {
        eprintln!("error: --root path is not a directory: {}", root.display());
        print_usage_stderr();
        return ExitCode::from(2);
    }

    let stdin = io::stdin().lock();
    let stdout = io::stdout().lock();
    match faro_mcp::server::serve_stdio(stdin, stdout, root) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: mcp server failed: {e}");
            ExitCode::from(1)
        }
    }
}

fn run_lsp(args: &[String]) -> ExitCode {
    for arg in args {
        if arg == "--stdio" {
            continue;
        }
        if arg.starts_with('-') {
            eprintln!("Unknown option for `faro lsp`: {arg}");
        } else {
            eprintln!("Unexpected positional argument for `faro lsp`: {arg}");
        }
        print_usage_stderr();
        return ExitCode::from(2);
    }

    let stdin = io::stdin().lock();
    let stdout = io::stdout().lock();
    match faro_lsp::run_stdio(stdin, stdout) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: lsp server failed: {e}");
            ExitCode::from(1)
        }
    }
}

fn cmd_fmt(args: &[String]) -> ExitCode {
    let mut check_only = false;
    let mut to_stdout = false;
    let mut inputs: Vec<String> = Vec::new();
    for arg in args {
        if arg == "--check" {
            check_only = true;
        } else if arg == "--stdout" {
            to_stdout = true;
        } else if arg.starts_with('-') {
            eprintln!("Unknown option for `faro fmt`: {arg}");
            print_usage_stderr();
            return ExitCode::from(2);
        } else {
            inputs.push(arg.clone());
        }
    }
    if check_only && to_stdout {
        eprintln!("Cannot combine `--check` and `--stdout` for `faro fmt`.");
        print_usage_stderr();
        return ExitCode::from(2);
    }
    let paths = if inputs.is_empty() {
        let proj = match discover_project_or_usage_error("fmt") {
            Ok(p) => p,
            Err(code) => return code,
        };
        let files = proj.root_fmt_files();
        if files.is_empty() {
            eprintln!(
                "error: no `.faro` files found in package `{}`",
                proj.root_pkg.manifest.name
            );
            return ExitCode::from(1);
        }
        files
    } else {
        match collect_unique_faro_paths(&inputs) {
            Ok(paths) => paths,
            Err(err) => {
                eprintln!("error: {err}");
                print_usage_stderr();
                return ExitCode::from(2);
            }
        }
    };
    if to_stdout && paths.len() != 1 {
        eprintln!("`faro fmt --stdout` requires exactly one `.faro` file.");
        print_usage_stderr();
        return ExitCode::from(2);
    }

    let opts = FormatOptions::default();
    let mut formatted_files: Vec<(PathBuf, FormatResult)> = Vec::with_capacity(paths.len());
    let mut all_diags: Vec<Diagnostic> = Vec::new();
    for path in paths {
        let source = match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(err) => {
                eprintln!("error: failed to read {}: {err}", path.display());
                return ExitCode::from(1);
            }
        };
        let display_name = path.to_string_lossy();
        match format_source(&display_name, &source, &opts) {
            Ok(result) => formatted_files.push((path, result)),
            Err(diags) => all_diags.extend(diags),
        }
    }
    if !all_diags.is_empty() {
        print_diagnostics_stderr(&all_diags);
        return ExitCode::from(1);
    }

    if to_stdout {
        print!("{}", formatted_files[0].1.formatted);
        return ExitCode::SUCCESS;
    }

    if check_only {
        let mut any_changed = false;
        for (path, result) in &formatted_files {
            if result.changed {
                eprintln!("would reformat: {}", path.display());
                any_changed = true;
            }
        }
        return if any_changed {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        };
    }

    for (path, result) in &formatted_files {
        if result.changed {
            if let Err(err) = fs::write(path, &result.formatted) {
                eprintln!("error: failed to write {}: {err}", path.display());
                return ExitCode::from(1);
            }
        }
    }
    ExitCode::SUCCESS
}

fn sanitize_pkg_name(raw: &str) -> String {
    let mut sanitized: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        return "faro_pkg".to_string();
    }
    if !sanitized
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
    {
        sanitized.insert(0, '_');
    }
    debug_assert!(is_valid_pkg_name(&sanitized));
    sanitized
}

fn normalize_path_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if matches!(
                    out.components().next_back(),
                    Some(std::path::Component::Normal(_))
                ) {
                    out.pop();
                } else if !out.has_root() {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    out
}

fn derive_pkg_name_from_dir(target_dir: &Path) -> String {
    let abs = if target_dir.is_absolute() {
        target_dir.to_path_buf()
    } else if let Ok(cwd) = env::current_dir() {
        cwd.join(target_dir)
    } else {
        target_dir.to_path_buf()
    };
    let resolved = if abs.exists() {
        fs::canonicalize(&abs).unwrap_or_else(|_| normalize_path_lexically(&abs))
    } else {
        normalize_path_lexically(&abs)
    };
    let raw_name = resolved
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("faro_pkg");
    sanitize_pkg_name(raw_name)
}

fn cmd_init(args: &[String]) -> ExitCode {
    let mut kind: Option<PackageKind> = None;
    let mut name_opt: Option<String> = None;
    let mut dir_opt: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        let flag_kind = match arg.as_str() {
            "--bin" => Some(PackageKind::Bin),
            "--lib" => Some(PackageKind::Lib),
            "--freestanding" => Some(PackageKind::Freestanding),
            _ => None,
        };
        if let Some(k) = flag_kind {
            if kind.is_some() {
                eprintln!("Conflicting or duplicate package kind option `{arg}` for `faro init`.");
                print_usage_stderr();
                return ExitCode::from(2);
            }
            kind = Some(k);
            i += 1;
            continue;
        }
        match parse_unique_str_option(args, &mut i, "--name", &mut name_opt, "init") {
            Ok(true) => continue,
            Ok(false) => {}
            Err(code) => return code,
        }
        if arg.starts_with('-') {
            eprintln!("Unknown option for `faro init`: {arg}");
            print_usage_stderr();
            return ExitCode::from(2);
        }
        if dir_opt.is_some() {
            eprintln!("Unexpected extra positional argument `{arg}` for `faro init`.");
            print_usage_stderr();
            return ExitCode::from(2);
        }
        dir_opt = Some(arg.clone());
        i += 1;
    }

    let kind = kind.unwrap_or(PackageKind::Bin);
    let target_dir = PathBuf::from(dir_opt.as_deref().unwrap_or("."));
    let pkg_name = name_opt.unwrap_or_else(|| derive_pkg_name_from_dir(&target_dir));

    match scaffold_project(&target_dir, &pkg_name, kind) {
        Ok(_files) => {
            println!(
                "Initialized Faro {} package `{pkg_name}` in {}",
                kind.as_str(),
                target_dir.display()
            );
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_usage_stderr();
        return ExitCode::from(2);
    };

    match cmd {
        "init" => cmd_init(&args[1..]),
        "check" => run_check(&args[1..]),
        "fmt" => cmd_fmt(&args[1..]),
        "audit" => run_audit(&args[1..]),
        "run" => run_run(&args[1..]),
        "build" => cmd_build(&args[1..]),
        "test" => run_test(&args[1..]),
        "mcp" => run_mcp(&args[1..]),
        "lsp" => run_lsp(&args[1..]),
        "spec" => {
            if args.get(1).map(String::as_str) == Some("--ai") && args.len() == 2 {
                print!("{AI_PRIMER}");
                ExitCode::SUCCESS
            } else {
                eprintln!("Usage: faro spec --ai");
                ExitCode::from(2)
            }
        }
        "--version" | "-V" => {
            println!("faro 0.1.0 (spec v0.2)");
            ExitCode::SUCCESS
        }
        "--help" | "-h" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("Unknown subcommand: {other}");
            print_usage_stderr();
            ExitCode::from(2)
        }
    }
}
