#!/usr/bin/env python3
"""Writes THIRD-PARTY-LICENSES: the license texts and notices of every crate that goes into the Linux program.

    python3 tools/licenses.py > THIRD-PARTY-LICENSES        # needs cargo, and the crates' sources (cargo fetch)
    python3 tools/licenses.py --check THIRD-PARTY-LICENSES  # the file is byte for byte what this script writes now

The texts are the files each crate ships, at any depth of its source (LICENSE*, COPYING*, NOTICE*, UNLICENSE*,
COPYRIGHT*): a crate may carry a notice for a part of itself in a folder of its own. Identical texts are printed
once, with the crates and files they belong to. A crate that ships no such file is listed with the license it
declares and its authors, and the standard text of that license is added (tools/license-texts, or the wording kept
in this script for licenses whose text names the holder)."""
import hashlib, json, os, re, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
TARGET = "x86_64-unknown-linux-gnu"
NAMES = re.compile(r"^(licen[sc]e|copying|notice|unlicense|copyright)", re.I)
TEXTS = os.path.join(HERE, "license-texts")

# Licenses whose text names the copyright holder: the standard wording.
TEMPLATES = {
"MIT": """MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.""",
"BSD-3-Clause": """Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions are met:

1. Redistributions of source code must retain the above copyright notice, this
   list of conditions and the following disclaimer.

2. Redistributions in binary form must reproduce the above copyright notice,
   this list of conditions and the following disclaimer in the documentation
   and/or other materials provided with the distribution.

3. Neither the name of the copyright holder nor the names of its contributors
   may be used to endorse or promote products derived from this software
   without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE IMPLIED
WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.""",
}

def crates(manifest=None, root="last-copy"):
    """Every crate the package `root` is built from for Linux, except what only its tests use."""
    cmd = ["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET]
    if manifest: cmd += ["--manifest-path", manifest]
    meta = json.loads(subprocess.run(cmd, check=True, capture_output=True, text=True).stdout)
    by_id = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    start = next(p["id"] for p in meta["packages"] if p["name"] == root)
    seen, todo = set(), [start]
    while todo:
        cur = todo.pop()
        if cur in seen: continue
        seen.add(cur)
        for dep in nodes[cur]["deps"]:
            if any(k["kind"] != "dev" for k in dep["dep_kinds"]): todo.append(dep["pkg"])
    own = set(meta["workspace_members"])
    return sorted((by_id[i] for i in seen if i not in own), key=lambda p: (p["name"], p["version"]))

def line(p):
    return "%s %s" % (p["name"], p["version"])

def notices(folder):
    """License and notice files of one crate, at any depth, as paths relative to the crate."""
    found = []
    for cur, dirs, files in os.walk(folder):
        dirs[:] = sorted(d for d in dirs if d not in ("target", ".git"))
        found += [os.path.relpath(os.path.join(cur, f), folder) for f in sorted(files) if NAMES.match(f)]
    return sorted(found)

def standard(license_id):
    if license_id in TEMPLATES: return TEMPLATES[license_id]
    path = os.path.join(TEXTS, license_id + ".txt")
    if os.path.exists(path): return open(path, encoding="utf-8").read().strip()
    raise SystemExit("no standard text for %s" % license_id)

def sections(packages):
    """The body: every distinct text once with its crates, then the crates that ship none."""
    texts, order, bare, out = {}, [], [], []
    for p in packages:
        folder = os.path.dirname(p["manifest_path"])
        files = notices(folder)
        if not files: bare.append(p)
        for f in files:
            body = open(os.path.join(folder, f), encoding="utf-8", errors="replace").read().replace("\r\n", "\n").strip()
            key = hashlib.sha256(re.sub(r"\s+", " ", body).encode()).hexdigest()
            if key not in texts:
                texts[key] = (body, []); order.append(key)
            texts[key][1].append((p, f))
    for n, key in enumerate(order, 1):
        body, users = texts[key]
        out.append("-" * 76)
        out.append("Text %d of %d. Shipped by:" % (n, len(order)))
        for p, f in users:
            out.append("  - %s  (%s; file %s)" % (line(p), p.get("license") or "?", f))
        out.append("-" * 76)
        out.append(body)
        out.append("")
    if bare:
        out.append("-" * 76)
        out.append("Crates that ship no license file. The license each declares, and its authors:")
        ids = set()
        for p in bare:
            out.append("  - %s  (%s)  %s" % (line(p), p.get("license") or "?", "; ".join(p.get("authors") or []) or "authors not named"))
            ids.update(i for i in re.split(r"\s+(?:OR|AND)\s+|/", (p.get("license") or "").replace("(", "").replace(")", "")) if i)
        out.append("-" * 76)
        for i in sorted(ids):
            out.append("Standard text of %s (the copyright holders are the authors named above):" % i)
            out.append(standard(i.split(" WITH ")[0]))
            out.append("")
    return out

def document():
    out = ["Last Copy: licenses and notices of the third-party code it is built from", "=" * 76, "",
           "Last Copy itself is under the GNU General Public License, version 3 only (see LICENSE).",
           "The program is built from the Rust crates below. Each text is printed once, followed by the crates",
           "that ship it. Where a crate offers a choice of licenses, all the texts it ships are here.",
           "At run time the program uses the system's WebKitGTK 4.1, GTK 3 and their libraries. Two more files",
           "cover what a package carries besides the program: GSTREAMER-PLUGIN-NOTICE (a small prebuilt plugin",
           "that the packaging tool adds) and, in the AppImage, BUNDLED-LIBRARIES (the libraries copied into it).", ""]
    return "\n".join(out + sections(crates())) + "\n"

def main():
    if len(sys.argv) == 3 and sys.argv[1] == "--check":
        have, want = open(sys.argv[2], encoding="utf-8").read(), document()
        if have != want:
            a, b = have.splitlines(), want.splitlines()
            at = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
            print("%s is not what this script writes now. First difference at line %d:\n  file:   %s\n  script: %s" % (
                sys.argv[2], at + 1, a[at] if at < len(a) else "(end)", b[at] if at < len(b) else "(end)"), file=sys.stderr)
            sys.exit(1)
        print("%d crates, the file is byte for byte what the script writes" % len(set(re.findall(r"^  - (\S+ \S+)  \(", want, re.M))))
        return
    sys.stdout.write(document())

if __name__ == "__main__":
    main()
