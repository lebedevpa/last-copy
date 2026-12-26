//! The acceptance checks, one test per trap. Everything runs in temporary folders.
use lastcopy_core::*;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use tempfile::TempDir;

struct Lab {
    _tmp: TempDir,
    old: PathBuf,
    new: PathBuf,
    /// The folder the person picks for collecting. The program makes its own folder inside it.
    out: PathBuf,
}

impl Lab {
    /// Where a finished collection ends up.
    fn got(&self) -> PathBuf {
        self.out.join(FOLDER)
    }
}

fn lab() -> Lab {
    let tmp = tempfile::Builder::new().prefix("lastcopy-test-").tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let (old, new) = (root.join("old"), root.join("new"));
    fs::create_dir_all(&old).unwrap();
    fs::create_dir_all(&new).unwrap();
    fs::create_dir_all(root.join("picked")).unwrap();
    Lab { old, new, out: root.join("picked"), _tmp: tmp }
}

fn put(root: &Path, rel: &str, content: &[u8]) -> PathBuf {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, content).unwrap();
    p
}

/// Content of a given length that differs by seed everywhere.
fn stuff(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u64).wrapping_mul(2654435761).to_le_bytes()[(i % 7) + 1] ^ seed).collect()
}

fn run(l: &Lab) -> Report {
    check(&l.old, &l.new, &CheckOptions::default(), &AtomicBool::new(false), &mut |_| {}).unwrap()
}

fn gather(l: &Lab, r: &Report) -> Collected {
    collect(r, &l.out, &CollectOptions::default(), &AtomicBool::new(false), &mut |_| {}).unwrap()
}

fn names(r: &Report, l: &Lab) -> Vec<String> {
    r.only_old.iter().map(|m| m.paths[0].strip_prefix(&l.old).unwrap().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")).collect()
}

/// Every file seen in the old place is in exactly one of: matched, only here, not checked, skipped.
fn accounted(r: &Report) {
    let only: u64 = r.only_old.iter().map(|m| m.paths.len() as u64).sum();
    let skipped: u64 = r.skipped.values().map(|v| v.0).sum();
    let bad = r.not_checked.iter().filter(|p| p.kind != ProblemKind::FolderUnreadable).count() as u64;
    assert_eq!(r.old_files, r.matched + only + skipped + bad, "a file fell through: {r:#?}");
}

/// Snapshot of a tree: path, size, mtime, content. To prove the sources are never touched.
fn snapshot(root: &Path) -> Vec<(PathBuf, u64, std::time::SystemTime, Vec<u8>)> {
    let mut v = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap().flatten() {
            let m = fs::symlink_metadata(e.path()).unwrap();
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                v.push((e.path(), m.len(), m.modified().unwrap(), fs::read(e.path()).unwrap_or_default()));
            } else {
                v.push((e.path(), 0, m.modified().unwrap(), Vec::new()));
            }
        }
    }
    v.sort();
    v
}

#[test]
fn renamed_and_moved_file_is_found() {
    let l = lab();
    put(&l.old, "Photos/2019/IMG_0042.jpg", &stuff(300_000, 1));
    put(&l.old, "notes.txt", b"call the plumber");
    put(&l.new, "Archive/summer/beach.jpeg", &stuff(300_000, 1));
    put(&l.new, "Documents/todo (copy).txt", b"call the plumber");
    let r = run(&l);
    assert_eq!((r.matched, r.only_old.len()), (2, 0));
    accounted(&r);
}

#[test]
fn same_name_same_size_different_content_is_not_found() {
    let l = lab();
    let mut a = stuff(400_000, 2);
    put(&l.old, "IMG_001.jpg", &a);
    a[200_000] ^= 1; // one byte in the middle, outside both samples
    put(&l.new, "IMG_001.jpg", &a);
    let r = run(&l);
    assert_eq!((r.matched, names(&r, &l)), (0, vec!["IMG_001.jpg".to_string()]));
}

#[test]
fn two_different_files_with_one_name_are_both_collected() {
    let l = lab();
    put(&l.old, "camera/IMG_001.jpg", &stuff(5000, 3));
    put(&l.old, "phone/IMG_001.jpg", &stuff(5000, 4));
    put(&l.old, "phone/kept.jpg", &stuff(700, 5));
    put(&l.new, "kept.jpg", &stuff(700, 5));
    let r = run(&l);
    assert_eq!((r.only_old.len(), r.matched), (2, 1));
    let c = gather(&l, &r);
    assert_eq!(c.copied.len(), 2);
    assert_eq!(fs::read(l.got().join("camera/IMG_001.jpg")).unwrap(), stuff(5000, 3));
    assert_eq!(fs::read(l.got().join("phone/IMG_001.jpg")).unwrap(), stuff(5000, 4));
    assert!(!l.got().join("phone/kept.jpg").exists());
    assert!(c.finished && c.folder == l.got());
    assert_eq!(snapshot(&l.out).len(), 2, "the folder holds the two files and nothing of ours");
}

#[test]
fn a_taken_name_gets_a_number() {
    assert_eq!(numbered(OsStr::new("IMG_001.jpg"), 1), OsStr::new("IMG_001.jpg"));
    assert_eq!(numbered(OsStr::new("IMG_001.jpg"), 2), OsStr::new("IMG_001 (2).jpg"));
    assert_eq!(numbered(OsStr::new(".profile"), 3), OsStr::new(".profile (3)"));
    assert_eq!(numbered(OsStr::new("archive.tar.gz"), 2), OsStr::new("archive.tar (2).gz"));
}

#[test]
fn two_copies_only_in_old_are_one_missing_file() {
    let l = lab();
    put(&l.old, "a/report.pdf", &stuff(250_000, 6));
    put(&l.old, "b/report final.pdf", &stuff(250_000, 6));
    put(&l.old, "b/other.pdf", &stuff(250_000, 7));
    let r = run(&l);
    assert_eq!(r.only_old.len(), 2);
    let twin = r.only_old.iter().find(|m| m.paths.len() == 2).expect("the two copies are one item");
    assert_eq!(twin.size, 250_000);
    accounted(&r);
    let c = gather(&l, &r);
    assert_eq!(c.copied.len(), 2, "one copy of each content is enough");
}

#[cfg(unix)] // chmod fixtures use Unix permission bits; Windows uses a sharing violation test.
#[test]
fn file_without_access_is_listed_apart_and_not_matched() {
    let l = lab();
    let secret = put(&l.old, "secret.bin", &stuff(9000, 8));
    put(&l.new, "secret.bin", &stuff(9000, 8));
    put(&l.old, "fine.txt", b"fine");
    put(&l.new, "fine.txt", b"fine");
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();
    let r = run(&l);
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(r.matched, 1);
    assert!(r.only_old.is_empty());
    assert_eq!(r.not_checked.len(), 1);
    assert_eq!((r.not_checked[0].kind, r.not_checked[0].path.clone()), (ProblemKind::NoAccess, secret));
    accounted(&r);
}

