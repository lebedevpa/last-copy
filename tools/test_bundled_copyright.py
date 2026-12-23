#!/usr/bin/env python3
"""The rules of tools/bundled_copyright.py, tried on invented folders (no dpkg needed): python3 tools/test_bundled_copyright.py"""
import os, sys, tempfile, unittest
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import bundled_copyright as B

class Bundled(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(); t = self.tmp.name
        self.app, self.sys, self.docs = (os.path.join(t, n) for n in ("AppDir", "system", "doc"))
        for d in ("usr/bin", "usr/lib", "usr/share"): os.makedirs(os.path.join(self.app, d))
        os.makedirs(self.sys)
        self.put(self.app, "usr/bin/last-copy", b"\x7fELF ours")
        self.put(self.app, "usr/lib/libgsttauriasset.so", b"\x7fELF ours too")
        self.put(self.app, "usr/share/readme.txt", b"not a program")
        self.table = {}
    def tearDown(self): self.tmp.cleanup()
    def put(self, root, rel, data):
        p = os.path.join(root, rel); os.makedirs(os.path.dirname(p), exist_ok=True); open(p, "wb").write(data); return p
    def lib(self, name, pkgs, bundled=None, doc=True):
        body = b"\x7fELF " + name.encode()
        self.put(self.app, "usr/lib/" + name, bundled or body)
        self.table[name] = [(p, self.put(self.sys, p + "/" + name, body)) for p in pkgs]
        for p in pkgs:
            if doc: self.put(self.docs, p + "/copyright", ("Copyright of " + p).encode())
    def run_it(self):
        return B.collect(self.app, package_of=lambda path: B.package_of(path, owners=lambda n: self.table.get(n, [])), docs=self.docs)

    def test_every_library_is_named_and_our_own_files_are_not(self):
        self.lib("libgtk-3.so.0", ["libgtk-3-0"]); self.lib("libwebkit2gtk-4.1.so.0", ["libwebkit2gtk-4.1-0"])
        by_pkg, problems = self.run_it()
        self.assertEqual(problems, [])
        self.assertEqual(by_pkg, {"libgtk-3-0": ["usr/lib/libgtk-3.so.0"], "libwebkit2gtk-4.1-0": ["usr/lib/libwebkit2gtk-4.1.so.0"]})
        text = B.render(by_pkg, docs=self.docs)
        self.assertIn("Copyright of libgtk-3-0", text); self.assertIn("usr/lib/libwebkit2gtk-4.1.so.0", text)
        self.assertNotIn("last-copy\n", text)

    def test_a_library_nobody_owns_stops_the_build(self):
        self.lib("libgtk-3.so.0", ["libgtk-3-0"])
        self.put(self.app, "usr/lib/libmystery.so.1", b"\x7fELF from nowhere")
        _, problems = self.run_it()
        self.assertEqual(problems, ["usr/lib/libmystery.so.1: no package owns this file"])

    def test_a_package_without_a_copyright_file_stops_the_build(self):
        self.lib("libodd.so.2", ["libodd2"], doc=False)
        _, problems = self.run_it()
        self.assertEqual(problems, ["usr/lib/libodd.so.2: package libodd2 has no copyright file"])

    def test_a_patched_copy_is_named_only_when_one_package_has_that_name(self):
        self.lib("libpatched.so.1", ["libpatched1"], bundled=b"\x7fELF patched rpath")
        by_pkg, problems = self.run_it()
        self.assertEqual((by_pkg, problems), ({"libpatched1": ["usr/lib/libpatched.so.1"]}, []))
        self.lib("libtwice.so.1", ["liba", "libb"], bundled=b"\x7fELF patched rpath")
        _, problems = self.run_it()
        self.assertEqual(problems, ["usr/lib/libtwice.so.1: no package owns this file"])

    def test_of_two_packages_with_the_name_the_one_with_the_same_bytes_is_taken(self):
        body = b"\x7fELF libsame.so.1"
        self.put(self.app, "usr/lib/libsame.so.1", body)
        self.table["libsame.so.1"] = [("other", self.put(self.sys, "other/libsame.so.1", b"\x7fELF different")), ("right", self.put(self.sys, "right/libsame.so.1", body))]
        for p in ("other", "right"): self.put(self.docs, p + "/copyright", b"c")
        by_pkg, problems = self.run_it()
        self.assertEqual((list(by_pkg), problems), (["right"], []))

if __name__ == "__main__":
    unittest.main()
