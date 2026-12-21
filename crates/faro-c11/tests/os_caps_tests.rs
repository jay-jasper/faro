use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use faro_c11::{compile_c11_exe, emit_c11, write_runtime_files, CcConfig, CodegenOptions};
use faro_check::{check_workspace_detailed, SourceFile};
use faro_mir::{lower_workspace, MirProgram};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let pid = std::process::id();
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("faro_c11_os_{label}_{pid}_{seq}"));
        fs::create_dir_all(&path).expect("create unique temp test dir");
        Self { path }
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn pedantic_cc() -> CcConfig {
    let mut cfg = CcConfig::default();
    cfg.flags.push("-Wpedantic".to_string());
    cfg
}

fn lower_faro(name: &str, src: &str) -> MirProgram {
    let checked = check_workspace_detailed(&[SourceFile {
        name: name.to_string(),
        content: src.to_string(),
    }]);
    assert!(
        checked.diagnostics.is_empty(),
        "unexpected check diagnostics for {name}: {:?}",
        checked.diagnostics
    );
    lower_workspace(&checked).expect("lower_workspace")
}

#[test]
fn native_c11_cli_uses_env_args_fs_string_builder_io_and_process_zero_leaks() {
    let dir = TempTestDir::new("e2e_cli");
    let input_path = dir.path.join("input.txt");
    let output_path = dir.path.join("output.txt");
    fs::write(&input_path, "hello faro world").expect("write input file");

    let src = r#"
pub fn main() uses [Alloc, Fs, Env, Process, Io] {
    let args = Env.args()
    assert(args.len() == 4)
    let in_path = args.at(1).as_str()
    let out_path = args.at(2).as_str()
    let dir_path = args.at(3).as_str()

    let content = match Fs.read_to_string(in_path) {
        Ok(s) => s,
        Err(_e) => {
            Io.eprint("failed to read input\n")
            Io.exit(10)
        },
    }

    let mut sb = StringBuilder.new()
    assert(sb.is_empty())
    sb.push_str("OUT:")
    sb.push_str(content.as_str())
    sb.push_byte(10)
    assert(!sb.is_empty())
    assert(sb.len() == 4 + content.len() + 1)
    let built = sb.finish()

    let write_ok = match Fs.write(out_path, built.as_str()) {
        Ok(_) => true,
        Err(_) => false,
    }
    assert(write_ok)
    assert(Fs.exists(out_path))
    assert(!Fs.is_dir(out_path))
    assert(Fs.exists(dir_path))
    assert(Fs.is_dir(dir_path))

    let missing_not_found = match Fs.read_to_string("nonexistent_file_xyz_faro_test") {
        Ok(_) => false,
        Err(err) => match err {
            IoErr.NotFound => true,
            _ => false,
        },
    }
    assert(missing_not_found)

    let proc_ok = match Process.exec("/bin/echo", ["hello_proc"]) {
        Ok(out) => out.code == 0 && out.stdout.as_str().trim().eq("hello_proc") && out.stderr.is_empty(),
        Err(_) => false,
    }
    assert(proc_ok)

    let proc_missing_ok = match Process.exec("/nonexistent_faro_binary_xyz", ["arg"]) {
        Ok(_) => false,
        Err(err) => match err {
            IoErr.NotFound => true,
            _ => false,
        },
    }
    assert(proc_missing_ok)

    let has_path = match Env.var("PATH") {
        Some(v) => !v.is_empty(),
        None => false,
    }
    assert(has_path)

    let missing_var = match Env.var("FARO_DEFINITELY_MISSING_ENV_VAR_XYZ_999") {
        Some(_) => false,
        None => true,
    }
    assert(missing_var)

    Io.print("DONE\n")
}
"#;

    let mir = lower_faro("os_cli.faro", src);
    let emitted = emit_c11(
        &mir,
        &CodegenOptions {
            emit_main: true,
            check_leaks: true,
            ..CodegenOptions::default()
        },
    )
    .expect("emit_c11");

    write_runtime_files(&dir.path).expect("write_runtime_files");
    let c_path = dir.path.join("os_cli.c");
    let exe_path = dir.path.join("os_cli_bin");
    fs::write(&c_path, &emitted.c_source).expect("write generated C");
    compile_c11_exe(&c_path, &exe_path, &pedantic_cc()).expect("compile_c11_exe");

    let run = Command::new(&exe_path)
        .arg(&input_path)
        .arg(&output_path)
        .arg(&dir.path)
        .output()
        .expect("run native CLI binary");

    assert!(
        run.status.success(),
        "binary failed with {:?}\nstdout: {}\nstderr: {}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "DONE\n");
    assert_eq!(
        fs::read_to_string(&output_path).expect("read output file"),
        "OUT:hello faro world\n"
    );
}

#[test]
fn native_c11_with_fake_fs_and_hosted_fallback_zero_leaks() {
    let dir = TempTestDir::new("fake_fallback");
    let real_path = dir.path.join("real.txt");
    fs::write(&real_path, "real_disk_data").expect("write real file");

    let src = format!(
        r#"
struct MemFs {{
    data: String,
}}

impl Fs for MemFs {{
    fn read_to_string(self, _path: str) -> String ! IoErr uses [Alloc] {{
        return self.data.as_str().to_string()
    }}
    fn write(self, _path: str, _content: str) -> () ! IoErr {{}}
    fn exists(self, _path: str) -> bool {{
        return true
    }}
    fn is_dir(self, _path: str) -> bool {{
        return false
    }}
}}

pub fn main() uses [Alloc, Fs, Io] {{
    let fake = MemFs(data: "from_fake".to_string())
    let mut f_val = "".to_string()
    with {{ Fs: fake }} {{
        f_val = match Fs.read_to_string("ignored") {{
            Ok(s) => s,
            Err(_) => "".to_string(),
        }}
    }}
    assert(f_val.as_str().eq("from_fake"))

    let r_val = match Fs.read_to_string("{}") {{
        Ok(s) => s,
        Err(_) => "".to_string(),
    }}
    assert(r_val.as_str().eq("real_disk_data"))
    Io.print("FALLBACK_OK\n")
}}
"#,
        real_path.display().to_string().replace('\\', "\\\\")
    );

    let mir = lower_faro("fake_fallback.faro", &src);
    let emitted = emit_c11(
        &mir,
        &CodegenOptions {
            emit_main: true,
            check_leaks: true,
            ..CodegenOptions::default()
        },
    )
    .expect("emit_c11");

    write_runtime_files(&dir.path).expect("write_runtime_files");
    let c_path = dir.path.join("fake_fallback.c");
    let exe_path = dir.path.join("fake_fallback_bin");
    fs::write(&c_path, &emitted.c_source).expect("write generated C");
    compile_c11_exe(&c_path, &exe_path, &pedantic_cc()).expect("compile_c11_exe");

    let run = Command::new(&exe_path).output().expect("run binary");
    assert!(
        run.status.success(),
        "binary failed with {:?}\nstderr: {}",
        run.status.code(),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "FALLBACK_OK\n");
}

#[test]
fn freestanding_rejects_os_caps_and_string_builder() {
    let cases = [
        (
            "fs",
            r#"
pub fn probe() -> bool uses [Fs] {
    return Fs.exists("/tmp")
}
"#,
        ),
        (
            "env",
            r#"
pub fn probe() -> usize uses [Alloc, Env] {
    let a = Env.args()
    return a.len()
}
"#,
        ),
        (
            "process",
            r#"
pub fn probe() -> i32 ! IoErr uses [Alloc, Process] {
    let out = Process.exec("/bin/echo", ["hi"])?
    return out.code
}
"#,
        ),
        (
            "io",
            r#"
pub fn probe() uses [Io] {
    Io.print("hi")
}
"#,
        ),
        (
            "sb",
            r#"
pub fn probe() -> usize uses [Alloc] {
    let sb = StringBuilder.new()
    return sb.len()
}
"#,
        ),
    ];

    for (label, src) in cases {
        let mir = lower_faro(&format!("fs_reject_{label}.faro"), src);
        let res = emit_c11(
            &mir,
            &CodegenOptions {
                freestanding: true,
                emit_main: false,
                emit_tests: false,
                ..CodegenOptions::default()
            },
        );
        assert!(
            res.is_err(),
            "expected freestanding mode to reject `{label}`, but emit_c11 succeeded"
        );
    }
}

#[test]
fn native_c11_large_fs_sb_drop_and_large_process_output_zero_leaks() {
    let dir = TempTestDir::new("large_io");
    let big_path = dir.path.join("big.txt");
    let big_content = "0123456789abcdef".repeat(1024); // 16 KiB > 4 KiB read buffer
    fs::write(&big_path, &big_content).expect("write big input");

    let src = r#"
pub fn main() uses [Alloc, Fs, Env, Process, Io] {
    let args = Env.args()
    let big_path = args.at(1).as_str()

    let read_big = match Fs.read_to_string(big_path) {
        Ok(s) => s,
        Err(_) => {
            Io.exit(11)
        },
    }
    assert(read_big.len() == 16384)

    // Test StringBuilder growth + dropping an unused StringBuilder without finish()
    let mut dropped_sb = StringBuilder.new()
    dropped_sb.push_str(read_big.as_str())
    assert(dropped_sb.len() == 16384)

    let mut sb = StringBuilder.new()
    let mut i: usize = 0
    while i < 16 {
        sb.push_str("0123456789abcdef")
        i = i + 1
    }
    let small = sb.finish()
    assert(small.len() == 256)

    // Large process stdout (> 64 KiB pipe buffer) + stderr
    let script = "i=0; while [ $i -lt 3000 ]; do printf '0123456789abcdef0123456789abcdef\\n'; i=$((i+1)); done; printf 'err_msg\\n' >&2"
    let proc_res = match Process.exec("/bin/sh", ["-c", script]) {
        Ok(out) => out.code == 0 && out.stdout.len() == 99000 && out.stderr.as_str().trim().eq("err_msg"),
        Err(_) => false,
    }
    assert(proc_res)
    Io.print("LARGE_OK\n")
}
"#;

    let mir = lower_faro("large_io.faro", src);
    let emitted = emit_c11(
        &mir,
        &CodegenOptions {
            emit_main: true,
            check_leaks: true,
            ..CodegenOptions::default()
        },
    )
    .expect("emit_c11");

    write_runtime_files(&dir.path).expect("write_runtime_files");
    let c_path = dir.path.join("large_io.c");
    let exe_path = dir.path.join("large_io_bin");
    fs::write(&c_path, &emitted.c_source).expect("write generated C");
    compile_c11_exe(&c_path, &exe_path, &pedantic_cc()).expect("compile_c11_exe");

    let run = Command::new(&exe_path)
        .arg(&big_path)
        .output()
        .expect("run large_io binary");

    assert!(
        run.status.success(),
        "binary failed with {:?}\nstdout: {}\nstderr: {}",
        run.status.code(),
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout), "LARGE_OK\n");
}