#[cfg(unix)] // chmod fixtures use Unix permission bits; Windows uses a sharing violation test.
#[test]
fn folder_without_access_is_listed_apart() {
    let l = lab();
    put(&l.old, "locked/a.txt", b"inside");
    put(&l.new, "a.txt", b"inside");
    fs::set_permissions(l.old.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();
    let r = run(&l);
    fs::set_permissions(l.old.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(r.matched, 0);
    assert_eq!(r.not_checked.iter().map(|p| p.kind).collect::<Vec<_>>(), vec![ProblemKind::FolderUnreadable]);
}

fn hooked(f: impl Fn(&Path) -> Option<std::io::Error> + Send + Sync + 'static) -> CheckOptions {
    CheckOptions { read_hook: Some(Box::new(f)) }
}

#[test]
fn damaged_file_is_listed_apart_and_not_matched() {
    let l = lab();
    let bad = put(&l.old, "movie.mkv", &stuff(500_000, 9));
    put(&l.new, "movie.mkv", &stuff(500_000, 9));
    let b = bad.clone();
    let seen = Arc::new(AtomicU64::new(0));
    let s = seen.clone();
    // The sample reads fine; the disk fails when the file is read to the end.
    let opts = hooked(move |p| (p == b && s.fetch_add(1, Ordering::SeqCst) >= 1).then(|| std::io::Error::other("Input/output error")));
    let r = check(&l.old, &l.new, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((r.matched, r.only_old.len()), (0, 0));
    assert_eq!(r.not_checked.iter().map(|p| (p.kind, p.path.clone())).collect::<Vec<_>>(), vec![(ProblemKind::ReadError, bad)]);
    accounted(&r);
}

#[test]
fn unreadable_twin_in_new_place_means_not_found() {
    let l = lab();
    put(&l.old, "movie.mkv", &stuff(500_000, 9));
    let twin = put(&l.new, "movie.mkv", &stuff(500_000, 9));
    let t = twin.clone();
    let opts = hooked(move |p| (p == t).then(|| std::io::Error::other("Input/output error")));
    let r = check(&l.old, &l.new, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((r.matched, r.only_old.len()), (0, 1), "a copy we could not read is not a copy");
    assert_eq!(r.new_problems.iter().map(|p| p.path.clone()).collect::<Vec<_>>(), vec![twin]);
}

#[test]
fn file_that_vanished_during_the_check_is_listed_apart() {
    let l = lab();
    let gone = put(&l.old, "gone.doc", &stuff(3000, 10));
    put(&l.new, "gone.doc", &stuff(3000, 10));
    let g = gone.clone();
    // Our own test removes the file between listing and reading, the way an unplugged disk would.
    let opts = hooked(move |p| {
        if p == g {
            let _ = fs::remove_file(&g);
        }
        None
    });
    let r = check(&l.old, &l.new, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((r.matched, r.only_old.len()), (0, 0));
    assert_eq!(r.not_checked.iter().map(|p| (p.kind, p.path.clone())).collect::<Vec<_>>(), vec![(ProblemKind::Vanished, gone)]);
}

#[test]
fn file_that_changed_during_the_check_is_listed_apart() {
    let l = lab();
    let live = put(&l.old, "live.log", &stuff(3000, 11));
    put(&l.new, "live.log", &stuff(3000, 11));
    let g = live.clone();
    let opts = hooked(move |p| {
        if p == g {
            fs::write(&g, stuff(3100, 12)).unwrap();
        }
        None
    });
    let r = check(&l.old, &l.new, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(r.matched, 0);
    assert_eq!(r.not_checked.iter().map(|p| p.kind).collect::<Vec<_>>(), vec![ProblemKind::Changed]);
}

fn many(l: &Lab) {
    for i in 0..40u8 {
        put(&l.old, &format!("d{}/f{i}.bin", i % 5), &stuff(200_000 + (i as usize % 4) * 10, i));
        if i % 4 != 0 {
            put(&l.new, &format!("moved/x{i}.bin"), &stuff(200_000 + (i as usize % 4) * 10, i));
        }
    }
}

#[test]
fn file_rewritten_between_the_sample_and_the_full_read_is_listed_apart() {
    let l = lab();
    let live = put(&l.old, "live.db", &stuff(400_000, 13));
    put(&l.new, "live.db", &stuff(400_000, 13));
    let g = live.clone();
    let opens = AtomicU64::new(0);
    // Same size, new content, written after the listing: neither reading may be trusted.
    let opts = hooked(move |p| {
        if p == g && opens.fetch_add(1, Ordering::SeqCst) == 1 {
            std::thread::sleep(std::time::Duration::from_millis(20));
            fs::write(&g, stuff(400_000, 14)).unwrap();
        }
        None
    });
    let r = check(&l.old, &l.new, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((r.matched, r.only_old.len()), (0, 0));
    assert_eq!(r.not_checked.iter().map(|p| (p.kind, p.path.clone())).collect::<Vec<_>>(), vec![(ProblemKind::Changed, live)]);
}

#[test]
fn copy_that_reads_back_differently_gets_no_name() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(2_500_000, 15));
    put(&l.old, "b.bin", &stuff(1_000, 16));
    let r = run(&l);
    // A bad cable or a dying new disk: what landed is not what was sent.
    let opts = CollectOptions {
        write_hook: Some(Box::new(|tmp| {
            if tmp.to_string_lossy().contains("a.bin") {
                let mut f = File::options().write(true).open(tmp).unwrap();
                f.seek(SeekFrom::Start(10)).unwrap();
                f.write_all(b"\xff\xfe\xfd").unwrap();
            }
        })),
        ..Default::default()
    };
    let c = collect(&r, &l.out, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((c.copied.len(), c.failed.len()), (1, 1));
    assert!(c.failed[0].detail.contains("read back"), "{:?}", c.failed);
    let left: Vec<_> = snapshot(&l.out).into_iter().map(|f| f.0.strip_prefix(&l.out).unwrap().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")).collect();
    assert_eq!(left, vec!["Only on the old disk/b.bin"], "the bad copy never got a name and is gone");
    assert!(c.finished);
}

#[test]
fn a_check_writes_nothing_anywhere() {
    let l = lab();
    many(&l);
    let root = l.old.parent().unwrap().to_path_buf();
    let before = snapshot(&root);
    let cancel = AtomicBool::new(false);
    let first = check(&l.old, &l.new, &CheckOptions::default(), &cancel, &mut |p| {
        if p.phase == Phase::Reading && p.files_done >= 30 {
            cancel.store(true, Ordering::SeqCst);
        }
    });
    assert!(matches!(first, Err(Error::Cancelled)));
    run(&l);
    assert_eq!(snapshot(&root), before, "a check, stopped or finished, leaves no file behind");
}

#[test]
fn interrupted_collection_is_a_folder_that_says_so_and_the_next_one_starts_fresh() {
    let l = lab();
    for i in 0..6u8 {
        put(&l.old, &format!("f{i}.bin"), &stuff(3_000_000, 20 + i));
    }
    let r = run(&l);
    let cancel = Arc::new(AtomicBool::new(false));
    let (c2, blocks) = (cancel.clone(), AtomicU64::new(0));
    let opts = CollectOptions {
        write_hook: Some(Box::new(move |_| {
            if blocks.fetch_add(1, Ordering::SeqCst) == 7 {
                c2.store(true, Ordering::SeqCst); // in the middle of the third file
            }
        })),
        ..Default::default()
    };
    let c = collect(&r, &l.out, &opts, &cancel, &mut |_| {}).unwrap();
    assert!(c.stopped && !c.finished);
    assert!(c.folder.to_string_lossy().ends_with("Only on the old disk (not finished, Last Copy)"), "{:?}", c.folder);
    assert!(!l.got().exists(), "the real name is given only to a finished collection");
    let left = snapshot(&c.folder);
    // two whole copies and the file that says, from inside, that this folder is not finished. Stop came before the
    // copies were read for the last time, so they are listed apart and none is counted.
    assert_eq!((left.len(), c.copied.len(), c.unproven.len()), (3, 0, 2), "{:?}", left.iter().map(|f| &f.0).collect::<Vec<_>>());
    assert!(c.folder.join(lastcopy_core::MARK).is_file());
    for f in left.iter().filter(|f| f.0.file_name().unwrap() != lastcopy_core::MARK) {
        let i: u8 = f.0.file_name().unwrap().to_str().unwrap()[1..2].parse().unwrap();
        assert_eq!(f.3, stuff(3_000_000, 20 + i), "every file with a real name is a whole, proven copy");
    }
    // There is no going on from there. The next collection is a new folder with everything in it,
    // and the interrupted one is left exactly as it was.
    let again = gather(&l, &r);
    assert!(again.finished);
    assert_eq!(again.folder, l.out.join("Only on the old disk 2"));
    assert_eq!((again.copied.len(), snapshot(&again.folder).len()), (6, 6));
    assert_eq!(snapshot(&c.folder), left);
}

#[test]
fn copy_keeps_the_date_and_sources_stay_untouched() {
    let l = lab();
    let p = put(&l.old, "album/a.jpg", &stuff(70_000, 30));
    let when = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_300_000_000);
    File::options().write(true).open(&p).unwrap().set_modified(when).unwrap();
    put(&l.old, "album/.DS_Store", b"junk");
    put(&l.new, "b.jpg", &stuff(70_000, 31));
    let (before_old, before_new) = (snapshot(&l.old), snapshot(&l.new));
    let r = run(&l);
    gather(&l, &r);
    assert_eq!(fs::metadata(l.got().join("album/a.jpg")).unwrap().modified().unwrap(), when);
    assert_eq!(snapshot(&l.old), before_old, "the old place was changed");
    assert_eq!(snapshot(&l.new), before_new, "the new place was changed");
}

#[test]
fn old_inside_new_and_new_inside_old() {
    let l = lab();
    // The old laptop's folder was dropped into the new home as it was.
    let (new, old) = (l.new.clone(), l.new.join("from old laptop"));
    put(&old, "a.txt", b"alpha");
    put(&old, "b.txt", b"beta");
    put(&new, "Documents/a.txt", b"alpha");
    let r = check(&old, &new, &CheckOptions::default(), &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((r.matched, r.only_old.len()), (1, 1), "a file must not match itself");
    assert_eq!(r.only_old[0].paths[0], old.join("b.txt"));
    // And the other way round: the new folder sits inside the old disk.
    let r = check(&new, &old, &CheckOptions::default(), &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!((r.matched, r.only_old.len(), r.old_files), (1, 0, 1));
    assert!(matches!(check(&new, &new.join("../new"), &CheckOptions::default(), &AtomicBool::new(false), &mut |_| {}), Err(Error::SamePlace)));
    assert!(matches!(check(&new.join("nope"), &new, &CheckOptions::default(), &AtomicBool::new(false), &mut |_| {}), Err(Error::NotAFolder(_))));
}

#[test]
fn collecting_into_the_old_place_is_refused() {
    let l = lab();
    put(&l.old, "a.txt", b"alpha");
    let r = run(&l);
    let before = snapshot(&l.old);
    fs::create_dir(l.old.join("sub")).unwrap();
    for dest in [l.old.clone(), l.old.join("sub"), l.old.join("deep/er/rescued")] {
        assert!(matches!(collect(&r, &dest, &CollectOptions::default(), &AtomicBool::new(false), &mut |_| {}), Err(Error::DestInsideOld)));
    }
    assert_eq!(snapshot(&l.old), before);
    assert!(!l.old.join("deep").exists());

    // A folder with someone's files in it is fine to pick: ours is made inside, theirs are not touched.
    put(&l.out, "someone's.txt", b"theirs");
    let c = gather(&l, &r);
    assert_eq!(c.copied.len(), 1);
    assert_eq!(fs::read(l.out.join("someone's.txt")).unwrap(), b"theirs");
}

#[cfg(unix)] // Unix symlink fixture; Windows reparse points are checked separately without privileges.
#[test]
fn links_are_never_followed() {
    let l = lab();
    let side = l.old.parent().unwrap().join("elsewhere");
    put(&side, "huge.iso", &stuff(1000, 40));
    put(&l.old, "real.txt", b"real");
    std::os::unix::fs::symlink(l.old.join("real.txt"), l.old.join("shortcut.txt")).unwrap();
    std::os::unix::fs::symlink(&side, l.old.join("other disk")).unwrap();
    std::os::unix::fs::symlink("/nowhere/at/all", l.old.join("dangling")).unwrap();
    std::os::unix::fs::symlink(&l.old, l.old.join("loop")).unwrap();
    // In the new place a link to the old file is not a copy of it.
    std::os::unix::fs::symlink(l.old.join("real.txt"), l.new.join("real.txt")).unwrap();
    let r = run(&l);
    assert_eq!((r.matched, names(&r, &l)), (0, vec!["real.txt".to_string()]));
    assert_eq!(r.skipped.get(&SkipReason::LinkInside), Some(&(2, 0)));
    assert_eq!(r.skipped.get(&SkipReason::LinkOutside), Some(&(2, 0)));
    accounted(&r);
}

#[test]
fn hard_link_is_one_file_and_the_same_file_is_not_its_own_copy() {
    let l = lab();
    let a = put(&l.old, "a.bin", &stuff(150_000, 41));
    fs::hard_link(&a, l.old.join("a again.bin")).unwrap();
    let r = run(&l);
    assert_eq!(r.only_old.len(), 1);
    assert_eq!(r.only_old[0].paths.len(), 2);
    accounted(&r);
    // The "copy" in the new place is the very same file under another name: erase the old disk and it is gone too
    // (when both places are folders of one disk this is exactly what a hard link means).
    fs::hard_link(&a, l.new.join("a.bin")).unwrap();
    let r = run(&l);
    assert_eq!((r.matched, r.only_old.len()), (0, 1));
    // A real copy counts, and both names of the old file are matched.
    fs::remove_file(l.new.join("a.bin")).unwrap();
    put(&l.new, "copy.bin", &stuff(150_000, 41));
    let r = run(&l);
    assert_eq!((r.matched, r.only_old.len()), (2, 0));
}

#[cfg(unix)] // Non-UTF-8 Unix bytes; Windows uses UTF-16 including unpaired surrogates.
#[test]
fn names_in_nfc_and_nfd_and_names_that_are_not_text() {
    let l = lab();
    let (nfc, nfd) = ("caf\u{e9}.txt", "cafe\u{301}.txt");
    put(&l.old, nfc, b"menu");
    put(&l.new, nfd, b"menu"); // a Mac wrote the same name the other way
    let first = put(&l.old, &format!("both/{nfc}"), b"first");
    let second = l.old.join("both").join(nfd);
    // On a normalization-insensitive volume a plain write here would destroy the first fixture.
    match File::create_new(&second) {
        Ok(mut f) => f.write_all(b"second").unwrap(),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(fs::metadata(&first).unwrap().ino(), fs::metadata(&second).unwrap().ino());
            put(&l.old, &format!("other/{nfd}"), b"second");
        }
        Err(e) => panic!("create NFD name: {e}"),
    }
    assert_eq!(fs::read(first).unwrap(), b"first");
    let raw = OsStr::from_bytes(b"caf\xe9 latin1.txt");
    let odd = match File::create_new(l.old.join(raw)) {
        Ok(mut f) => {
            f.write_all(b"old encoding").unwrap();
            raw
        }
        // APFS rejects invalid UTF-8 at creation. Keep the third payload under a literal escape.
        #[cfg(target_os = "macos")]
        Err(e) if e.raw_os_error() == Some(libc::EILSEQ) => {
            let escaped = r"caf\xE9 latin1.txt";
            put(&l.old, escaped, b"old encoding");
            OsStr::new(escaped)
        }
        Err(e) => panic!("create non-UTF-8 name: {e}"),
    };
    let r = run(&l);
    assert_eq!((r.matched, r.only_old.len()), (1, 3));
    let c = gather(&l, &r);
    assert_eq!((c.copied.len(), c.failed.len()), (3, 0));
    assert_eq!(fs::read(c.folder.join(odd)).unwrap(), b"old encoding");
    let mut got: Vec<Vec<u8>> = c.copied.iter().map(|(_, d)| fs::read(d).unwrap()).collect();
    got.sort();
    assert_eq!(got, vec![b"first".to_vec(), b"old encoding".to_vec(), b"second".to_vec()]);
}

#[test]
fn empty_files() {
    let l = lab();
    put(&l.old, "empty.txt", b"");
    put(&l.old, "also empty.txt", b"");
    put(&l.old, "real.txt", b"words");
    // Neither lost nor matched: counted as skipped, with or without an empty file in the new place.
    for round in 0..2 {
        let r = run(&l);
        assert_eq!((r.matched, names(&r, &l), r.skipped.get(&SkipReason::Empty)), (0, vec!["real.txt".to_string()], Some(&(2, 0))), "round {round}");
        accounted(&r);
        put(&l.new, "placeholder", b"");
    }
    let c = gather(&l, &run(&l));
    assert_eq!(c.copied.len(), 1);
}

fn sparse(path: &Path, len: u64, marks: &[(u64, &[u8])]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut f = File::create(path).unwrap();
    f.set_len(len).unwrap();
    for (at, bytes) in marks {
        f.seek(SeekFrom::Start(*at)).unwrap();
        f.write_all(bytes).unwrap();
    }
}

#[test]
fn files_larger_than_4_gb() {
    let l = lab();
    let len = 4 * 1024 * 1024 * 1024 + 123_457u64; // past the 32-bit limit
    let far = 4 * 1024 * 1024 * 1024 + 5u64;
    sparse(&l.old.join("film.mov"), len, &[(0, b"head"), (far, b"A"), (len - 4, b"tail")]);
    sparse(&l.old.join("disk.img"), len, &[(0, b"head"), (far, b"A"), (len - 4, b"tail")]);
    sparse(&l.new.join("film copy.mov"), len, &[(0, b"head"), (far, b"A"), (len - 4, b"tail")]);
    // Same size, same ends, one byte different beyond the 4 GB mark.
    sparse(&l.old.join("other.mov"), len, &[(0, b"head"), (far, b"B"), (len - 4, b"tail")]);
    let mut top = 0u64;
    let r = check(&l.old, &l.new, &CheckOptions::default(), &AtomicBool::new(false), &mut |p| top = top.max(p.bytes_total)).unwrap();
    assert_eq!((r.matched, names(&r, &l)), (2, vec!["other.mov".to_string()]));
    assert_eq!(r.only_old[0].size, len);
    assert_eq!(top, 4 * len, "sizes are counted in 64 bits");
    accounted(&r);
}

#[test]
fn not_enough_room_is_said_before_copying() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(600_000, 50));
    put(&l.old, "b.bin", &stuff(500_000, 51));
    let r = run(&l);
    let tight = CollectOptions { free_space: Some(1_000_000), ..Default::default() };
    match collect(&r, &l.out, &tight, &AtomicBool::new(false), &mut |_| {}) {
        Err(Error::NoSpace { needed, available }) => assert_eq!((needed, available), (1_100_000, 1_000_000)),
        other => panic!("{other:?}"),
    }
    assert_eq!(fs::read_dir(&l.out).unwrap().count(), 0, "nothing was created");
    let enough = CollectOptions { free_space: Some(1_100_000), ..Default::default() };
    assert_eq!(collect(&r, &l.out, &enough, &AtomicBool::new(false), &mut |_| {}).unwrap().copied.len(), 2);
}

#[test]
fn junk_is_not_a_loss_but_is_counted() {
    let l = lab();
    put(&l.old, "Pictures/.DS_Store", b"12345");
    put(&l.old, "Pictures/Thumbs.db", b"123");
    put(&l.old, "Pictures/._cat.jpg", b"12");
    put(&l.old, "Pictures/cat.jpg", &stuff(900, 60));
    put(&l.old, ".cache/app/blob", &stuff(1000, 61));
    put(&l.old, "Library/Caches/com.app/data", &stuff(2000, 62));
    put(&l.old, ".Trashes/501/deleted.doc", &stuff(300, 63));
    put(&l.old, "Caches/my own folder called caches.txt", b"mine"); // not under Library: the person's
    put(&l.old, "trash/not a trash can.txt", b"mine too");
    // In the new place, a copy that sits in the trash is on its way out: it does not count as found.
    put(&l.new, ".Trash/cat.jpg", &stuff(900, 60));
    let r = run(&l);
    assert_eq!(r.skipped.get(&SkipReason::System), Some(&(3, 10)));
    assert_eq!(r.skipped.get(&SkipReason::Cache), Some(&(2, 3000)));
    assert_eq!(r.skipped.get(&SkipReason::Trash), Some(&(1, 300)));
    let mut n = names(&r, &l);
    n.sort();
    assert_eq!(n, vec!["Caches/my own folder called caches.txt", "Pictures/cat.jpg", "trash/not a trash can.txt"]);
    accounted(&r);
}

#[test]
fn photos_library_is_entered_and_cloud_only_files_are_not_checked() {
    let l = lab();
    put(&l.old, "Pictures/Photos Library.photoslibrary/originals/A/A1B2.heic", &stuff(4000, 70));
    put(&l.old, "Pictures/Photos Library.photoslibrary/originals/B/C3D4.heic", &stuff(4000, 71));
    put(&l.new, "export/IMG_0001.heic", &stuff(4000, 70));
    let stub = put(&l.old, "Documents/.thesis.pdf.icloud", b"bplist00 placeholder");
    put(&l.new, "Documents/.thesis.pdf.icloud", b"bplist00 placeholder");
    let r = run(&l);
    assert_eq!((r.matched, r.only_old.len()), (1, 1));
    assert!(r.only_old[0].paths[0].ends_with("originals/B/C3D4.heic"));
    assert_eq!(r.not_checked.iter().map(|p| (p.kind, p.path.clone())).collect::<Vec<_>>(), vec![(ProblemKind::CloudOnly, stub)]);
    accounted(&r);
}

#[test]
fn recompressed_photo_is_reported_as_missing() {
    // The honest limit: a photo that a messenger or a cloud re-saved is other bytes. We say "not in the new place".
    let l = lab();
    put(&l.old, "IMG_7.jpg", &stuff(90_000, 80));
    put(&l.new, "IMG_7.jpg", &stuff(61_000, 81));
    assert_eq!(run(&l).only_old.len(), 1);
}

#[test]
fn a_sample_alone_never_makes_a_match_and_unique_sizes_are_not_read_to_the_end() {
    let l = lab();
    put(&l.old, "big unique.bin", &stuff(5_000_000, 90));
    put(&l.new, "unrelated.bin", &stuff(4_000_000, 91));
    let r = run(&l);
    assert_eq!(r.only_old.len(), 1);
    assert!(r.bytes_read < 200_000, "read {} bytes for a file nothing could match", r.bytes_read);
    assert!(r.only_old[0].hash.is_none());
    let c = gather(&l, &r);
    assert_eq!(fs::read(&c.copied[0].1).unwrap(), stuff(5_000_000, 90));
}

#[test]
fn file_changed_after_the_check_is_not_copied_and_is_flagged() {
    let l = lab();
    let p = put(&l.old, "a.bin", &stuff(300_000, 95));
    let mut twin = stuff(300_000, 95);
    twin[150_000] ^= 1; // same size and same ends: both are read whole, so the check knows the hash
    put(&l.old, "almost a.bin", &twin);
    let r = run(&l);
    fs::write(&p, stuff(300_000, 97)).unwrap();
    let c = gather(&l, &r);
    // It is no longer the file that was checked: it is not copied, and it is said so. The check has to be run again.
    assert_eq!(c.copied.len(), 1);
    assert_eq!(c.changed.iter().map(|x| (x.kind, x.path.clone())).collect::<Vec<_>>(), vec![(ProblemKind::Changed, p)]);
}

#[test]
fn progress_reports_what_is_left() {
    let l = lab();
    many(&l);
    let mut seen = Vec::new();
    check(&l.old, &l.new, &CheckOptions::default(), &AtomicBool::new(false), &mut |p| seen.push(*p)).unwrap();
    let reading: Vec<_> = seen.iter().filter(|p| p.phase == Phase::Reading).collect();
    let last = reading.last().unwrap();
    assert_eq!((last.files_done, last.bytes_done), (last.files_total, last.bytes_total));
    assert!(reading.windows(2).all(|w| w[0].bytes_done <= w[1].bytes_done));
    assert!(seen.iter().any(|p| p.phase == Phase::Listing) && seen.iter().any(|p| p.phase == Phase::Sampling));
}

fn heap_names(r: &Report) -> Vec<(String, bool, bool, usize)> {
    heaps(r).iter().map(|h| (h.folder.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"), h.direct, h.whole, h.items.len())).collect()
}

#[test]
fn missing_files_come_in_heaps_by_folder() {
    let l = lab();
    // A chat export that never moved: one line, however deep it goes.
    for i in 0..300u32 {
        put(&l.old, &format!("Chat export/media/{}/file{i}.jpg", i % 7), &stuff(2000 + i as usize, 1));
    }
    put(&l.old, "Chat export/result.json", &stuff(900_000, 2));
    // Files right in the old place.
    for i in 0..5u8 {
        put(&l.old, &format!("loose{i}.txt"), &stuff(100 + i as usize, 3));
    }
    // A big folder that mostly moved: only a few stragglers in two corners.
    for i in 0..200u32 {
        let body = stuff(5000 + i as usize, 4);
        put(&l.old, &format!("Documents/work/{}/d{i}.pdf", i % 4), &body);
        if i % 50 != 0 {
            put(&l.new, &format!("Docs/d{i}.pdf"), &body);
        }
    }
    let r = run(&l);
    assert_eq!(r.only_old.len(), 301 + 5 + 4);
    let h = heap_names(&r);
    assert_eq!(h, vec![("Chat export".to_string(), false, true, 301), ("Documents/work".to_string(), false, false, 4), ("".to_string(), true, false, 5)], "{h:?}");
    let all: usize = heaps(&r).iter().map(|h| h.items.len()).sum();
    assert_eq!(all, r.only_old.len(), "every missing file is in exactly one heap");
}

#[test]
fn a_big_folder_with_losses_in_several_places_is_split_but_not_into_dust() {
    let l = lab();
    for (dir, missing) in [("Photos/2019", 30u32), ("Photos/2020", 40), ("Photos/2021", 0)] {
        for i in 0..100u32 {
            let body = stuff(3000 + i as usize, dir.as_bytes()[10]);
            put(&l.old, &format!("{dir}/img{i}.jpg"), &body);
            if i >= missing {
                put(&l.new, &format!("lib/{}-{i}.jpg", &dir[7..]), &body);
            }
        }
    }
    let r = run(&l);
    let h = heap_names(&r);
    assert_eq!(h.len(), 2, "{h:?}");
    assert!(h.contains(&("Photos/2019".to_string(), false, false, 30)) && h.contains(&("Photos/2020".to_string(), false, false, 40)));
    // Twenty folders with a couple of losses each would be dust: the parent stays one heap.
    let l = lab();
    for d in 0..20u32 {
        for i in 0..10u32 {
            let body = stuff(1000 + (d * 10 + i) as usize, 9);
            put(&l.old, &format!("Projects/p{d}/f{i}.txt"), &body);
            if i >= 2 {
                put(&l.new, &format!("all/{d}-{i}.txt"), &body);
            }
        }
    }
    assert_eq!(heap_names(&run(&l)), vec![("Projects".to_string(), false, false, 40)]);
}

#[test]
fn only_the_chosen_heaps_are_collected() {
    let l = lab();
    put(&l.old, "keep/a.txt", b"wanted one");
    put(&l.old, "keep/b.txt", b"wanted two!");
    put(&l.old, "junk I do not need/c.txt", b"not wanted at all");
    let r = run(&l);
    let hs = heaps(&r);
    let chosen: Vec<&Missing> = hs.iter().filter(|h| h.folder.ends_with("keep")).flat_map(|h| h.items.iter().map(|&i| &r.only_old[i])).collect();
    let c = collect_items(&r, &chosen, &l.out, &CollectOptions::default(), &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert_eq!(c.copied.len(), 2);
    let got: Vec<_> = snapshot(&l.got()).into_iter().map(|f| f.0.strip_prefix(l.got()).unwrap().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")).collect();
    assert_eq!(got, vec!["keep/a.txt", "keep/b.txt"]);
}

// File times move in steps (milliseconds on older kernels, a second on HFS+, two on FAT). A file touched a moment
// before the check may be changed again within the same step, and its stamp would not move. So the check gives
// such a file time to rest and looks at it once more, before it trusts the stamp.

#[test]
fn a_file_touched_a_moment_ago_is_given_time_and_a_change_meanwhile_is_seen() {
    let l = lab();
    put(&l.new, "a.bin", &stuff(9000, 61));
    put(&l.new, "b.bin", &stuff(7000, 62));
    put(&l.old, "b.bin", &stuff(7000, 62));
    let a = put(&l.old, "a.bin", &stuff(9000, 61));
    let a2 = a.clone();
    // Same size, other content, three quarters of a second after the check has started.
    let hand = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(750));
        fs::write(&a2, stuff(9000, 63)).unwrap();
    });
    let began = std::time::Instant::now();
    let r = run(&l);
    hand.join().unwrap();
    assert!(began.elapsed() >= std::time::Duration::from_millis(900), "the check did not wait for files touched just now");
    // Never found. Where the disk shows the change (fine file times), the file is "changed during the check". Where
    // the change fell into the same step of the disk's times and cannot be seen, the file was read after the wait,
    // as it is now, and is honestly only in the old place.
    assert_eq!(r.matched, 1);
    let changed: Vec<_> = r.not_checked.iter().map(|p| (p.kind, p.path.clone())).collect();
    if changed.is_empty() {
        assert_eq!(names(&r, &l), vec!["a.bin".to_string()]);
    } else {
        assert_eq!(changed, vec![(ProblemKind::Changed, a)]);
        assert!(r.only_old.is_empty());
    }
    accounted(&r);
}

#[test]
fn a_twin_touched_a_moment_ago_and_changed_meanwhile_is_no_twin() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 64));
    let twin = put(&l.new, "a.bin", &stuff(9000, 64));
    let t = twin.clone();
    let hand = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(750));
        fs::write(&t, stuff(9000, 65)).unwrap();
    });
    let r = run(&l);
    hand.join().unwrap();
    assert_eq!((r.matched, names(&r, &l)), (0, vec!["a.bin".to_string()]));
    // Seen as changed where the disk shows it; read as it is now where the change fell into the same step of times.
    let changed: Vec<_> = r.new_problems.iter().map(|p| (p.kind, p.path.clone())).collect();
    assert!(changed.is_empty() || changed == vec![(ProblemKind::Changed, twin)], "{changed:?}");
}

