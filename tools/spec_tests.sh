#!/bin/sh
# usage: spec_tests.sh <faroc> <least>
# Runs the behaviour tests of the reference solutions in bench/phase0b, four at a time.
tmp=$(mktemp -d) || exit 1
trap 'rm -rf "$tmp"' EXIT
export tmp faroc="$1"
ls bench/phase0b/references/faro/*.faro | xargs -P 4 -n 1 sh -c '
  b=$(basename "$0" .faro)
  cat "$0" "bench/phase0b/tests/${b}_test.faro" > "$tmp/$b.faro"
  if "$faroc" test --rt runtime "$tmp/$b.faro" > "$tmp/$b.log" 2>&1 </dev/null; then : > "$tmp/$b.ok"
  else echo "$b:"; tail -3 "$tmp/$b.log"; fi'
n=$(ls "$tmp"/*.faro | wc -l) ok=$(ls "$tmp"/*.ok | wc -l)
echo "spec tests: $((ok)) of $((n)) reference solutions pass, at least $2 expected"
[ "$ok" -ge "$2" ]
