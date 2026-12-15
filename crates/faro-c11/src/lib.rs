//! Hosted Perceus C11 runtime and C11 backend foundation for Faro.

pub mod builtins;
pub mod caps;
pub mod codegen;
pub mod mangle;
pub mod rc;
pub mod types;

pub use codegen::{emit_c11, CodegenOptions, CodegenOutput};

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// Embedded C11 header for the hosted Perceus runtime.
pub const FARO_RT_H: &str = include_str!("../runtime/faro_rt.h");

/// Embedded C11 implementation for the hosted Perceus runtime.
pub const FARO_RT_C: &str = include_str!("../runtime/faro_rt.c");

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

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn create_temp_rt_dir() -> Result<TempDirGuard, String> {
    let pid = std::process::id();
    let seq = TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("faro_c11_rt_{pid}_{seq}"));
    write_runtime_files(&dir)?;
    Ok(TempDirGuard(dir))
}

/// Compiles `c_source` together with the hosted Perceus C11 runtime into `output_exe`.
pub fn compile_c11_exe(
    c_source: &Path,
    output_exe: &Path,
    config: &CcConfig,
) -> Result<(), String> {
    if let Some(parent) = output_exe.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| {
                format!(
                    "failed to create output directory {}: {err}",
                    parent.display()
                )
            })?;
        }
    }

    let source_parent = c_source
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let local_h = source_parent.join("faro_rt.h");
    let local_c = source_parent.join("faro_rt.c");

    let _temp_guard;
    let (rt_dir, rt_c) = if local_h.is_file() && local_c.is_file() {
        (source_parent.to_path_buf(), local_c)
    } else {
        let guard = create_temp_rt_dir()?;
        let dir = guard.0.clone();
        let c_path = dir.join("faro_rt.c");
        _temp_guard = guard;
        (dir, c_path)
    };

    let output = Command::new(&config.compiler)
        .args(&config.flags)
        .arg("-I")
        .arg(&rt_dir)
        .arg(c_source)
        .arg(&rt_c)
        .arg("-o")
        .arg(output_exe)
        .output()
        .map_err(|err| format!("failed to invoke C compiler '{}': {err}", config.compiler))?;

    if !output.status.success() {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "C11 compilation failed with status {}:\nstdout:\n{}\nstderr:\n{}",
            output.status, stdout, stderr
        ));
    }

    Ok(())
}