#[test]
fn files_that_have_rested_are_not_waited_for() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 66));
    put(&l.new, "a.bin", &stuff(9000, 66));
    std::thread::sleep(std::time::Duration::from_millis(3200));
    let began = std::time::Instant::now();
    let r = run(&l);
    assert!(began.elapsed() < std::time::Duration::from_secs(2), "the check waited though no file was touched lately");
    assert_eq!(r.matched, 1);
}

#[test]
fn the_wait_for_files_touched_a_moment_ago_can_be_cancelled() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 67));
    let cancel = Arc::new(AtomicBool::new(false));
    let c = cancel.clone();
    let hand = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(500));
        c.store(true, Ordering::SeqCst);
    });
    let began = std::time::Instant::now();
    let r = check(&l.old, &l.new, &CheckOptions::default(), &cancel, &mut |_| {});
    hand.join().unwrap();
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(began.elapsed() < std::time::Duration::from_secs(2));
}

// ---------------------------------------------------------------------------------------------------------------
// When is a stamp believed? Not when it is fresh, and not when the clock went back.
// `shift_wall_for_tests` moves only what this thread reads from the wall clock; the files are untouched.

const SEC: i128 = 1_000_000_000;

/// Runs `f` with the wall clock of this thread set right again afterwards, whatever happens.
fn with_clock<T>(f: impl FnOnce() -> T) -> T {
    struct Back;
    impl Drop for Back {
        fn drop(&mut self) {
            shift_wall_for_tests(0);
        }
    }
    let _back = Back;
    f()
}

