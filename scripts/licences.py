#!/usr/bin/env python3
"""Licence audit for OpenLumen's dependencies (see docs/licences.md for the policy).

    python3 scripts/licences.py check   # exit 1 if a dependency breaks the policy
    python3 scripts/licences.py write   # regenerate docs/third-party-licences.md

Needs `cargo` on the PATH and a Cargo.lock (the crates are read with `cargo metadata --locked`).
The web UI is read from web/package-lock.json, so `npm install` is not required.
Standard library only.
"""

import collections
import json
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
OUT = ROOT / "docs" / "third-party-licences.md"

# Licences we accept in anything that is built into, or built for, the program.
ALLOWED = {
    "MIT", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unlicense", "0BSD",
    "BSL-1.0", "CC0-1.0", "Unicode-3.0", "Unicode-DFS-2016",
}
# Npm packages may also carry a font licence, but only for the bundled typeface.
ALLOWED_NPM = ALLOWED | {"OFL-1.1"}
# Named exceptions for code that IS shipped: package -> why. Each is written up in docs/licences.md.
SHIPPED_EXCEPTIONS = {
    "smartstring": "MPL-2.0+ (file-level copyleft), used unmodified, pulled in by `rhai` (the scripting language); "
                   "see docs/licences.md for what that asks of us",
}
# Named exceptions: package -> why. They apply to test-only crates, never to shipped code.
TEST_ONLY_EXCEPTIONS = {
    "openrgb": "GPL-2.0 client library, linked into the cross-check tests only; never shipped",
}


def licence_ok(expr, allowed):
    """True if an SPDX-style expression can be satisfied with allowed licences only."""
    tokens = re.findall(r"\(|\)|[A-Za-z0-9.+\-]+", expr.replace("/", " OR "))
    pos = 0

    def peek():
        return tokens[pos] if pos < len(tokens) else None

    def take():
        nonlocal pos
        pos += 1
        return tokens[pos - 1]

    def factor():
        if peek() == "(":
            take()
            value = disjunction()
            if peek() == ")":
                take()
            return value
        name = take()
        if peek() == "WITH":  # "Apache-2.0 WITH LLVM-exception": the exception only adds permissions
            take()
            take()
        return name in allowed

    def conjunction():
        value = factor()
        while peek() == "AND":
            take()
            value = factor() and value
        return value

    def disjunction():
        value = conjunction()
        while peek() == "OR":
            take()
            value = conjunction() or value
        return value

    return bool(tokens) and disjunction()


def rust_packages():
    raw = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--locked"],
        cwd=ROOT, check=True, capture_output=True, text=True,
    ).stdout
    meta = json.loads(raw)
    members = set(meta["workspace_members"])
    by_id = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}

    def reach(kinds, starts):
        seen, stack = set(), list(starts)
        while stack:
            for dep in nodes[stack.pop()]["deps"]:
                if dep["pkg"] not in seen and any(k["kind"] in kinds for k in dep["dep_kinds"]):
                    seen.add(dep["pkg"])
                    stack.append(dep["pkg"])
        return seen

    shipped = reach({None}, members)
    build = reach({None, "build"}, members) - shipped
    dev_roots = {
        dep["pkg"] for m in members for dep in nodes[m]["deps"]
        if any(k["kind"] == "dev" for k in dep["dep_kinds"])
    }
    test = (dev_roots | reach({None, "build"}, dev_roots)) - shipped - build
    groups = {"shipped": shipped - members, "build": build - members, "test": test - members}
    return {
        name: sorted(
            ((by_id[i]["name"], by_id[i]["version"], by_id[i]["license"] or "") for i in ids),
            key=lambda row: (row[0], row[1]),
        )
        for name, ids in groups.items()
    }


def npm_packages():
    lock = json.loads((ROOT / "web" / "package-lock.json").read_text())
    shipped, dev = [], 0
    for path, info in lock.get("packages", {}).items():
        if not path:
            continue
        if info.get("dev") or info.get("devOptional"):
            dev += 1
            continue
        name = path.split("node_modules/")[-1]
        shipped.append((name, info.get("version", "?"), info.get("license", "")))
    return sorted(shipped), dev


