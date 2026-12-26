//! All inputs, including the target of the junction, belong to the same disposable lab.
#![cfg(windows)]
use lastcopy_core::*;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tempfile::TempDir;

fn lab() -> TempDir {
    let lab = tempfile::tempdir().unwrap();
    for dir in ["old", "new", "out"] {
        fs::create_dir(lab.path().join(dir)).unwrap();
    }
    lab
}
fn scan(root: &Path) -> Report {
    check(&root.join("old"), &root.join("new"), &CheckOptions::default(), &AtomicBool::new(false), &mut |_| {}).unwrap()
}

#[test]
fn pinned_folders_and_source_cannot_be_swapped_or_rewritten() {
    let lab = lab();
    let root = lab.path().canonicalize().unwrap();
    let src = root.join("old").join("a");
    fs::write(&src, b"keep").unwrap();
    let r = scan(&root);
    let seen = Arc::new(AtomicBool::new(false));
    let flag = seen.clone();
    let input = src.clone();
    let opts = CollectOptions {
        write_hook: Some(Box::new(move |tmp| {
            let work = tmp.parent().unwrap();
            for p in [work, work.parent().unwrap()] {
                assert!(fs::rename(p, p.with_file_name("swapped")).is_err());
            }
            assert!(File::options().write(true).open(&input).is_err());
            flag.store(true, Ordering::SeqCst);
        })),
        ..Default::default()
    };
    let c = collect(&r, &root.join("out"), &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(seen.load(Ordering::SeqCst));
    assert!(c.finished && c.copied.len() == 1, "{c:?}");
    assert_eq!(fs::read(c.folder.join("a")).unwrap(), b"keep");
    assert_eq!(fs::read(src).unwrap(), b"keep");
}

#[test]
fn busy_file_is_reported_and_a_junction_is_not_a_twin() {
    let lab = lab();
    let p = lab.path();
    let busy = p.join("old").join("busy");
    fs::write(&busy, b"held").unwrap();
    fs::write(p.join("new").join("busy"), b"held").unwrap();
    fs::write(p.join("old").join("mine"), b"only").unwrap();
    fs::create_dir(p.join("target")).unwrap();
    fs::write(p.join("target").join("copy"), b"only").unwrap();
    // Only constant relative names reach cmd. A local junction needs no symlink privilege.
    let result = std::process::Command::new("cmd.exe")
        .current_dir(p)
        .args(["/d", "/c", "mklink", "/J", r"new\junction", "target"])
        .output()
        .unwrap();
    assert!(result.status.success(), "junction fixture failed: {:?}", result.status);
    let _hold = File::options().read(true).share_mode(0).open(busy).unwrap();
    let r = scan(p);
    assert_eq!(r.matched, 0);
    assert!(r.not_checked.iter().any(|e| e.path.ends_with("busy")), "{r:?}");
    assert!(r.new_problems.iter().any(|e| e.path.ends_with("junction")));
    assert_eq!(r.only_old.len(), 1);
    let j = p.join("new").join("junction");
    assert!(collect(&r, &j, &CollectOptions::default(), &AtomicBool::new(false), &mut |_| {}).is_err());
    assert_eq!(fs::read_dir(p.join("target")).unwrap().count(), 1);
}

#[test]
fn long_paths_unpaired_surrogates_and_case_insensitive_collision() {
    let lab = lab();
    let root = lab.path().canonicalize().unwrap();
    let rel = Path::new(&"a".repeat(145)).join("b".repeat(145));
    let old = root.join("old").join(&rel);
    fs::create_dir_all(&old).unwrap();
    let raw = OsString::from_wide(&[97, 0xd800, 98]);
    assert_ne!(shown(Path::new(&raw)), shown(Path::new("a%uD800b")));
    fs::write(old.join(&raw), b"unpaired").unwrap();
    fs::write(old.join("note.txt"), b"mine").unwrap();
    let r = scan(&root);
    let opts = CollectOptions {
        write_hook: Some(Box::new(|tmp| {
            if tmp.file_name().unwrap().to_string_lossy().starts_with("note.") {
                use std::io::Write;
                File::create_new(tmp.with_file_name("NOTE.TXT")).unwrap().write_all(b"taken").unwrap();
            }
        })),
        ..Default::default()
    };
    let c = collect(&r, &root.join("out"), &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(c.finished && c.copied.len() == 2, "{c:?}");
    let dest = c.folder.join(rel);
    assert_eq!(fs::read(dest.join(&raw)).unwrap(), b"unpaired");
    assert_eq!(fs::read(dest.join("NOTE.TXT")).unwrap(), b"taken");
    assert_eq!(fs::read(dest.join("note (2).txt")).unwrap(), b"mine");
}

#[test]
fn display_and_explorer_use_regular_paths_without_changing_the_original() {
    for (input, plain) in [
        (r"\\?\C:\lab\out\Only on the old disk", r"C:\lab\out\Only on the old disk"),
        (r"\\?\UNC\server\share\Мои фото", r"\\server\share\Мои фото"),
    ] {
        let path = std::path::PathBuf::from(input);
        assert_eq!(shown(&path), plain);
        assert_eq!(explorer_path(&path).as_os_str(), OsStr::new(plain));
        assert_eq!(path.as_os_str(), OsStr::new(input));
    }
    let raw = OsString::from_wide(&[97, 0xd800, 37, 98]);
    let dir = Path::new(r"\\?\C:\lab").join(&raw);
    assert_eq!(explorer_path(&dir), Path::new(r"C:\lab").join(raw));
    assert_eq!(shown(&dir), r"C:\lab\a%uD800%25b");
}
