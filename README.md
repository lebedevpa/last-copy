# Last Copy

**For Linux, Windows and macOS.** Before you give away, sell or throw out an old computer or disk, Last Copy shows which of your files exist only there, and can copy them to a safe place.

![The answer: files that exist only in the old place](docs/screenshots/answer-light.png)

You pick two places: the old one, and the one where your files live now. Last Copy compares the files themselves, not their names or folders, so a photo you renamed or moved to another album still counts as found. What exists only in the old place is shown by folder. One button copies it into a new folder, and a copy is counted only after it was read back and compared.

| First screen | Dark look | After collecting |
|---|---|---|
| ![Picking the two places](docs/screenshots/pick-light.png) | ![The answer in the dark look](docs/screenshots/answer-dark.png) | ![Copied and read back](docs/screenshots/done-light.png) |

The same window on Windows:

![The answer on Windows](docs/screenshots/answer-windows.png)

The screenshots show invented files.

**This is a beta (0.9.1).** It is free and open source. English and Russian.

| System | How to get it | How far it was checked |
|---|---|---|
| Linux, x86-64 | AppImage or .deb | tests, and real use on Arch Linux |
| Windows 10 and 11, 64-bit | installer, not signed | tests, and install, check, collect, uninstall on a Windows Server 2025 machine |
| macOS 12 or newer | build it from source | tests on one Mac with macOS 26, and the check in the window |

## What it promises

- **It only reads the two places you pick.** Nothing there is deleted, moved, renamed or changed.
- **It writes only into a new folder that it makes itself** inside the folder you choose for the collected files. What already lies in that folder is not touched.
- **Nothing leaves your computer.** No network, no account, no statistics. The one link in the window (to this page) opens in your browser only when you click it.
- **It never says a disk may be erased.** It says what it found and what it could not check. What it could not read, or what changed while it looked, is shown as "not found" or "not checked", not as "found".
- **Nothing starts by itself.** A check and a collection each begin with your click, and the folder for collected files comes only from the system's folder dialog.

## What it does not promise

- **The answer is true at the moment of the last look.** Any program, or you, can change files a second later. Before you part with the old disk, press **Check again**.
- A photo that a messenger or a cloud saved again in smaller quality is a different file. It is listed as missing even if you have that smaller version.
- Only the content of files is compared and copied. Extended attributes, permissions and ownership are not.
- A collection that was stopped cannot be continued. The next one starts from the beginning in a new folder.
- It defends against ordinary things happening at the same time: a sync program, a file manager, a second copy of Last Copy. It does not defend against someone who deliberately swaps files at the right microsecond.
- **On Windows it reads only local NTFS and ReFS disks.** USB sticks and memory cards with FAT or exFAT, and network folders, are refused for now.
- **On macOS, collecting from the window and files kept only in iCloud were not tried yet.**

More in [how it works](docs/how-it-works.md).

## Install

**Download it from [Releases](https://github.com/lebedevpa/last-copy/releases).** The current version is 0.9.1 (beta). Checksums of all files are in `SHA256SUMS` next to them; [the workflow in this repository](.github/workflows/release.yml) builds them from the tagged source.

### Windows

Download `last-copy_0.9.1_x64-setup.exe` and run it. It installs for your user only and needs no administrator rights. If the WebView2 component is missing (Windows 11 has it), the installer downloads it from Microsoft.

**The installer is not signed**, because a certificate costs money and this is a free beta. Windows will probably warn you that the publisher is unknown: **More info**, then **Run anyway**. If Smart App Control is on, Windows may refuse to start the program at all. Please do not switch that protection off for Last Copy; wait for a signed version or use another computer. To check the download, compare `Get-FileHash last-copy_0.9.1_x64-setup.exe` in PowerShell with `SHA256SUMS`.

### Linux

**AppImage** (one file, x86-64): the main download. Make it executable and run it:

```sh
chmod +x last-copy_0.9.1_amd64.AppImage
./last-copy_0.9.1_amd64.AppImage
```

The AppImage and the .deb are built on Ubuntu 22.04.

Systems the AppImage was tried on: Arch Linux (Omarchy, Hyprland). On other systems it has not been tried yet; this list grows as it is tried.

**Debian and Ubuntu** (22.04 or newer, Debian 12 or newer): `sudo apt install ./last-copy_0.9.1_amd64.deb`. It needs `libwebkit2gtk-4.1-0`, `libgtk-3-0` and `xdg-utils`; apt installs them. The .deb has been built and its contents checked, but it has not been installed on a real system yet.

**Arch Linux**: a `PKGBUILD` is in [packaging/arch](packaging/arch). It builds from the tagged source.

### macOS

There is no ready-made app yet. With Rust and Apple's Command Line Tools installed, the three commands below build and open it.

### From source

On macOS as above; on any Linux with Rust, WebKitGTK 4.1 and GTK 3 development files (`webkit2gtk-4.1` and `gtk3` on Arch; `libwebkit2gtk-4.1-dev build-essential libssl-dev librsvg2-dev` on Debian and Ubuntu):

```sh
git clone https://github.com/lebedevpa/last-copy
cd last-copy
./run.sh
```

On Linux the program was developed and tried on Arch Linux (Wayland, Hyprland). Other desktops: not tried yet. On Windows, build the installer with `npx @tauri-apps/cli@2.13.1 build` in `crates/app`.

## Tests

```sh
cargo test --workspace --locked    # the core, each test in its own temporary folders
node ui/test.cjs                   # the page's own logic
```

## How it was made and checked

Last Copy was written with AI coding agents, under one person's direction, and that person decides what is released. How it was checked:

- the rules above are covered by tests, and for the fixes of each review round the code was broken again on purpose, one way at a time, to see a test catch it;
- a second, independent AI agent spent nine rounds trying to make it lose data or report a false success, with its own scenarios: files changed, moved or replaced while they are read, folders renamed during the copy, a disk that fails or fills up at the worst moment (simulated), an interrupted run, a sync program delivering files late. The findings that an ordinary person with ordinary programs could hit were fixed, and mechanisms that could not be made safe were removed instead of guarded. Two known findings were left as they are and are described in [how it works](docs/how-it-works.md#known-limits). Part of the reviewer's own scenarios lives outside this repository;
- the core's answer was compared with an independent script on the author's real files.

What this does not replace: time in real use by people other than its author. That is why it is 0.9.1 and not 1.0.

## License

GPL-3.0-only, see [LICENSE](LICENSE). The libraries it is built from: the list is in [THIRD-PARTY.md](THIRD-PARTY.md), their notices and full license texts in [THIRD-PARTY-LICENSES](THIRD-PARTY-LICENSES). The .deb and the AppImage also carry one small ready-made plugin from the packaging tool, described in [packaging/GSTREAMER-PLUGIN-NOTICE](packaging/GSTREAMER-PLUGIN-NOTICE).
