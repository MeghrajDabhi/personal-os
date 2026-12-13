#!/bin/sh
# End-to-end proof of the NOVA Creation Engine:
#
#   inspect -> plan -> build -> unit tests -> headless execution -> stage ->
#   approve -> activate -> verify -> second generation -> rollback -> verify
#
# Everything happens under ./nova-artifacts/root, never in $HOME and never with
# root privileges. The run leaves its logs, frames and state behind for upload.

set -eu

repo=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo"

root="$repo/nova-artifacts/root"
rm -rf "$repo/nova-artifacts"
mkdir -p "$root"

shell="$repo/target/debug/nova-shell"
create="$repo/target/debug/nova-create"
id="floating-taskbar"
ext="$root/var/lib/nova/extensions/$id"

step() { printf '\n=== %s ===\n' "$*"; }

test -x "$shell" || { echo "missing $shell (run cargo build first)"; exit 1; }
test -x "$create" || { echo "missing $create (run cargo build first)"; exit 1; }

step "inspect existing interfaces"
"$create" inspect --repo "$repo" > "$repo/nova-artifacts/inspect.json"
python3 - "$repo/nova-artifacts/inspect.json" <<'PY'
import json, sys
report = json.load(open(sys.argv[1]))
assert report["abi"] == 1, report
ids = [e["manifest"]["id"] for e in report["extensions"]]
assert "floating-taskbar" in ids, ids
print("inspect: abi=1 extensions=%s" % ids)
PY

step "plan"
"$create" plan --repo "$repo" --id "$id" --request "create a premium animated floating taskbar" \
  > "$repo/nova-artifacts/plan.json"
python3 - "$repo/nova-artifacts/plan.json" <<'PY'
import json, sys
plan = json.load(open(sys.argv[1]))
assert len(plan["steps"]) >= 8, plan
assert plan["permissions"]["launch"] is True, plan
print("plan: %d steps, entry=%s" % (len(plan["steps"]), plan["entry"]))
PY

step "apply generation 1"
"$create" apply --repo "$repo" --root "$root" --id "$id" \
  --request "create a premium animated floating taskbar" \
  --shell "$shell" --yes > "$repo/nova-artifacts/apply-1.json"
python3 - "$repo/nova-artifacts/apply-1.json" <<'PY'
import json, sys
report = json.load(open(sys.argv[1]))
assert report["activated"] is True, report
assert report["smoke_passed"] is True, report
assert report["tests_passed"] is True, report
print("apply 1: %s (%s)" % (report["generation"], report["binary_sha256"][:16]))
PY

test -L "$ext/current" || { echo "current symlink was not created"; exit 1; }
first=$(readlink "$ext/current")
echo "active generation: $first"

step "run the activated extension headlessly"
"$shell" headless \
  --extension "$ext/current/bin/$id" \
  --frames 480 \
  --events tests/nova/events.json \
  --permissions "$ext/current/permissions.json" \
  --out "$repo/nova-artifacts/frames" \
  --summary "$repo/nova-artifacts/summary-1.json" \
  --snapshot-every 40
python3 tests/nova/assert_headless.py "$repo/nova-artifacts/summary-1.json"

step "apply generation 2"
"$create" apply --repo "$repo" --root "$root" --id "$id" \
  --request "second generation to prove rollback" \
  --shell "$shell" --yes > "$repo/nova-artifacts/apply-2.json"
second=$(readlink "$ext/current")
[ "$second" != "$first" ] || { echo "second apply did not create a new generation"; exit 1; }
echo "second generation: $second"

step "rollback to generation 1"
"$create" rollback --root "$root" --id "$id"
now=$(readlink "$ext/current")
[ "$now" = "$first" ] || { echo "rollback left $now instead of $first"; exit 1; }
python3 tests/nova/assert_rollback.py "$ext/state.json" "$first"

step "run the rolled-back generation again"
"$shell" headless \
  --extension "$ext/current/bin/$id" \
  --frames 120 \
  --events tests/nova/events.json \
  --permissions "$ext/current/permissions.json" \
  --summary "$repo/nova-artifacts/summary-rollback.json" >/dev/null
test -s "$repo/nova-artifacts/summary-rollback.json"

step "list"
"$create" list --root "$root" | tee "$repo/nova-artifacts/list.txt"

cp "$ext/state.json" "$repo/nova-artifacts/state.json"
cp "$root"/var/log/nova/create/*.log "$repo/nova-artifacts/" 2>/dev/null || true

step "result"
echo "ALL NOVA CREATION ENGINE CHECKS PASSED"
echo "first=$first"
echo "second=$second"
echo "active=$(readlink "$ext/current")"