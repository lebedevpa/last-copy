#!/usr/bin/env python3
"""Writes THIRD-PARTY.md: every crate in Cargo.lock with its license, and whether each license fits GPL-3.0-only.
Run from the repository root: cargo metadata --format-version 1 --locked | python3 tools/third-party.py > THIRD-PARTY.md"""
import json, re, sys

# Licenses that may be combined into a GPL-3.0-only program. Apache-2.0 is compatible with GPL version 3 (not 2);
# MPL-2.0 is, by its section 3.3, unless a file says "Incompatible With Secondary Licenses".
FITS = {"MIT", "MIT-0", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause", "BSD-3-Clause", "0BSD", "ISC", "Zlib",
        "Unicode-3.0", "Unicode-DFS-2016", "Unlicense", "CC0-1.0", "MPL-2.0", "BSL-1.0", "LGPL-2.1-or-later", "LGPL-3.0-or-later",
        "GPL-3.0-only", "GPL-3.0-or-later"}

def fits(expr):
    """An SPDX expression fits when one side of every OR fits, and both sides of every AND do."""
    expr = expr.replace("/", " OR ")
    def term(t):
        t = t.strip().strip("()").strip()
        return t in FITS
    return any(all(term(a) for a in re.split(r"\s+AND\s+", alt)) for alt in re.split(r"\s+OR\s+", expr.replace("(", "").replace(")", "")))

d = json.load(sys.stdin)
own = set(d["workspace_members"])
rows, bad, kinds = [], [], {}
for p in sorted(d["packages"], key=lambda p: (p["name"], p["version"])):
    if p["id"] in own: continue
    lic = p.get("license") or ""
    ok = bool(lic) and fits(lic)
    if not ok: bad.append((p["name"], p["version"], lic or "no license field"))
    kinds[lic] = kinds.get(lic, 0) + 1
    rows.append("| %s | %s | %s |" % (p["name"], p["version"], lic or "?"))

print("# Third-party code\n")
print("Last Copy is GPL-3.0-only. It is built from the Rust crates below (everything in `Cargo.lock`, for all platforms; a Linux build uses a part of them)")
print("and links at run time to the system's WebKitGTK 4.1 (LGPL-2.1-or-later and BSD), GTK 3 (LGPL-2.1-or-later) and their libraries.\n")
print("Checked by `tools/third-party.py` from the license field each crate declares: %d crates, %s.\n" % (
    len(rows), "every one under a license that may be combined into a GPL-3.0-only program" if not bad else "%d NOT COMPATIBLE OR UNKNOWN, see below" % len(bad)))
print("Apache-2.0 is compatible with GPL version 3. MPL-2.0 is compatible through its section 3.3. Where a crate offers a choice (\"MIT OR Apache-2.0\"), one fitting choice is enough.\n")
if bad:
    print("## Not compatible or unknown\n")
    for b in bad: print("- %s %s: %s" % b)
    print()
print("## By license\n")
for k, v in sorted(kinds.items(), key=lambda x: -x[1]): print("- %s: %d" % (k or "?", v))
print("\n## All crates\n\n| crate | version | license |\n|---|---|---|")
print("\n".join(rows))
sys.exit(1 if bad else 0)
