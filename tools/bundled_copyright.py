#!/usr/bin/env python3
"""For the AppImage: which Ubuntu packages do the libraries copied into it come from, and their copyright files.

    python3 tools/bundled_copyright.py APPDIR > packaging/appimage/BUNDLED-LIBRARIES

Every ELF file in the AppDir must be either our own (the program, the plugin built with it, the AppImage's own
starter) or a copy of a file that an installed package owns, and that package must have a copyright file.
One file that fits neither stops the build: a library nobody can name does not go out."""
import hashlib, os, subprocess, sys

OWN = {"last-copy", "libgsttauriasset.so", "AppRun", "AppRun.wrapped"}     # built here or the AppImage's own starter
DOCS = "/usr/share/doc"

def is_elf(path):
    try:
        with open(path, "rb") as f: return f.read(4) == b"\x7fELF"
    except OSError:
        return False

def owners(name):
    """Packages that own a file with this name: [(package, path)]."""
    out = subprocess.run(["dpkg", "-S", "*/" + name], capture_output=True, text=True).stdout
    found = []
    for row in out.splitlines():
        pkgs, _, path = row.partition(": ")
        if os.path.basename(path.strip()) == name:
            found += [(p.strip().split(":")[0], path.strip()) for p in pkgs.split(",")]
    return found

def digest(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""): h.update(block)
    return h.hexdigest()

def package_of(path, owners=owners, digest=digest):
    """The package a bundled file was copied from; None when no package can be named with certainty."""
    cands = owners(os.path.basename(path))
    if not cands: return None
    same = [p for p, sys_path in cands if os.path.isfile(sys_path) and digest(sys_path) == digest(path)]
    if same: return same[0]                               # byte for byte the system's file
    pkgs = {p for p, _ in cands}                          # patched while bundled (rpath): the name must point at one package
    return pkgs.pop() if len(pkgs) == 1 else None

def collect(appdir, package_of=package_of, docs=DOCS, is_elf=is_elf):
    by_pkg, problems = {}, []
    for folder, _, files in os.walk(appdir):
        for name in sorted(files):
            path = os.path.join(folder, name)
            if os.path.islink(path) or not is_elf(path) or name in OWN: continue
            rel = os.path.relpath(path, appdir)
            pkg = package_of(path)
            if not pkg:
                problems.append("%s: no package owns this file" % rel); continue
            if not os.path.isfile(os.path.join(docs, pkg, "copyright")):
                problems.append("%s: package %s has no copyright file" % (rel, pkg)); continue
            by_pkg.setdefault(pkg, []).append(rel)
    return by_pkg, problems

def render(by_pkg, docs=DOCS):
    out = ["Libraries copied into this AppImage from Ubuntu packages, and the copyright file of each package.",
           "The program itself: see LICENSE. The Rust crates it is built from: see THIRD-PARTY-LICENSES.", ""]
    for pkg in sorted(by_pkg):
        out += ["=" * 76, "Package %s. Files in this AppImage:" % pkg] + ["  " + f for f in sorted(by_pkg[pkg])] + ["=" * 76]
        out += [open(os.path.join(docs, pkg, "copyright"), encoding="utf-8", errors="replace").read().rstrip(), ""]
    return "\n".join(out) + "\n"

if __name__ == "__main__":
    by_pkg, problems = collect(sys.argv[1])
    if problems or not by_pkg:
        print("\n".join(problems) or "no bundled library found: is this an AppDir?", file=sys.stderr); sys.exit(1)
    sys.stdout.write(render(by_pkg))
    print("%d packages, %d files" % (len(by_pkg), sum(map(len, by_pkg.values()))), file=sys.stderr)
