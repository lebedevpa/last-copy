#!/usr/bin/env python3
"""Writes packaging/GSTREAMER-PLUGIN-NOTICE: where the prebuilt GStreamer plugin in the packages comes from, its
license, and the notices of the crates it is built from.

    python3 tools/plugin_notice.py PLUGIN_SOURCE_DIR BUNDLER_VERSION PLUGIN_SHA256 > packaging/GSTREAMER-PLUGIN-NOTICE

The packaging tool (tauri-bundler) puts a ready-made libgsttauriasset.so into every .deb and AppImage. It is not
built here and is not in this project's Cargo.lock. PLUGIN_SOURCE_DIR is an unpacked copy of the plugin's source at
the release the bundler names in its gst-plugin/README.md; its own Cargo.lock says what it is built from."""
import os, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import licenses as L

def main(src, bundler, sha):
    manifest = os.path.join(src, "Cargo.toml")
    packages = L.crates(manifest, root="gst-plugin-tauri")
    own = []
    for name in ("LICENSE-MIT", "LICENSE-APACHE-2.0"):
        own += ["-" * 76, "The plugin's own %s:" % name, "-" * 76, open(os.path.join(src, name), encoding="utf-8").read().strip(), ""]
    head = ["Last Copy: the prebuilt GStreamer plugin in its packages", "=" * 76, "",
            "File: libgsttauriasset.so (x86-64), SHA-256 " + sha,
            "It is not part of Last Copy and Last Copy does not use it. The packaging tool, tauri-bundler " + bundler + ",",
            "carries this file ready-made and puts it into every .deb and AppImage it builds",
            "(usr/lib/last-copy/gstreamer-1.0/). According to the bundler's own note it was built from",
            "https://github.com/tauri-apps/tauri-gstreamer-plugin, release gst-plugin-tauri-v0.0.2.",
            "Its authors: Tauri Programme within The Commons Conservancy. Its license: MIT OR Apache-2.0.",
            "It was not rebuilt or verified against that source here; the release workflow only checks that the file",
            "in the package is the very file described here, by its SHA-256.",
            "(In that release the plugin's Cargo.lock still names the plugin itself as 0.0.1; the versions of the crates",
            "below are the ones that lock file names.)",
            "", "Below: the plugin's own license texts, then the notices of the %d Rust crates in its Cargo.lock" % len(packages),
            "that it is built from for Linux.", ""]
    sys.stdout.write("\n".join(head + own + L.sections(packages)) + "\n")

if __name__ == "__main__":
    main(*sys.argv[1:4])
