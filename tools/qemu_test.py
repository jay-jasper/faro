#!/usr/bin/env python3
"""usage: qemu_test.py. Boots the kernels of examples/baremetal_qemu_arm64 in QEMU and waits for what they write to
their UART."""
import shutil
import subprocess
import sys
import threading
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEMO = ROOT / "examples" / "baremetal_qemu_arm64"
QEMU, CC = "qemu-system-aarch64", "aarch64-linux-gnu-gcc"
missing = [t for t in (QEMU, CC) if not shutil.which(t)]
if missing:
    sys.exit(print(f"qemu: no {' and no '.join(missing)}; not tested"))
OUT = ROOT / "build" / "qemu"
subprocess.run(["make", "-C", DEMO, f"BUILD_DIR={OUT}", f"CC={CC}"], check=True, stdout=subprocess.DEVNULL)
is_bad = False
for kernel, want in [("kernel", ["FARO ARM64 OK"]), ("heap", ["the: 3", "and: 2", "cat: 1", "half: 0.5, lines: 100", "panic: out of memory"])]:
    p = subprocess.Popen([QEMU, "-M", "virt", "-cpu", "cortex-a57", "-nographic", "-kernel", OUT / f"{kernel}.elf"],
                         stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True)
    timer = threading.Timer(30, p.kill)  # the kernel halts and QEMU goes on
    timer.start()
    got = [p.stdout.readline().strip() for _ in want]
    timer.cancel()
    p.kill()
    is_bad = is_bad or got != want
    print(f"qemu: {kernel} " + ("booted" if got == want else f"wrote {got!r}"))
sys.exit(is_bad)
