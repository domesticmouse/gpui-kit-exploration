#!/usr/bin/env bash
set -euo pipefail

# Shared live-CLI verification script for all GPUI Kit circuit-capture prototypes.
# Runs `describe`, `check`, and an atomic `batch` (wiring TP4.1 -> PRE + adding an agent Review Pin)
# against whichever prototype GUI is currently running over AF_UNIX NDJSON IPC.
#
# Usage:
#   ./scripts/eval_cli_roundtrip.sh                # Requires a running prototype GUI (--gui-only)
#   ./scripts/eval_cli_roundtrip.sh --headless     # Run against a temporary copy on disk

MODE_FLAG="--gui-only"
FIXTURE="fixtures/envelope-follower-u1/envelope_follower_u1.circuit.yaml"
TMP_DIR=""

if [[ "${1:-}" == "--headless" ]]; then
  MODE_FLAG="--headless"
  TMP_DIR="$(mktemp -d)"
  trap 'rm -rf "$TMP_DIR"' EXIT
  cp fixtures/envelope-follower-u1/* "$TMP_DIR/"
  FIXTURE="$TMP_DIR/envelope_follower_u1.circuit.yaml"
fi

if [[ -x "target/debug/circuit-cli" ]]; then
  CLI=("target/debug/circuit-cli")
else
  CLI=(cargo run -q -p circuit-cli --)
fi

echo "==> 1. Running describe ($MODE_FLAG)"
DESC_JSON="$("${CLI[@]}" "$MODE_FLAG" --file "$FIXTURE" --output-format json describe)"
echo "$DESC_JSON" | python3 -c '
import json, sys
r = json.load(sys.stdin)
assert r["ok"], f"describe failed: {r}"
counts = r["data"]["circuit"]["counts"]
mode = r["meta"]["mode"]
rev = r["meta"]["revision"]
n_comp = counts["components"]
n_blk = counts["blocks"]
n_net = counts["nets"]
n_rp = counts["review_pins"]
print(f"    OK: mode={mode} rev={rev} components={n_comp} blocks={n_blk} nets={n_net} review_pins={n_rp}")
assert n_comp == 35, f"expected 35 components, got {counts}"
'

REV="$(echo "$DESC_JSON" | python3 -c 'import json, sys; print(json.load(sys.stdin)["meta"]["revision"])')"

echo "==> 2. Running check (before batch)"
CHECK_BEFORE="$("${CLI[@]}" "$MODE_FLAG" --file "$FIXTURE" --output-format json check)"
echo "$CHECK_BEFORE" | python3 -c '
import json, sys
r = json.load(sys.stdin)
assert r["ok"], f"check failed: {r}"
keys = [d["key"] for d in r["data"]["diagnostics"]]
errs = r["data"]["error_count"]
warns = r["data"]["warning_count"]
print(f"    OK: {errs} error(s), {warns} warning(s) -> {keys}")
assert "FLOATING_PIN:TP4:1" in keys, "expected seeded FLOATING_PIN:TP4:1 before batch"
'

echo "==> 3. Running atomic batch (expected_revision=$REV): connect TP4.1 -> PRE + add agent Review Pin"
BATCH_OPS='[
  {"op":"connect_pin","component":"TP4","pin":"1","net":"PRE"},
  {"op":"add_review_pin","target":{"kind":"pin","component":"TP4","pin":"1"},"owner":"agent","author":"agy","title":"Wired TP4.1 to PRE","body":"Connected bring-up test point TP4.1 to preamp output net PRE via live CLI batch."}
]'
BATCH_JSON="$("${CLI[@]}" "$MODE_FLAG" --file "$FIXTURE" --output-format json batch \
  --expected-revision "$REV" \
  --summary "AGY: Wire TP4.1 to PRE + add Review Pin" \
  --ops-json "$BATCH_OPS")"
echo "$BATCH_JSON" | python3 -c "
import json, sys
r = json.load(sys.stdin)
assert r['ok'], f'batch failed: {r}'
meta = r['meta']
expected = int($REV) + 1
assert meta['revision'] == expected, f'expected rev {expected}, got {meta}'
if meta['mode'] == 'ipc':
    assert meta['dirty'] is True, 'live IPC batch must mark document dirty'
    assert r['data']['saved'] is False, 'live IPC batch must not auto-save without --save'
applied = r['data']['applied']
saved = r['data']['saved']
new_rev = meta['revision']
dirty = meta['dirty']
print(f'    OK: applied={applied} new_rev={new_rev} dirty={dirty} saved={saved}')
"

echo "==> 4. Running check (after batch)"
CHECK_AFTER="$("${CLI[@]}" "$MODE_FLAG" --file "$FIXTURE" --output-format json check)"
echo "$CHECK_AFTER" | python3 -c '
import json, sys
r = json.load(sys.stdin)
assert r["ok"], f"check failed: {r}"
keys = [d["key"] for d in r["data"]["diagnostics"]]
errs = r["data"]["error_count"]
warns = r["data"]["warning_count"]
print(f"    OK: {errs} error(s), {warns} warning(s) -> {keys}")
assert "FLOATING_PIN:TP4:1" not in keys, "expected FLOATING_PIN:TP4:1 to be resolved after batch"
'

echo ""
echo "PASS: CLI round-trip verification succeeded."
if [[ "$MODE_FLAG" == "--gui-only" ]]; then
  echo "Manual check: Press Cmd+Z in the running prototype GUI and verify TP4.1 reverts to Floating and the agent Review Pin disappears in one undo step."
fi
