#!/usr/bin/env python3
"""For the AppImage: which Ubuntu packages do the libraries copied into it come from, and their copyright files.

    python3 tools/bundled_copyright.py APPDIR > packaging/appimage/BUNDLED-LIBRARIES

Every ELF file in the AppDir must be one of three things, or the build stops:
- the program itself, built here;
- a file the packaging tool brings ready-made and that has a notice of its own: the GStreamer plugin (it must be the
  very file packaging/GSTREAMER-PLUGIN-NOTICE describes, by SHA-256) and the AppImage's starter;
- a copy of a file that an installed package owns, and that package must have a copyright file. "A copy" means the
  same bytes, or, when the bundling tool rewrote the library's search path, the same Build ID. The same file name
  alone proves nothing: another library may be called the same."""
import hashlib, os, re, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
OWN = {"last-copy"}                                   # built here
STARTER = {"AppRun", "AppRun.wrapped"}                # the AppImage's own starter, fetched by the packaging tool
PLUGIN = "libgsttauriasset.so"                        # ready-made in the packaging tool, see GSTREAMER-PLUGIN-NOTICE

def plugin_sha(notice=os.path.join(HERE, "..", "packaging", "GSTREAMER-PLUGIN-NOTICE")):
    m = re.search(r"SHA-256 ([0-9a-f]{64})", open(notice, encoding="utf-8").read())
    return m.group(1) if m else None

def build_id(path):
    """The Build ID the linker stamped into an ELF file; rewriting its search path does not change it. '' when there is none."""
    out = subprocess.run(["readelf", "-n", path], capture_output=True, text=True).stdout
    m = re.search(r"Build ID:\s*([0-9a-f]+)", out)
    return m.group(1) if m else ""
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

def package_of(path, owners=owners, digest=digest, build_id=build_id):
    """The package a bundled file was copied from; None when no package can be named with certainty."""
    cands = [(p, sys_path) for p, sys_path in owners(os.path.basename(path)) if os.path.isfile(sys_path)]
    mine = digest(path)
    same = [p for p, sys_path in cands if digest(sys_path) == mine]
    if same: return same[0]                               # byte for byte the system's file
    stamp = build_id(path)                                # patched while bundled: the linker's stamp must be the same
    if not stamp: return None
    same = [p for p, sys_path in cands if build_id(sys_path) == stamp]
    return same[0] if same else None

def collect(appdir, package_of=package_of, docs=DOCS, is_elf=is_elf, plugin=None, digest=digest):
    plugin = plugin_sha() if plugin is None else plugin
    by_pkg, problems, ready = {}, [], []
    for folder, _, files in os.walk(appdir):
        for name in sorted(files):
            path = os.path.join(folder, name)
            if os.path.islink(path) or not is_elf(path) or name in OWN: continue
            rel = os.path.relpath(path, appdir)
            if name in STARTER:
                ready.append(rel); continue
            if name == PLUGIN:
                if digest(path) == plugin: ready.append(rel)
                else: problems.append("%s: not the plugin that GSTREAMER-PLUGIN-NOTICE describes" % rel)
                continue
            pkg = package_of(path)
            if not pkg:
                problems.append("%s: no package owns this file" % rel); continue
            if not os.path.isfile(os.path.join(docs, pkg, "copyright")):
                problems.append("%s: package %s has no copyright file" % (rel, pkg)); continue
            by_pkg.setdefault(pkg, []).append(rel)
    return by_pkg, problems, sorted(ready)

def render(by_pkg, docs=DOCS, ready=()):
    out = ["Libraries copied into this AppImage from Ubuntu packages, and the copyright file of each package.",
           "The program itself: see LICENSE. The Rust crates it is built from: see THIRD-PARTY-LICENSES.", "",
           "Files the packaging tool (tauri-bundler) brought ready-made, not from an Ubuntu package:"]
    out += ["  " + f for f in ready] + [
           "  libgsttauriasset.so: see GSTREAMER-PLUGIN-NOTICE next to this file.",
           "  AppRun and the runtime at the start of the AppImage file: from the AppImage project",
           "  (https://github.com/AppImage), fetched by the packaging tool from",
           "  https://github.com/tauri-apps/binary-releases and https://github.com/linuxdeploy; MIT license according",
           "  to those projects. Their exact notices were not collected here.", ""]
    for pkg in sorted(by_pkg):
        out += ["=" * 76, "Package %s. Files in this AppImage:" % pkg] + ["  " + f for f in sorted(by_pkg[pkg])] + ["=" * 76]
        out += [open(os.path.join(docs, pkg, "copyright"), encoding="utf-8", errors="replace").read().rstrip(), ""]
    return "\n".join(out) + "\n"

if __name__ == "__main__":
    by_pkg, problems, ready = collect(sys.argv[1])
    if problems or not by_pkg:
        print("\n".join(problems) or "no bundled library found: is this an AppDir?", file=sys.stderr); sys.exit(1)
    sys.stdout.write(render(by_pkg, ready=ready))
    print("%d packages, %d files" % (len(by_pkg), sum(map(len, by_pkg.values()))), file=sys.stderr)
