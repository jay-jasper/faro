#!/usr/bin/env python3
"""usage: qemu_test.py. Boots the kernels of examples/baremetal_qemu_* in QEMU and waits for what they write to their
UART."""
import shutil
import subprocess
import sys
import threading
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HEAP = ["the: 3", "and: 2", "cat: 1", "half: 0.5, lines: 100", "panic: out of memory"]
TIMER = ["100 interrupts during the work", "100 more while waiting", "the timer stopped"]
CORES = ["first: 1380000, second: 1380000"]
BOARDS = [
    ("arm64", "aarch64-linux-gnu-gcc", ["qemu-system-aarch64", "-cpu", "cortex-a57"], {"kernel": ["FARO ARM64 OK"], "heap": HEAP, "timer": TIMER, "cores": CORES}),
    ("riscv64", "riscv64-linux-gnu-gcc", ["qemu-system-riscv64", "-bios", "none"], {"heap": HEAP, "timer": TIMER, "cores": CORES}),
]


def boot(qemu, kernel, want):
    p = subprocess.Popen([*qemu, "-M", "virt", "-smp", "2", "-nographic", "-kernel", kernel], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, text=True)
    timer = threading.Timer(30, p.kill)  # the kernel halts and QEMU goes on
    timer.start()
    got = [p.stdout.readline().strip() for _ in want]
    timer.cancel()
    p.kill()
    print(f"qemu: {kernel.parent.name}/{kernel.name} " + ("booted" if got == want else f"wrote {got!r}"))
    return got == want


bad = 0
for board, cc, qemu, kernels in BOARDS:
    missing = [t for t in (qemu[0], cc) if not shutil.which(t)]
    if missing:
        print(f"qemu: no {' and no '.join(missing)}; {board} not tested")
        continue
    out = ROOT / "build" / "qemu" / board
    subprocess.run(["make", "-C", ROOT / f"examples/baremetal_qemu_{board}", f"BUILD_DIR={out}", f"CC={cc}"], check=True, stdout=subprocess.DEVNULL)
    bad += sum(not boot(qemu, out / f"{name}.elf", want) for name, want in kernels.items())
sys.exit(bad)
