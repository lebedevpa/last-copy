#!/bin/bash
# Run the core tests many times on file times that move in coarse steps, and count failures by test name.
#   series.sh RUNS JOBS STEP_NS [STEP_NS ...]     step 0 = the disk as it is; JOBS runs go side by side (that is the load)
# TMPDIR picks the disk the test folders are made on.
set -eu
# Always at the lowest priority and on four cores at most (LASTCOPY_SERIES_CPUS picks which), so the machine stays usable.
[ -n "${LASTCOPY_SERIES_NICE:-}" ] || LASTCOPY_SERIES_NICE=1 exec nice -n 19 taskset -c "${LASTCOPY_SERIES_CPUS:-0-3}" "$0" "$@"
here=$(cd "$(dirname "$0")" && pwd); root=$(cd "$here/../.." && pwd)
runs=${1:?runs}; jobs=${2:?jobs}; shift 2
so=$(mktemp -d)/coarse.so
cc -shared -fPIC -O2 -o "$so" "$here/coarse.c" -ldl
bins=$(cd "$root" && cargo test -p lastcopy-core --no-run --message-format=json 2>/dev/null | python3 -c '
import json, sys
for line in sys.stdin:
    try: m = json.loads(line)
    except ValueError: continue
    if m.get("executable") and m.get("profile", {}).get("test"): print(m["executable"])')
export so bins
one() {
  for b in $bins; do
    if [ "$1" = 0 ]; then "$b" 2>&1; else LD_PRELOAD="$so" LASTCOPY_TEST_STEP_NS="$1" "$b" 2>&1; fi
  done | grep -E "^test .* FAILED$|^test result: ok" || true
}
export -f one
for step in "$@"; do
  out=$(seq "$runs" | xargs -P "$jobs" -I{} bash -c "one $step")
  passed=$(echo "$out" | grep -c "^test result: ok" || true)
  bad=$(echo "$out" | grep FAILED | sort | uniq -c || true)
  echo "step $step ns: $runs runs of every test, $jobs side by side; test files that passed whole: $passed"
  echo "${bad:-  no failures}"
done
