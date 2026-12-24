#!/usr/bin/env python3
import json
import re
import subprocess
import sys
from pathlib import Path

LICENSE_FILE = re.compile(r"^(licen[sc]e|copying|copyright|notice|unlicense|third_party)", re.I)
BUNDLED = {"audiopus_sys": ["opus/COPYING"]}


def metadata():
    command = [
        "cargo", "metadata", "--format-version", "1", "--locked",
        "--filter-platform", "x86_64-unknown-linux-gnu",
    ]
    return json.loads(subprocess.check_output(command))


def shipped_packages(data):
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    members = set(data["workspace_members"])
    pending, seen = list(members), set(members)
    while pending:
        for dep in nodes[pending.pop()]["deps"]:
            if all(kind["kind"] is not None for kind in dep["dep_kinds"]):
                continue
            if dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                pending.append(dep["pkg"])
    return [p for p in data["packages"] if p["id"] in seen - members]


def license_files(package):
    folder = Path(package["manifest_path"]).parent
    folders = [folder]
    if (package["source"] or "").startswith("git+"):
        folders += [p for p in folder.parents if (p / "Cargo.lock").is_file()][:1]
    files = [
        entry
        for place in folders
        for entry in sorted(place.iterdir())
        if entry.is_file() and LICENSE_FILE.match(entry.name)
    ]
    files += [folder / name for name in BUNDLED.get(package["name"], [])]
    return [entry for entry in files if entry.is_file()]


def main():
    texts, missing = {}, []
    for package in sorted(shipped_packages(metadata()), key=lambda p: (p["name"], p["version"])):
        label = f"{package['name']} {package['version']} ({package['license'] or 'see text'})"
        files = license_files(package)
        if not files:
            missing.append(f"{label} {package['repository'] or ''}".rstrip())
        for entry in files:
            text = entry.read_text(encoding="utf-8", errors="replace").strip()
            texts.setdefault(text, []).append(label)
    print("WhatsApp Rune includes the following third-party software.\n")
    for text, labels in texts.items():
        print("=" * 80)
        print("\n".join(dict.fromkeys(labels)))
        print("-" * 80)
        print(text + "\n")
    if missing:
        print("=" * 80)
        print("These packages declare a license but ship no license file:\n")
        print("\n".join(missing))
    print(f"{len(missing)} packages without a license file", file=sys.stderr)


main()