def check():
    crates = rust_packages()
    npm, _ = npm_packages()
    problems = []
    for group in ("shipped", "build"):
        for name, version, lic in crates[group]:
            if not licence_ok(lic, ALLOWED) and name not in SHIPPED_EXCEPTIONS:
                problems.append(f"{group} crate {name} {version}: licence {lic or '(none)'} is not allowed")
    for name, version, lic in crates["test"]:
        if not licence_ok(lic, ALLOWED) and name not in TEST_ONLY_EXCEPTIONS:
            problems.append(f"test-only crate {name} {version}: licence {lic or '(none)'} needs an exception")
    for name, version, lic in npm:
        if not licence_ok(lic, ALLOWED_NPM):
            problems.append(f"npm package {name} {version}: licence {lic or '(none)'} is not allowed")
    total = sum(len(v) for v in crates.values())
    if problems:
        print("Licence policy broken:")
        for p in problems:
            print("  -", p)
        return 1
    used = [n for n in TEST_ONLY_EXCEPTIONS if any(c[0] == n for c in crates["test"])]
    shipped_used = [n for n in SHIPPED_EXCEPTIONS if any(c[0] == n for g in ("shipped", "build") for c in crates[g])]
    print(f"OK: {total} Rust crates ({len(crates['shipped'])} shipped, {len(crates['build'])} build-time, "
          f"{len(crates['test'])} test-only) and {len(npm)} shipped npm packages follow the policy.")
    for name in shipped_used:
        print(f"    exception in use (shipped): {name} - {SHIPPED_EXCEPTIONS[name]}")
    for name in used:
        print(f"    exception in use: {name} - {TEST_ONLY_EXCEPTIONS[name]}")
    return 0


def table(rows):
    lines = ["| Package | Version | Licence |", "| --- | --- | --- |"]
    lines += [f"| `{n}` | {v} | {lic or '(none listed)'} |" for n, v, lic in rows]
    return "\n".join(lines)


def write():
    crates = rust_packages()
    npm, npm_dev = npm_packages()
    count = collections.Counter(lic for group in crates.values() for _, _, lic in group)
    out = [
        "# Third-party licences",
        "",
        "Generated by `python3 scripts/licences.py write`. Do not edit by hand. "
        "The policy these tables are checked against is in [licences.md](licences.md).",
        "",
        "Rust crates come from `Cargo.lock` through `cargo metadata`; the web UI from `web/package-lock.json`. "
        "\"Licence\" is the expression the package declares about itself.",
        "",
        "## Rust crates by licence",
        "",
        "| Licence | Crates |", "| --- | --- |",
    ]
    out += [f"| {lic or '(none listed)'} | {n} |" for lic, n in count.most_common()]
    out += [
        "",
        f"## Rust crates built into the program ({len(crates['shipped'])})",
        "",
        "Includes crates that only matter on some systems (for example Windows). "
        "Macro crates are listed here too, although they only run at build time.",
        "",
        table(crates["shipped"]),
        "",
        f"## Rust crates used only while building ({len(crates['build'])})",
        "",
        table(crates["build"]),
        "",
        f"## Rust crates used only by the tests ({len(crates['test'])})",
        "",
        "These are compiled into test programs on a developer's machine. They are not part of the "
        "daemon and are not distributed.",
        "",
        table(crates["test"]),
        "",
        f"## Web UI packages built into the page ({len(npm)})",
        "",
        table(npm),
        "",
        f"A further {npm_dev} npm packages are build tools only (Vite, Tailwind, TypeScript, Vitest and what they need). "
        "Nothing of them is in `web/dist`.",
        "",
        "The Barlow Semi Condensed typeface (`@fontsource/barlow-semi-condensed`, SIL Open Font License 1.1, "
        "copyright The Barlow Project Authors) is bundled with the UI as `.woff` and `.woff2` files. "
        "Ship its licence text with `web/dist` when you redistribute it.",
        "",
    ]
    OUT.write_text("\n".join(out))
    print(f"wrote {OUT.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    command = sys.argv[1] if len(sys.argv) == 2 else ""
    if command == "check":
        sys.exit(check())
    if command == "write":
        sys.exit(write())
    print(__doc__)
    sys.exit(2)
