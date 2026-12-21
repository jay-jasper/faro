//! Hosted Perceus C11 runtime and C11 backend foundation for Faro.

pub mod builtins;
pub mod c_abi;
pub mod caps;
pub mod codegen;
pub mod mangle;
pub mod rc;
pub mod types;

pub use c_abi::{emit_c_abi_library, CAbiBundle, CAbiOptions};
pub use codegen::{emit_c11, test_matches_filter, CodegenOptions, CodegenOutput};

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// Embedded C11 header for the hosted Perceus runtime.
pub const FARO_RT_H: &str = include_str!("../../../runtime/faro_rt.h");

/// Embedded C11 implementation for the hosted Perceus runtime.
pub const FARO_RT_C: &str = include_str!("../../../runtime/faro_rt.c");

/// Embedded freestanding ISO C11 runtime header (zero libc, zero heap).
pub const FARO_RT_FREESTANDING_H: &str = include_str!("../../../runtime/faro_rt_freestanding.h");

static TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

/// Configuration for invoking the host C11 compiler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CcConfig {
    pub compiler: String,
    pub flags: Vec<String>,
}

impl Default for CcConfig {
    fn default() -> Self {
        let compiler = std::env::var("CC")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "cc".to_string());
        Self {
            compiler,
            flags: vec![
                "-std=c11".to_string(),
                "-Wall".to_string(),
                "-Wextra".to_string(),
                "-Werror".to_string(),
            ],
        }
    }
}

impl CcConfig {
    /// Appends an optimization flag (e.g. `-O0` or `-O2`) to the compiler invocation.
    pub fn with_opt(mut self, opt: u8) -> Self {
        self.flags.push(format!("-O{opt}"));
        self
    }
}

/// Writes `faro_rt.h` and `faro_rt.c` into `dir`, returning `(header_path, source_path)`.
pub fn write_runtime_files(dir: &Path) -> Result<(PathBuf, PathBuf), String> {
    fs::create_dir_all(dir).map_err(|err| {
        format!(
            "failed to create runtime directory {}: {err}",
            dir.display()
        )
    })?;
    let header_path = dir.join("faro_rt.h");
    let source_path = dir.join("faro_rt.c");
    fs::write(&header_path, FARO_RT_H)
        .map_err(|err| format!("failed to write {}: {err}", header_path.display()))?;
    fs::write(&source_path, FARO_RT_C)
        .map_err(|err| format!("failed to write {}: {err}", source_path.display()))?;
    Ok((header_path, source_path))
}

/// Writes `faro_rt_freestanding.h` into `dir`, returning its path.
pub fn write_freestanding_runtime_header(dir: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|err| {
        format!(
            "failed to create runtime directory {}: {err}",
            dir.display()
        )
    })?;
    let header_path = dir.join("faro_rt_freestanding.h");
    fs::write(&header_path, FARO_RT_FREESTANDING_H)
        .map_err(|err| format!("failed to write {}: {err}", header_path.display()))?;
    Ok(header_path)
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create_temp_dir(prefix: &str) -> Result<TempDirGuard, String> {
    let pid = std::process::id();
    let seq = TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("{prefix}_{pid}_{seq}"));
    fs::create_dir_all(&dir)
        .map_err(|err| format!("failed to create temp directory {}: {err}", dir.display()))?;
    Ok(TempDirGuard(dir))
}

fn ensure_parent_dir(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "failed to create output directory {}: {err}",
                    parent.display()
                )
            })?;
        }
    }
    Ok(())
}

fn resolve_runtime_dir_for_source(
    c_source: &Path,
) -> Result<(Option<TempDirGuard>, PathBuf, PathBuf), String> {
    let source_parent = c_source
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let local_h = source_parent.join("faro_rt.h");
    let local_c = source_parent.join("faro_rt.c");

    if local_h.is_file() && local_c.is_file() {
        Ok((None, source_parent.to_path_buf(), local_c))
    } else {
        let guard = create_temp_dir("faro_c11_rt")?;
        let dir = guard.0.clone();
        write_runtime_files(&dir)?;
        let c_path = dir.join("faro_rt.c");
        Ok((Some(guard), dir, c_path))
    }
}

