#!/usr/bin/env bash
set -euo pipefail

root_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root_dir"

python3 - <<'PY'
import os
import re
import subprocess
import sys
import tomllib
from collections import defaultdict

root = os.getcwd()
violations = []


def report(check, message):
    violations.append((check, message))


def tracked_files():
    out = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"]
    )
    return sorted(
        {p for p in out.decode("utf-8", "surrogateescape").split("\0") if p}
    )


files = tracked_files()
rs_files = [p for p in files if p.endswith(".rs")]


def read_text(path):
    with open(path, "r", encoding="utf-8", errors="replace") as fh:
        return fh.read()


for path in rs_files:
    count = len(read_text(path).splitlines())
    if count > 800:
        report("line limit", f"{path}: {count} lines (max 800)")


raw_prefix = re.compile(r"(?:b|c)?r(#*)\"")
sensitive_type = re.compile(r"\b(?:UiCommand|BackendEvent|AuthPrompt)\b")
sensitive_ident = re.compile(
    r"\b(?:ui_command|backend_event|auth_prompt|command|commands|cmd|event|events|prompt|auth)\b"
)
debug_fmt = re.compile(r"\{(?:#)?\?\}")
log_macro = re.compile(
    r"\b(?:tracing::|log::)?(?:trace|debug|info|warn|error)!\s*[\(\{]"
)


def scan_comments(path):
    text = read_text(path)
    in_block = False
    in_raw = None
    in_string = False
    offenders = {}
    for lineno, line in enumerate(text.splitlines(), 1):
        i = 0
        n = len(line)
        in_string_escape = False
        while i < n:
            if in_raw is not None:
                if line.startswith(in_raw, i):
                    i += len(in_raw)
                    in_raw = None
                else:
                    i += 1
                continue
            if in_block:
                end = line.find("*/", i)
                if end == -1:
                    i = n
                    break
                in_block = False
                i = end + 2
                continue
            ch = line[i]
            if in_string:
                if in_string_escape:
                    in_string_escape = False
                elif ch == "\\":
                    in_string_escape = True
                elif ch == '"':
                    in_string = False
                i += 1
                continue
            if ch == '"':
                in_string = True
                i += 1
                continue
            if ch == "'" and i + 2 < n:
                end = i + 1
                escaped = False
                char_end = None
                while end < min(n, i + 12):
                    c = line[end]
                    if escaped:
                        escaped = False
                    elif c == "\\":
                        escaped = True
                    elif c == "'":
                        char_end = end
                        break
                    elif c.isspace():
                        break
                    end += 1
                if char_end is not None:
                    i = char_end + 1
                    continue
            if ch == "/" and i + 1 < n:
                nxt = line[i + 1]
                if nxt == "/":
                    offenders.setdefault(lineno, line.strip())
                    break
                if nxt == "*":
                    offenders.setdefault(lineno, line.strip())
                    in_block = True
                    i += 2
                    continue
            if ch == "r" or ch == "b" or ch == "c":
                prev_ok = i == 0 or not (line[i - 1].isalnum() or line[i - 1] == "_")
                if prev_ok:
                    m = raw_prefix.match(line, i)
                    if m:
                        closing = '"' + m.group(1)
                        start = m.end()
                        end = line.find(closing, start)
                        if end == -1:
                            in_raw = closing
                        else:
                            i = end + len(closing)
                            continue
            i += 1
        if in_string and not in_string_escape:
            in_string = False
    for lineno, text_line in sorted(offenders.items()):
        report("no comments", f"{path}:{lineno}: {text_line[:120]}")


for path in rs_files:
    scan_comments(path)

dir_counts = defaultdict(int)
for path in rs_files:
    dir_counts[os.path.dirname(path) or "."] += 1
for directory, count in sorted(dir_counts.items()):
    if count > 40:
        report("folder file count", f"{directory}: {count} .rs files (max 40)")


def dependency_tables(doc):
    sections = ("dependencies", "dev-dependencies", "build-dependencies")
    for section in sections:
        table = doc.get(section)
        if isinstance(table, dict):
            yield section, table
    targets = doc.get("target")
    if isinstance(targets, dict):
        for target_name, target in targets.items():
            if not isinstance(target, dict):
                continue
            for section in sections:
                table = target.get(section)
                if isinstance(table, dict):
                    yield f"target.{target_name}.{section}", table


