#!/usr/bin/env python3
"""usage: qemu_test.py. Boots examples/baremetal_qemu_arm64 in QEMU and waits for what it writes to its UART."""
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
p = subprocess.Popen([QEMU, "-M", "virt", "-cpu", "cortex-a57", "-nographic", "-kernel", OUT / "kernel.elf"],
                     stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True)
threading.Timer(30, p.kill).start()  # the kernel halts and QEMU goes on
line = p.stdout.readline().strip()
p.kill()
sys.exit(print("qemu: the kernel booted") if line == "FARO ARM64 OK" else f"qemu: the kernel wrote {line!r}")