fn resolve_freestanding_runtime_dir_for_source(
    c_source: &Path,
) -> Result<(Option<TempDirGuard>, PathBuf), String> {
    let source_parent = c_source
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let local_h = source_parent.join("faro_rt_freestanding.h");

    if local_h.is_file() {
        Ok((None, source_parent.to_path_buf()))
    } else {
        let guard = create_temp_dir("faro_c11_fs_rt")?;
        let dir = guard.0.clone();
        write_freestanding_runtime_header(&dir)?;
        Ok((Some(guard), dir))
    }
}

fn run_tool(cmd: &mut Command, label: &str) -> Result<(), String> {
    let output = cmd
        .output()
        .map_err(|err| format!("failed to invoke {label}: {err}"))?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "{label} failed with status {}:\nstdout:\n{}\nstderr:\n{}",
            output.status, stdout, stderr
        ));
    }
    Ok(())
}

fn push_pthread_flag(cmd: &mut Command, config: &CcConfig) {
    if !config.flags.iter().any(|f| f == "-pthread") {
        cmd.arg("-pthread");
    }
}

/// Compiles `c_source` together with the hosted Perceus C11 runtime into `output_exe`.
pub fn compile_c11_exe(
    c_source: &Path,
    output_exe: &Path,
    config: &CcConfig,
) -> Result<(), String> {
    ensure_parent_dir(output_exe)?;
    let (_rt_guard, rt_dir, rt_c) = resolve_runtime_dir_for_source(c_source)?;

    let mut cmd = Command::new(&config.compiler);
    cmd.args(&config.flags);
    push_pthread_flag(&mut cmd, config);
    cmd.arg("-I")
        .arg(&rt_dir)
        .arg(c_source)
        .arg(&rt_c)
        .arg("-o")
        .arg(output_exe);
    run_tool(&mut cmd, &format!("C11 compiler '{}'", config.compiler))
}

/// Compiles `c_source` in hosted ISO C11 mode into an object file `output_obj`.
pub fn compile_c11_obj(
    c_source: &Path,
    output_obj: &Path,
    config: &CcConfig,
) -> Result<(), String> {
    ensure_parent_dir(output_obj)?;
    let (_rt_guard, rt_dir, _rt_c) = resolve_runtime_dir_for_source(c_source)?;

    let mut cmd = Command::new(&config.compiler);
    cmd.args(&config.flags);
    push_pthread_flag(&mut cmd, config);
    cmd.arg("-c")
        .arg("-I")
        .arg(&rt_dir)
        .arg(c_source)
        .arg("-o")
        .arg(output_obj);
    run_tool(&mut cmd, &format!("C11 compiler '{}'", config.compiler))
}

/// Compiles `c_source` in freestanding ISO C11 mode into an object file `output_obj`.
pub fn compile_c11_freestanding_obj(
    c_source: &Path,
    output_obj: &Path,
    config: &CcConfig,
) -> Result<(), String> {
    ensure_parent_dir(output_obj)?;
    let (_rt_guard, rt_dir) = resolve_freestanding_runtime_dir_for_source(c_source)?;

    let mut cmd = Command::new(&config.compiler);
    cmd.args(&config.flags)
        .arg("-ffreestanding")
        .arg("-c")
        .arg("-I")
        .arg(&rt_dir)
        .arg(c_source)
        .arg("-o")
        .arg(output_obj);
    run_tool(&mut cmd, &format!("C11 compiler '{}'", config.compiler))
}

