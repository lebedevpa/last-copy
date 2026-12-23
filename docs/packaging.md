# Building and packaging

## From source

Rust (stable), WebKitGTK 4.1 and GTK 3 development files. `./run.sh` builds and starts the window; `cargo test --workspace --locked` and `node ui/test.cjs` run the tests.

`./run.sh OLD NEW` starts with the two places filled in. That is all a normal build takes from outside: it fills in the first screen and starts nothing.

Unattended trials (the screenshots were made this way) need a build with the `trial` feature, `cargo run -p last-copy --features trial`. Only such a build reads `LASTCOPY_OLD`, `LASTCOPY_NEW`, `LASTCOPY_DEST`, `LASTCOPY_AUTO`, `LASTCOPY_LANG`, `LASTCOPY_THEME` and `LASTCOPY_TRACE`; they are described in `crates/app/trial/trial.js`. That script is not part of the page: a trial build puts it in after the page has loaded, and a build without the feature contains neither the script nor the commands it uses. The release workflow and the Arch package check the built program for this.

## Release files

`.github/workflows/release.yml` runs on a version tag (`v0.9.0`). On Ubuntu 22.04 it runs the tests, builds the `.deb` and the AppImage with the Tauri command line pinned to one version (built from source by `cargo install --locked`), writes `SHA256SUMS` and attaches the three files to a draft release. Publishing the draft is a person's click.

What is pinned and what is not:

- the three actions it uses (`actions/checkout`, `actions/upload-artifact`, `actions/download-artifact`, all GitHub's own) are pinned by commit hash; everything else in the workflow is shell;
- the token can only read the repository; the build job cannot write anything, and a separate last job, which runs no code from the repository, may write releases;
- Rust crates are pinned by `Cargo.lock`;
- **not pinned by us:** to make an AppImage, the Tauri bundler (2.11.1) downloads `AppRun`, `linuxdeploy` and the `linuxdeploy` AppImage plugin at build time, by address, not by hash; its GTK and GStreamer plugin scripts are part of the bundler itself. The system libraries copied into the AppImage come from Ubuntu 22.04's packages on the day of the build.

License notices in the packages:

- every package carries `LICENSE` and `THIRD-PARTY-LICENSES`: the notices and full license texts of the Rust crates in the program, taken by `tools/licenses.py` from the files each crate ships, at any depth of its source. The tests regenerate the file and compare it byte for byte;
- the .deb also has a Debian `copyright` file;
- the .deb and the AppImage contain one file that is not built here: `libgsttauriasset.so`, a small GStreamer plugin that the packaging tool carries ready-made and adds to every package. Last Copy does not use it. `GSTREAMER-PLUGIN-NOTICE` says where it comes from and carries its license and the notices of the crates in its own lock file (`tools/plugin_notice.py`). The plugin was not rebuilt from its source here; the workflow checks that the file in the package is the one the notice describes, by SHA-256. The Arch package is built by cargo alone and does not contain it;
- for the AppImage the workflow finds, for every library copied into it, the Ubuntu package it came from, and puts those packages' copyright files into the AppImage as `BUNDLED-LIBRARIES` (`tools/bundled_copyright.py`). A library counts as a package's file only if it has the same bytes or, when the bundling tool rewrote its search path, the same Build ID; the same name is not enough. One library that cannot be traced stops the build. The AppImage's own starter and runtime come from the AppImage project; their notices were not collected. This step has only been tried on invented folders, never on a real AppImage.

What was checked before the first release, and what was not:

- the `.deb` was built on the author's machine with the same pinned builder and taken apart: control data, file list, desktop entry (`desktop-file-validate`), metainfo (`appstreamcli validate`), the binary's libraries;
- the Arch package was built with `makepkg` from a local archive of the source and its file list was read;
- **the AppImage was never built or run before the first tag,** and the workflow itself has not run: both need GitHub. The `.deb` was not installed on a Debian or Ubuntu system.

## Arch Linux

`packaging/arch/PKGBUILD` builds from the tagged source archive. After a tag exists, its checksum goes into `sha256sums` (`updpkgsums`) and `.SRCINFO` is regenerated (`makepkg --printsrcinfo > .SRCINFO`).

`makepkg` warns that the package "contains reference to $srcdir": the program carries the path of the app's source folder as it was at build time (the Tauri build embeds it; the compiler's path remapping does not reach it). It is the path on the machine that built the package, nothing else.

## Flatpak

There is no Flatpak, for two separate reasons.

Flathub's rules: a manifest must not be written by AI or with its help, and submissions and replies there are written by a person. Separately, Flathub asks that AI-written code in an application be disclosed. This program's code was written with AI agents (disclosed in the README), and no manifest was written by them. A manifest would have to be written by a person.

And a sandboxed build that reaches folders only through the folder-chooser portal would not be safe for what this program promises. Read from the source of the document portal (xdg-desktop-portal, `document-portal-fuse.c`), not tried in a real sandbox:

- rename-unless-taken, locks and "keep this folder" requests are passed through to the real disk, so the copying itself would work;
- but each picked folder appears under its own invented path with file numbers made up from the real ones and the document's id. Two picked folders that overlap on the real disk (the new place inside the old one, or the folder for collected files inside the old place) do not look related. Then the rules "a file is not its own copy" and "never write into the old place" cannot be kept by looking at paths and file numbers, and the first of them is the one that prevents a false "everything is in place";
- newer portals expose the real path in an extended attribute (`user.document-portal.host-path`), which could close this gap, but only where that version is installed.

A Flatpak with access to the whole home folder and removable disks would behave like the native program, at the price of a sandbox that does not confine much.