fn rested() {
    std::thread::sleep(std::time::Duration::from_millis(3200));
}

#[test]
fn a_clock_set_back_during_the_check_means_nothing_is_found() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 70));
    put(&l.new, "a.bin", &stuff(9000, 70));
    put(&l.old, "lone.bin", &stuff(500, 71));
    rested();
    let opts = CheckOptions {
        read_hook: Some(Box::new(|_| {
            shift_wall_for_tests(-6 * SEC);
            None
        })),
    };
    let r = with_clock(|| check(&l.old, &l.new, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap());
    assert!(r.clock_back);
    assert_eq!((r.matched, r.unsure), (0, 1));
    // not found is the answer: both files are in the list, none is "not checked"
    assert_eq!(names(&r, &l), vec!["a.bin".to_string(), "lone.bin".to_string()]);
    accounted(&r);
}

#[test]
fn a_clock_set_back_for_a_moment_and_put_right_again_is_still_seen() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(300_000, 72));
    put(&l.new, "a.bin", &stuff(300_000, 72));
    rested();
    let calls = AtomicU64::new(0);
    let opts = CheckOptions {
        read_hook: Some(Box::new(move |_| {
            // back before the first file is read, right again before the third
            match calls.fetch_add(1, Ordering::SeqCst) {
                0 => shift_wall_for_tests(-6 * SEC),
                2 => shift_wall_for_tests(0),
                _ => {}
            }
            None
        })),
    };
    let r = with_clock(|| check(&l.old, &l.new, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap());
    assert!(r.clock_back);
    assert_eq!(r.matched, 0);
}

