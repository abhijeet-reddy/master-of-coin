#!/usr/bin/env bash
# Tests for check-test-manifest.sh, run in CI before the suite. (#119)
# Each case feeds a synthetic libtest log against a 4-test manifest. The first three
# are the issue's own table: delete one (4 -> 3), delete one and add one (4 -> 4), and
# delete one and add two (4 -> 5). A pass-count floor only catches the first.
set -uo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
check="$here/check-test-manifest.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
export MANIFEST_DIR="$work/manifest"
mkdir -p "$MANIFEST_DIR"

printf '%s\n' '# comment lines and blanks are ignored' '' \
  'mod_a::test_one' 'mod_a::test_two' 'mod_b::test_sweep' 'mod_b::test_panics' \
  > "$MANIFEST_DIR/suite.txt"

# log <name:status>... writes a libtest pretty-format log to $work/run.log
log() {
  {
    echo ""
    echo "running $# tests"
    for entry in "$@"; do
      name="${entry%:*}"
      st="${entry##*:}"
      if [ "$name" = "mod_b::test_panics" ] && [ "$st" = ok ]; then
        echo "test $name - should panic ... ok"
      else
        echo "test $name ... $st"
      fi
    done
    echo ""
    echo "test result: ok. $# passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s"
  } > "$work/run.log"
}

fails=0
# expect <want-exit: pass|fail> <description> [text the output must contain]...
# Every case names its pass count too, so a parser that matches nothing can't make a
# "fail" case pass just because every listed test then looks missing.
expect() {
  want="$1" desc="$2"
  shift 2
  out="$(bash "$check" suite "$work/run.log" 2>&1)"
  rc=$?
  ok=1
  if [ "$want" = pass ] && [ $rc -ne 0 ]; then ok=0; fi
  if [ "$want" = fail ] && [ $rc -eq 0 ]; then ok=0; fi
  for needle in "$@"; do
    if ! grep -Fq -- "$needle" <<< "$out"; then ok=0; fi
  done
  if [ $ok -eq 1 ]; then
    echo "ok   - $desc"
  else
    echo "FAIL - $desc (exit $rc)"
    sed 's/^/       /' <<< "$out"
    fails=$((fails + 1))
  fi
}

all=(mod_a::test_one:ok mod_a::test_two:ok mod_b::test_sweep:ok mod_b::test_panics:ok)
gone="did not pass (deleted, renamed or ignored?): "

log "${all[@]}"
expect pass "all listed tests pass, including a '- should panic' line" "suite: 4 passed, 4 listed"

log mod_a::test_one:ok mod_a::test_two:ok mod_b::test_panics:ok
expect fail "4 -> 3: a deleted test is named" "suite: 3 passed" "${gone}mod_b::test_sweep"

log mod_a::test_one:ok mod_a::test_two:ok mod_b::test_panics:ok mod_c::test_new:ok
expect fail "4 -> 4: a deletion hidden by one addition is still named" \
  "suite: 4 passed" "${gone}mod_b::test_sweep"

log mod_a::test_one:ok mod_a::test_two:ok mod_b::test_panics:ok mod_c::test_new:ok mod_c::test_newer:ok
expect fail "4 -> 5: a deletion hidden by two additions is still named" \
  "suite: 5 passed" "${gone}mod_b::test_sweep"

log "${all[@]}" mod_c::test_new:ok
expect fail "a new passing test must be added to the manifest" \
  "suite: 5 passed" "not in the manifest: mod_c::test_new"

log mod_a::test_one:ok mod_a::test_two:ok mod_b::test_sweep:ignored mod_b::test_panics:ok
expect fail "an #[ignore]d test counts as missing" "suite: 3 passed" "${gone}mod_b::test_sweep"

log mod_a::test_one:ok mod_a::test_two:FAILED mod_b::test_sweep:ok mod_b::test_panics:ok
expect fail "a failed test counts as missing" "suite: 3 passed" "${gone}mod_a::test_two"

printf 'test mod_a::test_one ... ok\n' > "$work/run.log"
expect fail "a log without a 'test result:' line is refused" "did not complete"

log "${all[@]}" mod_c::test_new:ok
bash "$check" suite "$work/run.log" --update > /dev/null
expect pass "--update rewrites the manifest so the next check passes" "suite: 5 passed, 5 listed"

if [ $fails -ne 0 ]; then
  echo "$fails case(s) failed"
  exit 1
fi
echo "all cases passed"
