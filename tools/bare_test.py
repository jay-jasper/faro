#!/usr/bin/env python3
"""usage: bare_test.py <faroc>. Programs of `emit-c --freestanding --heap`, linked with a few lines of C that take the
place of a board: tools/qemu_test.py boots real ones."""
import os
import shlex
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FAROC = str(Path(sys.argv[1]).resolve())
OUT = ROOT / "build" / "bare"
OUT.mkdir(parents=True, exist_ok=True)
os.chdir(ROOT)
CC = shlex.split(os.environ.get("CC", "cc"))
STRICT = ["-std=c11", "-Wall", "-Wextra", "-Werror"]
BARE = [*STRICT, "-Wpedantic", "-O2", "-ffreestanding", "-fno-stack-protector", "-Iruntime/bare", "-Iruntime"]

PROGRAM = """
static mut TICKS: u64 = 0

extern "C" {
    fn host_put(b: u8);
    fn host_stop();
}

fn put(s: str) uses [Ffi] {
    for i in 0..s.len() {
        unsafe { host_put(s.byte_at(i)) }
    }
}

struct Task {
    name: String,
    left: i64,
}

@panic_handler
fn on_panic(info: PanicInfo) uses [Ffi] {
    put("panic: ")
    put(info.message)
    put("\\n")
    unsafe { host_stop() }
}

@export("words")
pub fn words() uses [Alloc, Ffi] {
    let mut sizes: Map<String, i64> = Map.new()
    let mut tasks: Vec<Task> = Vec.new()
    for i in 0..20 {
        tasks.push(Task(name: f"task {i}", left: i * i))
        let _ = sizes.insert(f"k{i}", i)
    }
    let add = |a: i64, b: i64| -> i64 { return a + b }
    let mut sum: i64 = 0
    for t in tasks {
        sum = add(sum, t.left)
    }
    let seven = match sizes.get("k7") {
        Some(n) => n,
        None => -1,
    }
    put(f"{tasks[3].name} {sum} {seven} {0.1 + 0.2} {-12.5e300} {f32.from_f64(0.1)}\\n")
}

@export("churn")
pub fn churn(rounds: i64) -> i64 uses [Alloc] {
    let mut n: usize = 0
    for i in 0..rounds {
        let mut lines: Vec<String> = Vec.new()
        for j in 0..100 {
            lines.push(f"line {j} of round {i}")
        }
        n = lines.len()
    }
    return i64.from_usize(n)
}

@interrupt
fn tick() uses [Alloc, Hardware] {
    let text = f"tick {Hardware.atomic_load_u64(Hardware.addr_of(TICKS))}"
    if text.starts_with("tick ") {
        let _ = Hardware.atomic_fetch_add_u64(Hardware.addr_of(TICKS), 1)
    }
}

@export("ticks")
pub fn ticks() -> u64 uses [RawMem] {
    return unsafe { TICKS }
}

@export("fill")
pub fn fill() -> i64 uses [Alloc] {
    let mut kept: Vec<String> = Vec.new()
    while true {
        kept.push(f"kept text {kept.len()}")
    }
    return 0
}

@test
fn tests_are_left_out() uses [Alloc] {
    println("not here")
}
"""

HANDLER = "@panic_handler\nfn stop() uses [Hardware] { while true { Hardware.pause() } }\n"
REFUSED = [
    ("pub fn f() { }\n", "--heap=64K", "@panic_handler"),
    (HANDLER + '@export("f")\npub fn f() uses [Alloc, Io] { println("x") }\n', "--heap=64K", "`f` uses Io, which needs an operating system"),
    (HANDLER + '@export("f")\npub fn f(s: String) { }\n', "--heap=64K", "`f` has a C name, so it can only take"),
    (HANDLER + '@interrupt\nfn f() uses [Io] { println("x") }\n', "--heap=64K", "`f` uses Io, which needs an operating system"),
    (HANDLER + 'fn f(name: str) uses [Hardware] { unsafe { Hardware.asm(name) } }\n', "--heap=64K", "its text must be a literal"),
    (HANDLER + 'fn f() -> u64 uses [Hardware] { return Hardware.read_reg("mie") }\n', "--heap=64K", "E_UNSAFE_REQUIRED"),
    (HANDLER, "--heap=12", "from 1024 on"),
    (HANDLER, "--heap=64Q", "from 1024 on"),
]


def run(*args):
    return subprocess.run([str(a) for a in args], capture_output=True, text=True, timeout=100)


def need(*args):
    p = run(*args)
    if p.returncode != 0:
        sys.exit(f"{' '.join(map(str, args))}\n{p.stdout}{p.stderr}")
    return p.stdout


# The names of libc.c get another start, so that the library here stays.
names = """errno memcmp memchr strlen calloc strtod strtof snprintf fprintf fwrite fflush atexit getenv time clock strtoull fopen
    fread fgetc ferror clearerr fclose""".split()
need(*CC, *BARE, *(f"-D{n}=bare_{n}" for n in names), "-c", "runtime/bare/libc.c", "-o", OUT / "numbers.o")
need(*CC, *STRICT, "-O2", "-DNUMBERS", "tools/bare_test.c", OUT / "numbers.o", "-lm", "-o", OUT / "numbers")
numbers = run(OUT / "numbers")
bad = numbers.returncode != 0
print(numbers.stdout.strip())

(OUT / "program.faro").write_text(PROGRAM)
need(FAROC, "emit-c", "--freestanding", "--heap=64K", "-o", OUT / "program.c", OUT / "program.faro")
# Signals stand for interrupts, and threads for processors.
for cores in ([], ["-DFARO_BARE_CORES=2"]):
    need(*CC, *BARE, *cores, "-c", OUT / "program.c", "-o", OUT / "program.o")
    need(*CC, *BARE, *cores, "-DFARO_BARE_OWN", "-c", "runtime/bare/faro_bare.c", "-o", OUT / "runtime.o")
    need(*CC, *STRICT, *cores, "-O2", "-ffreestanding", "tools/bare_test.c", OUT / "program.o", OUT / "runtime.o", "-pthread", "-o", OUT / "program")
    got = run(OUT / "program").stdout
    want = "task 3 2470 7 0.30000000000000004 -1.25e+301 0.1\nchurn ok\npanic: out of memory\n"
    if got != want:
        bad = True
        print(f"the program {' '.join(cores)} wrote {got!r}, not {want!r}")

for source, option, message in REFUSED:
    (OUT / "refused.faro").write_text(source)
    p = run(FAROC, "emit-c", "--freestanding", option, "-o", OUT / "refused.c", OUT / "refused.faro")
    if p.returncode == 0 or message not in p.stdout + p.stderr:
        bad = True
        print(f"{source!r} with {option} gave {p.stdout + p.stderr!r}, not {message!r}")
print("bare: " + ("FAILED" if bad else "ok"))
sys.exit(bad)
