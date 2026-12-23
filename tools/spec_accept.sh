#!/bin/sh
# usage: spec_accept.sh <faroc> <least>
# Counts the files of the specification and its benchmarks that `faroc check` accepts, names the
# others with their first error, and fails when fewer than <least> pass.
ok=0 n=0
for f in spec/examples/valid/*.faro bench/phase0a/references/faro/*.faro bench/phase0b/references/faro/*.faro bench/audit_study/faro/*.faro; do
  n=$((n + 1))
  out=$("$1" check "$f" 2>&1 </dev/null)
  case "$out" in
    *'"ok":true'*) ok=$((ok + 1)) ;;
    *) echo "$f: $(echo "$out" | sed 's/,"errors".*//; s/.*"error":"//' | cut -c1-140)" ;;
  esac
done
echo "spec: $ok of $n files accepted, at least $2 expected"
[ "$ok" -ge "$2" ]
