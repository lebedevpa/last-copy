#!/usr/bin/env python3
"""Writes THIRD-PARTY-LICENSES: the license texts and notices of every crate that goes into the Linux program.

    python3 tools/licenses.py > THIRD-PARTY-LICENSES        # needs cargo, and the crates' sources (cargo fetch)
    python3 tools/licenses.py --check THIRD-PARTY-LICENSES  # the list of crates in the file still matches Cargo.lock

The texts are the files each crate ships (LICENSE*, COPYING*, NOTICE*, UNLICENSE*, COPYRIGHT*). Identical texts are
printed once, with the crates they belong to. A crate that ships no such file is listed with the license it declares
and its authors, and the standard text of that license is added from the system's SPDX collection."""
import hashlib, json, os, re, subprocess, sys

TARGET = "x86_64-unknown-linux-gnu"
NAMES = re.compile(r"^(licen[sc]e|copying|notice|unlicense|copyright)", re.I)
SPDX = "/usr/share/licenses/spdx"

# Licenses whose text names the copyright holder and so is not in the system's collection: the standard wording.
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

def crates():
    meta = json.loads(subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", TARGET],
                                     check=True, capture_output=True, text=True).stdout)
    by_id = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    root = next(p["id"] for p in meta["packages"] if p["name"] == "last-copy")
    seen, todo = set(), [root]
    while todo:                                     # everything the program is built from, except what only tests use
        cur = todo.pop()
        if cur in seen: continue
        seen.add(cur)
        for dep in nodes[cur]["deps"]:
            if any(k["kind"] != "dev" for k in dep["dep_kinds"]): todo.append(dep["pkg"])
    own = set(meta["workspace_members"])
    return sorted((by_id[i] for i in seen if i not in own), key=lambda p: (p["name"], p["version"]))

def line(p):
    return "%s %s" % (p["name"], p["version"])

def main():
    if len(sys.argv) == 3 and sys.argv[1] == "--check":
        have = set(re.findall(r"^  - (\S+ \S+)", open(sys.argv[2], encoding="utf-8").read(), re.M))
        want = {line(p) for p in crates()}
        if have != want:
            print("missing in the file:", sorted(want - have), "\nno longer used:", sorted(have - want), file=sys.stderr)
            sys.exit(1)
        print("%d crates, the file matches Cargo.lock" % len(want))
        return
    texts, order, bare = {}, [], []
    for p in crates():
        folder = os.path.dirname(p["manifest_path"])
        files = sorted(f for f in os.listdir(folder) if NAMES.match(f) and os.path.isfile(os.path.join(folder, f)))
        if not files:
            bare.append(p)
        for f in files:
            body = open(os.path.join(folder, f), encoding="utf-8", errors="replace").read().replace("\r\n", "\n").strip()
            key = hashlib.sha256(re.sub(r"\s+", " ", body).encode()).hexdigest()
            if key not in texts:
                texts[key] = (body, []); order.append(key)
            texts[key][1].append((p, f))
    out = []
    out.append("Last Copy: licenses and notices of the third-party code it is built from")
    out.append("=" * 76)
    out.append("")
    out.append("Last Copy itself is under the GNU General Public License, version 3 only (see LICENSE).")
    out.append("The program is built from the Rust crates below. Each text is printed once, followed by the crates")
    out.append("that ship it. Where a crate offers a choice of licenses, all the texts it ships are here.")
    out.append("At run time the program uses the system's WebKitGTK 4.1, GTK 3 and their libraries; a package that")
    out.append("carries copies of those libraries (the AppImage) lists them in a file of its own.")
    out.append("")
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
            ids.update(re.findall(r"[A-Za-z0-9.\-]+", (p.get("license") or "").replace(" WITH ", "-WITH-")))
        out.append("-" * 76)
        for i in sorted(ids - {"OR", "AND"}):
            path = os.path.join(SPDX, i.replace("-WITH-", " WITH ").split(" WITH ")[0] + ".txt")
            if i in TEMPLATES:
                body = TEMPLATES[i]
            elif os.path.exists(path):
                body = open(path, encoding="utf-8").read().strip()
            else:
                print("no standard text for %s" % i, file=sys.stderr); sys.exit(1)
            out.append("Standard text of %s (the copyright holders are the authors named above):" % i)
            out.append(body)
            out.append("")
    print("\n".join(out))

if __name__ == "__main__":
    main()
