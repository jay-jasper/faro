use faro_audit::audit_workspace;
use faro_check::{check_workspace, SourceFile};
use faro_diag::{CheckReport, Diagnostic};
use faro_syntax::{ast, parse_file_with_verified_patches};
use faro_types::{check_files, CheckUnit};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

const AI_PRIMER: &str = include_str!("../../../spec/ai-primer.md");

const USAGE: &str = "Usage:\n  faro check [--json] [--syntax-only | --types-only] <file_or_dir>...\n  faro audit [--json] [--show-private] <file_or_dir>...\n  faro mcp [--root <dir>]\n  faro spec --ai\n  faro --version\n  faro --help";

fn print_usage_stderr() {
    eprintln!("{USAGE}");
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

fn collect_workspace_sources(paths: &[String]) -> Result<Vec<SourceFile>, String> {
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

    let mut source_files = Vec::with_capacity(files.len());
    for path in &files {
        let content = fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        source_files.push(SourceFile {
            name: path.to_string_lossy().to_string(),
            content,
        });
    }
    Ok(source_files)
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
    if inputs.is_empty() {
        eprintln!("`faro check` requires at least one file or directory.");
        print_usage_stderr();
        return ExitCode::from(2);
    }

    let source_files = match collect_workspace_sources(&inputs) {
        Ok(files) => files,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::from(2);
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
        for d in &all_diags {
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

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn run_audit(args: &[String]) -> ExitCode {
    let mut json_mode = false;
    let mut show_private = false;
    let mut inputs: Vec<String> = Vec::new();
    for arg in args {
        if arg == "--json" {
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
    if inputs.is_empty() {
        eprintln!("`faro audit` requires at least one file or directory.");
        print_usage_stderr();
        return ExitCode::from(2);
    }

    let source_files = match collect_workspace_sources(&inputs) {
        Ok(files) => files,
        Err(err) => {
            eprintln!("error: {err}");
            print_usage_stderr();
            return ExitCode::from(2);
        }
    };

    let report = audit_workspace(&source_files);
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

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_usage_stderr();
        return ExitCode::from(2);
    };

    match cmd {
        "check" => run_check(&args[1..]),
        "audit" => run_audit(&args[1..]),
        "mcp" => run_mcp(&args[1..]),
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
