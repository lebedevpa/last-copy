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
        self.stamps = {}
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
        ids = lambda path: self.stamps.get(open(path, "rb").read(), "")
        pkg = lambda path: B.package_of(path, owners=lambda n: self.table.get(n, []), build_id=ids)
        by_pkg, problems, ready = B.collect(self.app, package_of=pkg, docs=self.docs, plugin=B.digest(os.path.join(self.app, "usr/lib/libgsttauriasset.so")))
        self.ready = ready
        return by_pkg, problems

    def test_every_library_is_named_and_our_own_files_are_not(self):
        self.lib("libgtk-3.so.0", ["libgtk-3-0"]); self.lib("libwebkit2gtk-4.1.so.0", ["libwebkit2gtk-4.1-0"])
        by_pkg, problems = self.run_it()
        self.assertEqual(problems, [])
        self.assertEqual(by_pkg, {"libgtk-3-0": ["usr/lib/libgtk-3.so.0"], "libwebkit2gtk-4.1-0": ["usr/lib/libwebkit2gtk-4.1.so.0"]})
        self.assertEqual(self.ready, ["usr/lib/libgsttauriasset.so"])
        text = B.render(by_pkg, docs=self.docs, ready=self.ready)
        self.assertIn("Copyright of libgtk-3-0", text); self.assertIn("usr/lib/libwebkit2gtk-4.1.so.0", text)
        self.assertIn("GSTREAMER-PLUGIN-NOTICE", text)
        self.assertNotIn("usr/bin/last-copy", text)

    def test_a_library_nobody_owns_stops_the_build(self):
        self.lib("libgtk-3.so.0", ["libgtk-3-0"])
        self.put(self.app, "usr/lib/libmystery.so.1", b"\x7fELF from nowhere")
        _, problems = self.run_it()
        self.assertEqual(problems, ["usr/lib/libmystery.so.1: no package owns this file"])

    def test_a_package_without_a_copyright_file_stops_the_build(self):
        self.lib("libodd.so.2", ["libodd2"], doc=False)
        _, problems = self.run_it()
        self.assertEqual(problems, ["usr/lib/libodd.so.2: package libodd2 has no copyright file"])

    def test_a_patched_copy_is_named_only_by_the_same_build_id(self):
        # the bundling tool rewrote the search path: other bytes, the same stamp of the linker
        self.lib("libpatched.so.1", ["libpatched1"], bundled=b"\x7fELF patched rpath")
        self.stamps = {b"\x7fELF patched rpath": "abc123", b"\x7fELF libpatched.so.1": "abc123"}
        self.assertEqual(self.run_it(), ({"libpatched1": ["usr/lib/libpatched.so.1"]}, []))

    def test_another_library_with_the_same_name_is_not_taken_for_the_packages_file(self):
        # found in review: the one package that has a file of this name is not proof that this is its file
        self.lib("libsame.so.1", ["libsame1"], bundled=b"\x7fELF somebody else's library")
        self.stamps = {b"\x7fELF somebody else's library": "ffff", b"\x7fELF libsame.so.1": "abc123"}
        _, problems = self.run_it()
        self.assertEqual(problems, ["usr/lib/libsame.so.1: no package owns this file"])
        self.stamps = {}                                   # and with no stamp at all there is nothing to go by
        _, problems = self.run_it()
        self.assertEqual(problems, ["usr/lib/libsame.so.1: no package owns this file"])

    def test_of_two_packages_with_the_name_the_one_with_the_same_bytes_is_taken(self):
        body = b"\x7fELF libtwo.so.1"
        self.put(self.app, "usr/lib/libtwo.so.1", body)
        self.table["libtwo.so.1"] = [("other", self.put(self.sys, "other/libtwo.so.1", b"\x7fELF different")), ("right", self.put(self.sys, "right/libtwo.so.1", body))]
        for p in ("other", "right"): self.put(self.docs, p + "/copyright", b"c")
        by_pkg, problems = self.run_it()
        self.assertEqual((list(by_pkg), problems), (["right"], []))

    def test_a_plugin_other_than_the_one_described_stops_the_build(self):
        self.lib("libgtk-3.so.0", ["libgtk-3-0"])
        by_pkg, problems, _ = B.collect(self.app, package_of=lambda p: "libgtk-3-0", docs=self.docs, plugin="0" * 64)
        self.assertEqual(problems, ["usr/lib/libgsttauriasset.so: not the plugin that GSTREAMER-PLUGIN-NOTICE describes"])

    def test_the_real_build_id_of_a_real_program_is_read(self):
        self.assertRegex(B.build_id(sys.executable if not os.path.islink(sys.executable) else os.path.realpath(sys.executable)), r"^[0-9a-f]{16,}$")

    def test_the_recorded_plugin_checksum_is_read_from_the_notice(self):
        self.assertRegex(B.plugin_sha(), r"^[0-9a-f]{64}$")

if __name__ == "__main__":
    unittest.main()