/// Compiles `c_source` and the hosted Perceus C11 runtime into a standalone static archive `output_lib`.
pub fn compile_c11_static_lib(
    c_source: &Path,
    output_lib: &Path,
    config: &CcConfig,
) -> Result<(), String> {
    ensure_parent_dir(output_lib)?;
    let (_rt_guard, rt_dir, rt_c) = resolve_runtime_dir_for_source(c_source)?;
    let obj_dir = create_temp_dir("faro_c11_obj")?;
    let lib_obj = obj_dir.0.join("faro_lib.o");
    let rt_obj = obj_dir.0.join("faro_rt.o");

    let mut lib_cmd = Command::new(&config.compiler);
    lib_cmd.args(&config.flags);
    push_pthread_flag(&mut lib_cmd, config);
    lib_cmd
        .arg("-c")
        .arg("-I")
        .arg(&rt_dir)
        .arg(c_source)
        .arg("-o")
        .arg(&lib_obj);
    run_tool(&mut lib_cmd, &format!("C11 compiler '{}'", config.compiler))?;

    let mut rt_cmd = Command::new(&config.compiler);
    rt_cmd.args(&config.flags);
    push_pthread_flag(&mut rt_cmd, config);
    rt_cmd
        .arg("-c")
        .arg("-I")
        .arg(&rt_dir)
        .arg(&rt_c)
        .arg("-o")
        .arg(&rt_obj);
    run_tool(&mut rt_cmd, &format!("C11 compiler '{}'", config.compiler))?;

    match fs::remove_file(output_lib) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(format!(
                "failed to remove existing static library {}: {e}",
                output_lib.display()
            ));
        }
    }
    let ar_bin = std::env::var("AR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "ar".to_string());
    let mut ar_cmd = Command::new(&ar_bin);
    ar_cmd.arg("rcs").arg(output_lib).arg(&lib_obj).arg(&rt_obj);
    run_tool(&mut ar_cmd, &format!("archiver '{ar_bin}'"))
}

/// Compiles an external C11 host `host_c` against an exported public header in `include_dir`
/// and a standalone static library `static_lib`, linking into `output_exe`.
pub fn compile_c11_host_with_lib(
    host_c: &Path,
    include_dir: &Path,
    static_lib: &Path,
    output_exe: &Path,
    config: &CcConfig,
) -> Result<(), String> {
    ensure_parent_dir(output_exe)?;
    let mut cmd = Command::new(&config.compiler);
    cmd.args(&config.flags);
    push_pthread_flag(&mut cmd, config);
    cmd.arg("-I")
        .arg(include_dir)
        .arg(host_c)
        .arg(static_lib)
        .arg("-o")
        .arg(output_exe);
    run_tool(
        &mut cmd,
        &format!("C11 host compiler '{}'", config.compiler),
    )
}

/// Compiles `c_source` together with the hosted Perceus C11 runtime into a `wasm32` module at `output_wasm`.
pub fn compile_c11_wasm(
    c_source: &Path,
    output_wasm: &Path,
    config: &CcConfig,
) -> Result<(), String> {
    ensure_parent_dir(output_wasm)?;
    let (_rt_guard, rt_dir, rt_c) = resolve_runtime_dir_for_source(c_source)?;
    let compiler = if config.compiler == "cc" {
        "clang"
    } else {
        &config.compiler
    };

    let mut cmd = Command::new(compiler);
    cmd.args([
        "--target=wasm32",
        "-std=c11",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-nostdlib",
        "-Wl,--no-entry",
        "-Wl,--export-all",
    ]);
    for flag in &config.flags {
        if flag.starts_with("-O") {
            cmd.arg(flag);
        }
    }
    cmd.arg("-I")
        .arg(&rt_dir)
        .arg(c_source)
        .arg(&rt_c)
        .arg("-o")
        .arg(output_wasm);

    let output = cmd.output().map_err(|err| {
        format!(
            "failed to invoke Wasm32 C11 compiler '{compiler}' (ensure a Wasm32 toolchain, linker, and sysroot are installed): {err}"
        )
    })?;
    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "Wasm32 C11 compilation with '{compiler}' failed (status {}; ensure a Wasm32 toolchain, linker such as wasm-ld/lld, and sysroot/libc headers are available):\nstdout:\n{stdout}\nstderr:\n{stderr}",
            output.status
        ));
    }
    Ok(())
}
