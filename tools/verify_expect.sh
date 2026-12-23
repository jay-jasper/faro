#!/bin/sh
# usage: verify_expect.sh <faroc> <file>
# Checks the verdict of `faroc verify` on every function of a file against the end of its name.
"$1" verify --no-cache "$2" | awk '
/^verify result/ { next }
/^verify / {
    want = "PROVED"
    if ($2 ~ /_bad$/) want = "FAILED"
    if ($2 ~ /_unknown$/) want = "SKIPPED"
    n++
    if ($4 != want) { print "expected " want ": " $0; wrong++ }
}
END { print n + 0 " verdicts, " wrong + 0 " wrong"; exit (wrong > 0 || n == 0) }'