#[test]
fn a_sleeping_laptop_or_a_small_correction_of_the_clock_is_no_alarm() {
    for shift in [8 * 3600 * SEC, -SEC / 3, SEC / 3] {
        let l = lab();
        put(&l.old, "a.bin", &stuff(9000, 73));
        put(&l.new, "a.bin", &stuff(9000, 73));
        rested();
        let opts = CheckOptions {
            read_hook: Some(Box::new(move |_| {
                shift_wall_for_tests(shift);
                None
            })),
        };
        let r = with_clock(|| check(&l.old, &l.new, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap());
        assert!(!r.clock_back, "alarm at a shift of {shift} ns");
        assert_eq!((r.matched, r.unsure), (1, 0), "shift of {shift} ns");
    }
}

#[test]
fn a_twin_dated_a_few_seconds_ahead_of_the_clock_is_not_believed() {
    // Its date is too far ahead to be waited for and near enough for the clock to reach it: a change made when the
    // clock gets there would not move the stamp. So it is no twin, and the old file is listed, with the reason counted.
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 74));
    let twin = put(&l.new, "a.bin", &stuff(9000, 74));
    File::options().write(true).open(&twin).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
    let r = run(&l);
    assert_eq!((r.matched, r.unsure, r.clock_back), (0, 1, false));
    assert_eq!(names(&r, &l), vec!["a.bin".to_string()]);
    // dated a day ahead, the clock does not get near it: believed
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 75));
    let twin = put(&l.new, "a.bin", &stuff(9000, 75));
    File::options().write(true).open(&twin).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(86_400)).unwrap();
    let r = run(&l);
    assert_eq!((r.matched, r.unsure), (1, 0));
}