def check_manifest(path, forbidden_names, forbidden_paths, label):
    with open(path, "rb") as fh:
        doc = tomllib.load(fh)
    crate_dir = os.path.dirname(path)
    for section, table in dependency_tables(doc):
        for key, value in table.items():
            names = [key]
            dep_path = None
            if isinstance(value, dict):
                if isinstance(value.get("package"), str):
                    names.append(value["package"])
                if isinstance(value.get("path"), str):
                    dep_path = os.path.realpath(os.path.join(crate_dir, value["path"]))
            for name in names:
                if name in forbidden_names or name.startswith("rune-") or name == "rune":
                    report("crate dependencies", f"{path}: {section} depends on forbidden crate '{name}'")
            if dep_path is not None:
                for forbidden_path in forbidden_paths:
                    if dep_path == os.path.realpath(forbidden_path):
                        report(
                            "crate dependencies",
                            f"{path}: {section}.{key} depends on forbidden path {forbidden_path}",
                        )


root_pkg = root
backend_dir = os.path.join(root, "crates", "backend")
domain_dir = os.path.join(root, "crates", "domain")
check_manifest(
    os.path.join(backend_dir, "Cargo.toml"),
    {"rune", "rune-kit", "rune-notify", "whatsapp-rune"},
    [root_pkg],
    "backend",
)
check_manifest(
    os.path.join(domain_dir, "Cargo.toml"),
    {"rune", "rune-kit", "rune-notify", "whatsapp-rune", "whatsapp-rune-backend"},
    [root_pkg, backend_dir],
    "domain",
)

test_attr = re.compile(
    r"#\[\s*(?:test|(?:tokio|async_std)::test|cfg\s*\(\s*test\s*\))\s*\]"
)
for path in rs_files:
    if path.startswith("crates/backend/"):
        continue
    text = read_text(path)
    for lineno, line in enumerate(text.splitlines(), 1):
        if test_attr.search(line):
            report("tests location", f"{path}:{lineno}: test attribute outside crates/backend")


def find_matching(text, start, open_ch, close_ch):
    depth = 0
    i = start
    n = len(text)
    in_string = False
    in_char = False
    in_raw = None
    escaped = False
    while i < n:
        if in_raw is not None:
            if text.startswith(in_raw, i):
                i += len(in_raw)
                in_raw = None
            else:
                i += 1
            continue
        if in_string:
            if escaped:
                escaped = False
            elif text[i] == "\\":
                escaped = True
            elif text[i] == '"':
                in_string = False
            i += 1
            continue
        if in_char:
            if escaped:
                escaped = False
            elif text[i] == "\\":
                escaped = True
            elif text[i] == "'":
                in_char = False
            i += 1
            continue
        ch = text[i]
        if ch == '"':
            in_string = True
        elif ch == "'" and i + 2 < n and text[i + 2] == "'":
            in_char = True
        elif ch in ("r", "b", "c"):
            prev_ok = i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")
            if prev_ok:
                m = raw_prefix.match(text, i)
                if m:
                    closing = '"' + m.group(1)
                    end = text.find(closing, m.end())
                    if end == -1:
                        in_raw = closing
                    else:
                        i = end + len(closing)
                        continue
        elif ch == open_ch:
            depth += 1
        elif ch == close_ch:
            depth -= 1
            if depth == 0:
                return i
        i += 1
    return -1


for path in rs_files:
    text = read_text(path)
    for m in log_macro.finditer(text):
        start = m.end() - 1
        open_ch = m.group(0)[-1]
        close_ch = ")" if open_ch == "(" else "}"
        end = find_matching(text, start, open_ch, close_ch)
        if end == -1:
            continue
        call = text[m.start() : end + 1]
        lineno = text.count("\n", 0, m.start()) + 1
        has_debug = bool(debug_fmt.search(call))
        shorthand = re.findall(r"(?<![A-Za-z0-9_])\?([A-Za-z_][A-Za-z0-9_]*)(?!\.)", call)
        sensitive_shorthand = any(
            name in {
                "ui_command",
                "backend_event",
                "auth_prompt",
                "command",
                "commands",
                "cmd",
                "event",
                "events",
                "prompt",
                "auth",
            }
            for name in shorthand
        )
        if (has_debug and (sensitive_type.search(call) or sensitive_ident.search(call))) or sensitive_shorthand:
            report(
                "sensitive debug logging",
                f"{path}:{lineno}: logging macro formats a command/event/prompt with Debug",
            )

if violations:
    for check, message in violations:
        print(f"guardrails: [{check}] {message}", file=sys.stderr)
    print(f"guardrails: {len(violations)} violation(s)", file=sys.stderr)
    sys.exit(1)
print("guardrails: all checks passed")
PY
