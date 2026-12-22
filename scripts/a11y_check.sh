#!/usr/bin/env bash
set -euo pipefail

root_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root_dir"

binary="${A11Y_BINARY:-$root_dir/target/debug/whatsapp-rune}"
if [[ ! -x "$binary" ]]; then
    echo "a11y_check: missing $binary; build with cargo build --bin whatsapp-rune" >&2
    exit 2
fi

if [[ $# -gt 0 ]]; then
    scenes=("$@")
else
    mapfile -t scenes < <("$binary" --list-scenes)
fi

tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/a11y-check.XXXXXX")"
trap 'rm -rf "$tmp_dir"' EXIT

failures=0
for scene in "${scenes[@]}"; do
    tree="$tmp_dir/${scene//\//_}.json"
    if ! "$binary" --tree "$tree" --scene "$scene" --settle >/dev/null 2>"$tmp_dir/err.log"; then
        echo "a11y_check: scene $scene failed to render" >&2
        cat "$tmp_dir/err.log" >&2
        failures=$((failures + 1))
        continue
    fi
    if ! python3 - "$scene" "$tree" <<'PY'
import json
import sys

scene, path = sys.argv[1], sys.argv[2]
try:
    with open(path, "r", encoding="utf-8") as handle:
        tree = json.load(handle)
except Exception as error:
    print(f"a11y_check: {scene}: could not read tree: {error}", file=sys.stderr)
    sys.exit(1)

problems = []

def visit(node, trail, ancestor_name):
    role = node.get("role", "")
    name = (node.get("name") or "").strip()
    actions = node.get("actions") or []
    key = node.get("key")
    label = f"{trail}/{key or role}"
    if "click" in actions:
        if not name:
            if not (role == "password-input" and ancestor_name):
                problems.append(f"{label}: clickable {role or 'node'} has no accessible name")
        if "focus" not in actions:
            problems.append(f"{label}: clickable {role or 'node'} is not focusable")
    next_name = name or ancestor_name
    for child in node.get("children") or []:
        visit(child, label, next_name)

accessibility = tree.get("accessibility") or {}
visit(accessibility, scene, "")

if problems:
    for problem in problems:
        print(f"a11y_check: {problem}", file=sys.stderr)
    sys.exit(1)
PY
    then
        failures=$((failures + 1))
    fi
done

if [[ $failures -gt 0 ]]; then
    echo "a11y_check: $failures scene(s) failed" >&2
    exit 1
fi
echo "a11y_check: ${#scenes[@]} scene(s) passed"