#[test]
fn the_wait_is_said_by_the_check_that_shows_it_and_only_by_that_one() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 76));
    let mut phases = Vec::new();
    check_shown(&l.old, &l.new, &CheckOptions::default(), &AtomicBool::new(false), &mut |p| phases.push(p.phase)).unwrap();
    phases.dedup();
    assert_eq!(phases[..3], [Phase::Listing, Phase::Waiting, Phase::Sampling]);
    put(&l.old, "b.bin", &stuff(9000, 77));
    let mut phases = Vec::new();
    check(&l.old, &l.new, &CheckOptions::default(), &AtomicBool::new(false), &mut |p| phases.push(p.phase)).unwrap();
    assert!(!phases.contains(&Phase::Waiting));
}

/// What the collection's folder holds under real names, when it has one file "a.bin".
fn copy_of_a(l: &Lab) -> PathBuf {
    fs::read_dir(&l.out).unwrap().next().unwrap().unwrap().path().join("a.bin")
}

#[test]
fn every_copy_is_read_once_more_after_it_has_its_name_and_has_rested() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(1_500_000, 78));
    put(&l.old, "b.bin", &stuff(700_000, 79));
    let r = run(&l);
    let named = Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
    let (n2, out) = (named.clone(), l.out.clone());
    let reads = Arc::new(AtomicU64::new(0));
    let r2 = reads.clone();
    let opts = CollectOptions {
        reread_hook: Some(Box::new(move |copy| {
            // Both copies have their real names by now, and they have rested. The rest is three seconds by the times
            // the disk shows; a disk that rounds its times down by up to two seconds leaves at least one real second.
            let dir = fs::read_dir(&out).unwrap().next().unwrap().unwrap().path();
            assert!(dir.join("a.bin").is_file() && dir.join("b.bin").is_file());
            assert!(copy.ends_with("a.bin") || copy.ends_with("b.bin"));
            assert!(n2.lock().unwrap().unwrap().elapsed() >= std::time::Duration::from_millis(900), "the copies had not rested");
            r2.fetch_add(1, Ordering::SeqCst);
        })),
        ..Default::default()
    };
    let mut phases = Vec::new();
    let c = collect(&r, &l.out, &opts, &AtomicBool::new(false), &mut |p| {
        if p.phase == Phase::Copying && p.files_done == 2 {
            *named.lock().unwrap() = Some(std::time::Instant::now());
        }
        phases.push(p.phase);
    })
    .unwrap();
    phases.dedup();
    assert_eq!(phases, [Phase::Copying, Phase::Waiting, Phase::Rereading]);
    // 1.5 MB is two blocks, 0.7 MB is one
    assert_eq!(reads.load(Ordering::SeqCst), 3);
    assert!(c.finished && c.copied.len() == 2 && !c.clock_back);
}

