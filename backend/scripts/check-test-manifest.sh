#!/usr/bin/env bash
# Fail when a test that used to pass no longer passes by name. (#119)
#
# A deleted, renamed or #[ignore]d test does not fail `cargo test`: the suite just
# reports a smaller green result. A floor on the pass count misses the common case,
# a deletion made alongside an equal number of additions. So this compares the NAMES
# that passed against a committed list, tests/manifest/<binary>.txt, and fails on any
# difference in either direction:
#   - a listed test that did not report `... ok` (deleted, renamed, ignored, filtered)
#   - a passing test that is not listed yet (so the list never goes stale)
# Removing a test on purpose is then a visible one-line deletion in the PR diff.
#
# Usage, from backend/:
#   cargo test --test integration_api -- --color never | tee api.log
#   scripts/check-test-manifest.sh integration_api api.log            # check
#   scripts/check-test-manifest.sh integration_api api.log --update   # rewrite the list
#
# MANIFEST_DIR overrides the list directory (used by the script's own tests).
set -euo pipefail

usage() { echo "usage: $0 <test-binary> <libtest-log> [--update]" >&2; exit 2; }
[ $# -ge 2 ] && [ $# -le 3 ] || usage
binary="$1"
log="$2"
mode="${3:-check}"
case "$mode" in check | --update) ;; *) usage ;; esac

manifest_dir="${MANIFEST_DIR:-$(cd "$(dirname "$0")/.." && pwd)/tests/manifest}"
manifest="$manifest_dir/$binary.txt"

[ -f "$log" ] || { echo "::error::no test log at $log"; exit 1; }
# A log without libtest's summary line means the run never finished (crash, wrong
# file, build failure). Comparing names from it would only report noise.
if ! grep -Eq '^test result: ' "$log"; then
  echo "::error::$log has no 'test result:' line, so the $binary run did not complete"
  exit 1
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# libtest's pretty format: `test <name> ... ok`, or `test <name> - should panic ... ok`.
{ grep -E '^test [^ ]+ (- should panic )?\.\.\. ok$' "$log" || true; } \
  | awk '{print $2}' | LC_ALL=C sort -u > "$tmp/passed"
passed_count="$(wc -l < "$tmp/passed" | tr -d ' ')"

if [ "$mode" = "--update" ]; then
  mkdir -p "$manifest_dir"
  {
    echo "# Tests in the $binary binary that must pass by name. CI fails on any"
    echo "# difference (scripts/check-test-manifest.sh, #119). Regenerate after a run with:"
    echo "#   scripts/check-test-manifest.sh $binary <log> --update"
    cat "$tmp/passed"
  } > "$manifest"
  echo "$binary: wrote $passed_count test names to $manifest"
  exit 0
fi

[ -f "$manifest" ] || {
  echo "::error::no test manifest at $manifest; create it with: scripts/check-test-manifest.sh $binary <log> --update"
  exit 1
}
{ grep -Ev '^[[:space:]]*(#|$)' "$manifest" || true; } | LC_ALL=C sort -u > "$tmp/expected"
expected_count="$(wc -l < "$tmp/expected" | tr -d ' ')"

LC_ALL=C comm -23 "$tmp/expected" "$tmp/passed" > "$tmp/missing"
LC_ALL=C comm -13 "$tmp/expected" "$tmp/passed" > "$tmp/new"

echo "$binary: $passed_count passed, $expected_count listed in $(basename "$manifest")"
status=0
while IFS= read -r t; do
  echo "::error::listed test did not pass (deleted, renamed or ignored?): $t"
  status=1
done < "$tmp/missing"
while IFS= read -r t; do
  echo "::error::passing test is not in the manifest: $t"
  status=1
done < "$tmp/new"

if [ "$status" -ne 0 ]; then
  echo "If this change is intended, run the suite, then:"
  echo "  scripts/check-test-manifest.sh $binary <log> --update"
  echo "and commit the manifest diff so the removal shows up in review."
fi
exit "$status"
