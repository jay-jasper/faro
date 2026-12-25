#!/usr/bin/env python3
"""`--verify-elide` uses the answers that an earlier run kept, and does not ask Z3 again."""

import subprocess
import sys
import tempfile
from pathlib import Path

FAROC = Path(sys.argv[1]).resolve()
# No contract, so nothing but the checks is asked about; the loop needs an invariant that nobody wrote.
SRC = """pub fn sum(xs: Vec<i32>) -> i64 {
    let mut i: usize = 0
    let mut n: i64 = 0
    while i < xs.len() {
        n = n ^ i64.from_i32(xs[i])
        i = i + 1
    }
    return n
}
pub fn half(n: i64) -> i64 { return if n > 10 { n - 10 } else { 0 } }
fn main() { println((sum([1, 2]) + half(12)).to_string().as_str()) }
"""


def proved(cwd):
    r = subprocess.run([FAROC, "emit-c", "--verify-elide", "-o", "out.c", "main.faro"], cwd=cwd, capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    return Path(cwd, "out.c").read_text().count("elided: Z3 PROVED")


with tempfile.TemporaryDirectory() as work:
    Path(work, "main.faro").write_text(SRC)
    first = proved(work)
    assert first > 0 and proved(work) == first, first
    # With every answer turned round, `half` keeps its check: so these are the ones that count. Without
    # its guesses the loop is a new question, which Z3 gets.
    kept = list(Path(work, ".faro-cache/verify").iterdir())
    for f in kept:
        f.write_text(f.read_text().replace("1", "0"))
    again = proved(work)
    assert again < first, (first, again)
print(f"kept proofs: ok, {len(kept)} answers for {first} checks")