#[test]
fn a_copy_changed_after_it_got_its_name_with_its_date_put_back_is_not_counted() {
    // What a sync program does: it rewrites the file and restores the date. On a disk with coarse file times the
    // stamp stays as it was; only reading the bytes again, after the stamp has rested, shows it.
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 80));
    let r = run(&l);
    let mut done = false;
    let c = collect(&r, &l.out, &CollectOptions::default(), &AtomicBool::new(false), &mut |p| {
        if p.phase == Phase::Copying && p.files_done == 1 && !done {
            done = true;
            let copy = copy_of_a(&l);
            let date = fs::metadata(&copy).unwrap().modified().unwrap();
            let mut f = File::options().write(true).open(&copy).unwrap();
            f.write_all(b"X").unwrap();
            f.set_modified(date).unwrap();
        }
    })
    .unwrap();
    assert!(done);
    assert!(!c.finished && c.copied.is_empty() && c.failed.len() == 1, "{c:?}");
    assert!(c.folder.to_string_lossy().ends_with(UNFINISHED));
}

#[test]
fn a_copy_changed_while_it_is_read_the_last_time_is_not_counted() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(2_500_000, 81));
    let r = run(&l);
    let done = AtomicBool::new(false);
    let opts = CollectOptions {
        reread_hook: Some(Box::new(move |copy| {
            if !done.swap(true, Ordering::SeqCst) {
                File::options().write(true).open(copy).unwrap().write_all(b"X").unwrap();
            }
        })),
        ..Default::default()
    };
    let c = collect(&r, &l.out, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(!c.finished && c.copied.is_empty() && c.failed.len() == 1, "{c:?}");
}

#[test]
fn stop_works_while_the_copies_rest_and_while_they_are_read_again() {
    for at in [Phase::Waiting, Phase::Rereading] {
        let l = lab();
        put(&l.old, "a.bin", &stuff(40_000_000, 82));
        let r = run(&l);
        let cancel = AtomicBool::new(false);
        let mut when = None;
        let c = collect(&r, &l.out, &CollectOptions::default(), &cancel, &mut |p| {
            if p.phase == at && when.is_none() {
                cancel.store(true, Ordering::SeqCst);
                when = Some(std::time::Instant::now());
            }
        })
        .unwrap();
        assert!(when.unwrap().elapsed() < std::time::Duration::from_secs(1), "stopping at {at:?} took long");
        assert!(c.stopped && !c.finished, "{at:?}: {c:?}");
        assert!(c.folder.to_string_lossy().ends_with(UNFINISHED));
    }
}

#[test]
fn a_clock_set_back_during_the_collection_means_nothing_is_counted() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 83));
    let r = run(&l);
    let opts = CollectOptions {
        write_hook: Some(Box::new(|_| shift_wall_for_tests(-6 * SEC))),
        ..Default::default()
    };
    let c = with_clock(|| collect(&r, &l.out, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap());
    assert!(c.clock_back && !c.finished && c.copied.is_empty(), "{c:?}");
    assert_eq!(c.failed.len() + c.changed.len(), 1);
    assert!(c.folder.to_string_lossy().ends_with(UNFINISHED));
}

#[test]
fn an_old_file_whose_stamp_has_not_rested_by_this_clock_is_waited_for_before_it_is_copied() {
    // The clock was set back between the check and the collection: by the clock as it is now, the file was touched
    // a moment ago, and a change during the copying might not move its stamp. So the copying waits first.
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 84));
    let r = run(&l);
    let wrote = Arc::new(AtomicBool::new(false));
    let w = wrote.clone();
    let opts = CollectOptions { write_hook: Some(Box::new(move |_| w.store(true, Ordering::SeqCst))), ..Default::default() };
    let mut waited_first = false;
    let began = std::time::Instant::now();
    let c = with_clock(|| {
        shift_wall_for_tests(-2 * SEC);
        collect(&r, &l.out, &opts, &AtomicBool::new(false), &mut |p| {
            if p.phase == Phase::Waiting && !wrote.load(Ordering::SeqCst) {
                waited_first = true;
            }
        })
        .unwrap()
    });
    assert!(waited_first, "the old file was read before its stamp had rested");
    assert!(began.elapsed() >= std::time::Duration::from_millis(1500));
    assert!(c.finished && c.copied.len() == 1 && !c.clock_back, "{c:?}");
}

fn dated_ahead(p: &Path, secs: u64) {
    File::options().write(true).open(p).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(secs)).unwrap();
}

#[test]
fn an_old_file_whose_date_the_clock_reaches_during_the_copying_is_not_copied() {
    // Its date lies ahead of the clock, too far to be waited for. While the clock is still short of it, a change
    // moves the stamp; once the clock gets there, a change made in that very step would not. The copying took long
    // enough for the clock to get there, so the stamp proves nothing and the file is said to be unproven.
    let l = lab();
    // (longer than two samples and alone in its size: the check did not read it whole, so no hash can vouch for it)
    let a = put(&l.old, "a.bin", &stuff(300_000, 85));
    dated_ahead(&a, 12);
    let r = run(&l);
    assert_eq!(names(&r, &l), vec!["a.bin".to_string()]);
    let opts = CollectOptions { write_hook: Some(Box::new(|_| std::thread::sleep(std::time::Duration::from_millis(6500)))), ..Default::default() };
    let c = collect(&r, &l.out, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(c.copied.is_empty() && c.changed.len() == 1, "{c:?}");
}

#[test]
fn a_copy_whose_date_the_clock_reaches_before_the_end_is_not_counted() {
    // The copy carries the date of the old file. Eight seconds ahead: the clock is near it by the time the copies
    // have rested and are read again, and from then on a change in that step would leave the stamp as it is.
    let l = lab();
    let a = put(&l.old, "a.bin", &stuff(9000, 86));
    dated_ahead(&a, 8);
    let r = run(&l);
    let c = gather(&l, &r);
    assert!(!c.finished && c.copied.is_empty() && c.failed.len() == 1, "{c:?}");
    assert!(c.failed[0].detail.contains("too close to this computer's clock"), "{c:?}");
    // said before the folder got its name: it still says "not finished"
    assert!(c.folder.to_string_lossy().ends_with(UNFINISHED), "{c:?}");
    // a day ahead, the clock does not get near it
    let l = lab();
    let a = put(&l.old, "a.bin", &stuff(9000, 87));
    dated_ahead(&a, 86_400);
    let r = run(&l);
    let c = gather(&l, &r);
    assert!(c.finished && c.copied.len() == 1, "{c:?}");
}

#[test]
fn a_copy_whose_date_the_clock_reaches_after_the_last_reading_is_not_counted() {
    // Twelve seconds ahead: at the last reading the date is still safely ahead of the clock. Then the disk takes its
    // time over the folder, and at the very last look the clock is near the date: the stamp proves nothing any more.
    let l = lab();
    let a = put(&l.old, "a.bin", &stuff(9000, 88));
    dated_ahead(&a, 12);
    let r = run(&l);
    let read = Arc::new(AtomicBool::new(false));
    let r2 = read.clone();
    let opts = CollectOptions {
        reread_hook: Some(Box::new(move |_| r2.store(true, Ordering::SeqCst))),
        flush_hook: Some(Box::new(move || {
            if read.swap(false, Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(4500));
            }
            None
        })),
        ..Default::default()
    };
    let c = collect(&r, &l.out, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
    assert!(!c.finished && c.late && c.copied.is_empty() && c.failed.len() == 1, "{c:?}");
    assert!(c.failed[0].detail.contains("too close to this computer's clock"), "{c:?}");
}

#[test]
fn a_clock_set_back_during_the_very_last_look_means_nothing_is_counted() {
    // The first copy has had its last look and would be counted; then, before the second is looked at, the clock is
    // set back. The folder has its real name by then. Neither copy is counted, and the collection is not finished.
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 89));
    put(&l.old, "b.bin", &stuff(7000, 90));
    let r = run(&l);
    let looks = AtomicU64::new(0);
    let opts = CollectOptions {
        last_look_hook: Some(Box::new(move |_| {
            if looks.fetch_add(1, Ordering::SeqCst) == 1 {
                shift_wall_for_tests(-6 * SEC);
            }
        })),
        ..Default::default()
    };
    let c = with_clock(|| collect(&r, &l.out, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap());
    assert!(c.clock_back && !c.finished && c.copied.is_empty() && c.bytes == 0, "{c:?}");
    assert_eq!(c.failed.len(), 2, "{c:?}");
    assert!(c.failed.iter().all(|p| p.detail.contains("clock")), "{c:?}");
    // it happened after the folder got its name: the folder is the finished-looking one, and the answer says no
    assert_eq!(c.folder, l.got());
}

#[test]
fn what_is_true_of_one_twin_does_not_vouch_for_another() {
    // Two files in the new place hold what the old file holds. One has rested, and is rewritten while the old place
    // is looked at again. The other is not touched, but its date is too close to the clock to be believed. Each fails
    // one question and passes the other; no single file passes both, so nothing is found.
    let pair = |spoil: bool| {
        let l = lab();
        put(&l.old, "m.bin", &stuff(9000, 91));
        let z = put(&l.new, "z.bin", &stuff(9000, 91));
        rested();
        let y = put(&l.new, "y.bin", &stuff(9000, 91));
        dated_ahead(&y, 5);
        let mut done = false;
        let r = check(&l.old, &l.new, &CheckOptions::default(), &AtomicBool::new(false), &mut |p| {
            if p.phase == Phase::Confirming && !done {
                done = true;
                if spoil {
                    fs::write(&z, stuff(9000, 92)).unwrap();
                }
            }
        })
        .unwrap();
        assert!(done && !r.clock_back);
        accounted(&r);
        (r.matched, r.unsure, r.only_old.len())
    };
    assert_eq!(pair(true), (0, 1, 1));
    // with the rested one left alone, it is a twin by itself: one whole candidate is enough
    assert_eq!(pair(false), (1, 0, 0));
}

#[test]
fn a_copy_that_stop_left_without_its_last_reading_is_listed_apart_and_not_counted() {
    // stopped while the copies rest: the copy is written and named, and nobody has read it since
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 93));
    let r = run(&l);
    let cancel = AtomicBool::new(false);
    let c = collect(&r, &l.out, &CollectOptions::default(), &cancel, &mut |p| {
        if p.phase == Phase::Waiting {
            cancel.store(true, Ordering::SeqCst);
        }
    })
    .unwrap();
    assert!(c.stopped && !c.finished && c.copied.is_empty() && c.bytes == 0 && c.failed.is_empty(), "{c:?}");
    assert_eq!(c.unproven, vec![(l.old.join("a.bin"), c.folder.join("a.bin"))]);
    assert!(c.folder.to_string_lossy().ends_with(UNFINISHED));
    // stopped in the last reading, after the first copy was read to the end and before the second was: the first is
    // counted, the second is not
    let l = lab();
    put(&l.old, "a.bin", &stuff(9000, 94));
    put(&l.old, "b.bin", &stuff(3_000_000, 95));
    let r = run(&l);
    let cancel = AtomicBool::new(false);
    let c = collect(&r, &l.out, &CollectOptions::default(), &cancel, &mut |p| {
        if p.phase == Phase::Rereading && p.files_done == 1 {
            cancel.store(true, Ordering::SeqCst);
        }
    })
    .unwrap();
    assert!(c.stopped && !c.finished && c.failed.is_empty(), "{c:?}");
    assert_eq!((c.copied.clone(), c.bytes), (vec![(l.old.join("a.bin"), c.folder.join("a.bin"))], 9000), "{c:?}");
    assert_eq!(c.unproven, vec![(l.old.join("b.bin"), c.folder.join("b.bin"))]);
    assert!(c.folder.to_string_lossy().ends_with(UNFINISHED));
}
