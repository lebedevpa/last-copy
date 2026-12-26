//! Tests named after findings of the review rounds: in each round an independent reviewer tried to make the program
//! lose data or report a false success (q01, q02, ... are the findings' numbers). Not every finding has a test here:
//! part of the reviewer's own scenarios lives outside this repository, and two known findings were left as they are
//! (see docs/how-it-works.md, "Known limits"). After the second round, going on from an interrupted check or
//! collection was removed altogether; the tests about it now show that the thing they attacked is gone.
use lastcopy_core::*;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

struct Lab {
    _tmp: TempDir,
    root: PathBuf,
    old: PathBuf,
    new: PathBuf,
    /// The folder the person picks for collecting. The program makes its own folder inside it.
    out: PathBuf,
}

impl Lab {
    fn got(&self) -> PathBuf {
        self.out.join(FOLDER)
    }
}

fn lab() -> Lab {
    let tmp = tempfile::Builder::new().prefix("lastcopy-adv-").tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let (old, new) = (root.join("old"), root.join("new"));
    fs::create_dir_all(&old).unwrap();
    fs::create_dir_all(&new).unwrap();
    fs::create_dir_all(root.join("picked")).unwrap();
    Lab { old, new, out: root.join("picked"), root, _tmp: tmp }
}

fn put(root: &Path, rel: &str, content: &[u8]) -> PathBuf {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, content).unwrap();
    p
}

fn stuff(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u64).wrapping_mul(2654435761).to_le_bytes()[(i % 7) + 1] ^ seed).collect()
}

fn no() -> AtomicBool {
    AtomicBool::new(false)
}

fn run(l: &Lab) -> Report {
    check(&l.old, &l.new, &CheckOptions::default(), &no(), &mut |_| {}).unwrap()
}

fn gather(l: &Lab, r: &Report) -> Collected {
    collect(r, &l.out, &CollectOptions::default(), &no(), &mut |_| {}).unwrap()
}

fn names(r: &Report, l: &Lab) -> Vec<String> {
    r.only_old.iter().map(|m| m.paths[0].strip_prefix(&l.old).unwrap().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")).collect()
}

/// Every file under `root`: relative path and content. Links are listed with their target as content.
fn tree(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut v = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let m = fs::symlink_metadata(e.path()).unwrap();
            let rel = e.path().strip_prefix(root).unwrap().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_symlink() {
                v.push((rel, fs::read_link(e.path()).unwrap().as_os_str().as_encoded_bytes().to_vec()));
            } else {
                v.push((rel, fs::read(e.path()).unwrap_or_default()));
            }
        }
    }
    v.sort();
    v
}

/// What a collection folder holds.
fn kept(root: &Path) -> Vec<(String, Vec<u8>)> {
    tree(root)
}

/// Stops a collection right after its first finished file, the way the Stop button would.
fn stop_after_first(r: &Report, parent: &Path) -> Collected {
    let cancel = Arc::new(AtomicBool::new(false));
    let (c2, first) = (cancel.clone(), Mutex::new(None::<PathBuf>));
    let opts = CollectOptions {
        write_hook: Some(Box::new(move |tmp| {
            let mut f = first.lock().unwrap();
            match &*f {
                None => *f = Some(tmp.to_path_buf()),
                Some(p) if p != tmp => c2.store(true, Ordering::SeqCst),
                _ => {}
            }
        })),
        ..Default::default()
    };
    let c = collect(r, parent, &opts, &cancel, &mut |_| {}).unwrap();
    assert!(c.stopped && !c.finished);
    c
}

fn writing(f: impl Fn(&Path) + Send + Sync + 'static) -> CollectOptions {
    CollectOptions { write_hook: Some(Box::new(f)), ..Default::default() }
}

// ------------------------------------------------------------------ where the program itself lost or changed files

#[test]
fn q19_q13_q31_what_lies_in_the_picked_folder_is_never_touched() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(2_000_000, 1));
    put(&l.old, "b.bin", &stuff(2_000_000, 2));
    fs::hard_link(l.old.join("a.bin"), l.out.join("linked to the old a.bin")).unwrap();
    let r = run(&l);
    let left = stop_after_first(&r, &l.out);
    // Things that used to be dangerous to find in a collection folder: a file with our old list's name, files that
    // end like our unfinished copies, an old place kept inside an interrupted collection, a hard link to an old file.
    put(&l.out, ".last-copy-progress", b"last-copy-progress 2\nmy own notes\n");
    put(&l.out, "mine/keep.last-copy-partial", b"mine");
    put(&left.folder, "my.last-copy-partial", b"the only copy of this");
    let (before_out, before_old) = (tree(&l.out), tree(&l.old));
    let c = gather(&l, &r);
    assert!(c.finished);
    assert_eq!(c.folder, l.out.join("Only on the old disk 2"), "a new folder of its own, next to the interrupted one");
    assert_eq!(kept(&c.folder).len(), 2);
    let after = tree(&l.out);
    for f in &before_out {
        assert!(after.contains(f), "{} is gone or changed", f.0);
    }
    assert_eq!(tree(&l.old), before_old);
    // and an old place that lies inside an interrupted collection is just an old place
    let old2 = left.folder.join("kept here");
    let only = put(&old2, "my.last-copy-partial", b"the only copy of this too");
    put(&old2, "photo.jpg", b"a whole photo");
    let r2 = check(&old2, &l.new, &CheckOptions::default(), &no(), &mut |_| {}).unwrap();
    // Since the fourth review round: inside an interrupted collection a name that ends like our unfinished pieces is taken
    // for one. It is not carried over as a file, and it is not passed over in silence: it is counted on its own line.
    assert_eq!(r2.skipped.get(&SkipReason::Partial), Some(&(1, 25)));
    let c2 = collect(&r2, &l.out, &CollectOptions::default(), &no(), &mut |_| {}).unwrap();
    assert_eq!((c2.copied.len(), c2.folder.clone()), (1, l.out.join("Only on the old disk 3")));
    assert_eq!(fs::read(&only).unwrap(), b"the only copy of this too");
}

#[test]
fn q07_q36_files_named_like_our_unfinished_copies_are_collected_like_any_other() {
    let l = lab();
    put(&l.old, "x", &stuff(9_000, 3));
    put(&l.old, "x.last-copy-partial", &stuff(9_100, 4));
    put(&l.old, "x.last-copy-partial.last-copy-partial", &stuff(9_200, 5));
    let c = gather(&l, &run(&l));
    assert_eq!((c.copied.len(), c.failed.len()), (3, 0));
    assert_eq!(kept(&l.got()), vec![("x".to_string(), stuff(9_000, 3)), ("x.last-copy-partial".to_string(), stuff(9_100, 4)), ("x.last-copy-partial.last-copy-partial".to_string(), stuff(9_200, 5))]);
}

#[cfg(unix)] // Unix symlink fixture; Windows reparse points are checked separately without privileges.
#[test]
fn q20_a_link_planted_in_the_collection_folder_cannot_lead_writes_into_the_old_place() {
    let l = lab();
    put(&l.old, "b1.bin", &stuff(1_500_000, 5));
    put(&l.old, "set/a.txt", b"inside set");
    let r = run(&l);
    let before = tree(&l.old);
    let (old, done) = (l.old.clone(), AtomicBool::new(false));
    // while the first file is being written, someone puts a link named "set" into our folder
    let c = collect(&r, &l.out, &writing(move |tmp| {
        if !done.swap(true, Ordering::SeqCst) {
            std::os::unix::fs::symlink(&old, tmp.parent().unwrap().join("set")).unwrap();
        }
    }), &no(), &mut |_| {}).unwrap();
    assert_eq!(tree(&l.old), before, "something was written into the old place");
    assert_eq!((c.copied.len(), c.failed.len()), (1, 1));
    assert!(c.failed[0].path.ends_with("set/a.txt"));
}

#[test]
fn q09_q30_q44_q46_a_check_has_no_notes_and_writes_nothing() {
    let l = lab();
    put(&l.old, "a.txt", b"alpha");
    put(&l.old, "big.bin", &stuff(400_000, 6));
    put(&l.new, "big.bin", &stuff(400_000, 6));
    // files that an older version would have taken for its notes, or deleted at the end
    put(&l.old, "unfinished-check", b"last-copy-check 1 unrelated text\nmine\n");
    put(&l.root, "state/unfinished-check", b"last-copy-check 1 unrelated text\n");
    let before = tree(&l.root);
    let cancel = AtomicBool::new(false);
    let stopped = check(&l.old, &l.new, &CheckOptions::default(), &cancel, &mut |p| {
        if p.phase == Phase::Reading {
            cancel.store(true, Ordering::SeqCst);
        }
    });
    assert!(matches!(stopped, Err(Error::Cancelled)));
    assert_eq!(tree(&l.root), before);
    let r = run(&l);
    assert_eq!(r.matched, 1);
    assert_eq!(tree(&l.root), before, "a finished check left something behind or took something away");
}

#[test]
fn q14_a_file_that_appears_under_the_final_name_is_not_overwritten() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(1_200_000, 7));
    let r = run(&l);
    let c = collect(&r, &l.out, &writing(|tmp| {
        let fin = tmp.with_file_name("a.bin");
        if !fin.exists() {
            fs::write(fin, b"somebody put this here meanwhile").unwrap();
        }
    }), &no(), &mut |_| {}).unwrap();
    assert_eq!(c.copied.len(), 1);
    assert_eq!(kept(&c.folder), vec![("a (2).bin".to_string(), stuff(1_200_000, 7)), ("a.bin".to_string(), b"somebody put this here meanwhile".to_vec())]);
}

// ------------------------------------------------------------------ false success of a collection

fn two_folders(l: &Lab) -> Report {
    put(&l.old, "A/a.bin", &stuff(1_500_000, 8));
    put(&l.old, "B/b.bin", &stuff(1_500_000, 9));
    run(l)
}

#[test]
fn q06_q27_q37_q39_q40_q41_q45_every_collection_starts_from_nothing() {
    let l = lab();
    let r = two_folders(&l);
    let first = gather(&l, &r);
    assert_eq!((first.finished, first.copied.len()), (true, 2));
    // whatever happens to that folder afterwards, the next collection does not look at it, count it or add to it
    fs::remove_file(first.folder.join("A/a.bin")).unwrap();
    let state = tree(&first.folder);
    let only_a: Vec<&Missing> = r.only_old.iter().filter(|m| m.paths[0].ends_with("A/a.bin")).collect();
    let second = collect_items(&r, &only_a, &l.out, &CollectOptions::default(), &no(), &mut |_| {}).unwrap();
    assert_eq!((second.finished, second.copied.len()), (true, 1));
    assert_eq!(second.folder, l.out.join("Only on the old disk 2"));
    assert_eq!(kept(&second.folder), vec![("A/a.bin".to_string(), stuff(1_500_000, 8))]);
    assert_eq!(tree(&first.folder), state);
    // a copy in a collection folder is a plain copy: the new place may hold it and it is a twin like any other
    let r2 = check(&l.old, &l.out, &CheckOptions::default(), &no(), &mut |_| {}).unwrap();
    assert_eq!((r2.matched, r2.only_old.len()), (2, 0));
}

#[test]
fn q04_a_file_emptied_after_the_check_is_not_a_success() {
    let l = lab();
    let p = put(&l.old, "report.bin", &stuff(131_073, 10));
    let r = run(&l);
    assert!(r.only_old[0].hash.is_none(), "the trap needs a file that was never read to the end");
    fs::write(&p, b"").unwrap();
    let c = gather(&l, &r);
    assert_eq!((c.copied.len(), c.bytes), (0, 0));
    assert_eq!(c.changed.iter().map(|p| p.path.clone()).collect::<Vec<_>>(), vec![p]);
    assert_eq!(kept(&l.out.join(FOLDER)), vec![]);
}

#[test]
fn q18_a_file_that_grew_after_the_check_is_not_copied_past_the_free_space() {
    let l = lab();
    let p = put(&l.old, "report.bin", &stuff(131_073, 11));
    let r = run(&l);
    fs::write(&p, stuff(500_000, 11)).unwrap();
    let tight = CollectOptions { free_space: Some(131_073), ..Default::default() };
    let c = collect(&r, &l.out, &tight, &no(), &mut |_| {}).unwrap();
    assert_eq!((c.copied.len(), c.changed.len()), (0, 1));
    assert_eq!(kept(&l.got()), vec![]);
}

#[cfg(unix)] // Unix symlink fixture; Windows reparse points are checked separately without privileges.
#[test]
fn q24_a_link_put_in_place_of_the_checked_file_is_not_followed() {
    let l = lab();
    let p = put(&l.old, "mine.bin", &stuff(140_000, 12));
    let foreign = put(&l.root, "private/secret.bin", &stuff(140_000, 13));
    let r = run(&l);
    fs::remove_file(&p).unwrap();
    std::os::unix::fs::symlink(&foreign, &p).unwrap();
    let c = gather(&l, &r);
    assert_eq!((c.copied.len(), c.changed.len()), (0, 1));
    assert_eq!(kept(&l.got()), vec![]);
}

#[test]
fn q05_when_one_copy_changed_the_checked_content_is_taken_from_the_other() {
    let l = lab();
    let a = put(&l.old, "a.bin", &stuff(300_000, 14));
    put(&l.old, "b.bin", &stuff(300_000, 14));
    let r = run(&l);
    assert_eq!(r.only_old.len(), 1);
    fs::write(&a, stuff(300_000, 15)).unwrap();
    let c = gather(&l, &r);
    assert_eq!(c.copied.len(), 1);
    assert_eq!(kept(&l.got()), vec![("b.bin".to_string(), stuff(300_000, 14))], "what the check saw is what is collected");
}

const MB: usize = 1024 * 1024;

#[test]
#[cfg_attr(windows, ignore = "Windows blocks writers while reading; tested by pinned_folders")]
fn q08_q35_a_source_that_does_not_stay_put_while_it_is_copied_is_not_a_copy() {
    // q35: after the first megabyte the whole old file is rewritten, its date is put back, and another file is moved
    // onto its name. What we hold is half one version, half the other: a file that never existed.
    let l = lab();
    let p = put(&l.old, "a.bin", &vec![b'A'; 2 * MB]);
    let spare = put(&l.root, "spare.bin", &vec![b'C'; 2 * MB]);
    let r = run(&l);
    assert!(r.only_old[0].hash.is_none());
    let (p2, done) = (p.clone(), AtomicBool::new(false));
    let c = collect(&r, &l.out, &writing(move |_| {
        if !done.swap(true, Ordering::SeqCst) {
            let when = fs::metadata(&p2).unwrap().modified().unwrap();
            let mut f = File::options().write(true).open(&p2).unwrap();
            f.write_all(&vec![b'B'; 2 * MB]).unwrap();
            f.set_modified(when).unwrap();
            drop(f);
            fs::rename(&spare, &p2).unwrap();
        }
    }), &no(), &mut |_| {}).unwrap();
    assert_eq!((c.copied.len(), c.changed.len(), c.failed.len()), (0, 1, 0));
    assert_eq!(kept(&c.folder), vec![], "a mix of two versions was kept");

    // q08: rewritten in place, nothing else: also not a copy
    let l = lab();
    let p = put(&l.old, "a.bin", &stuff(2_500_000, 18));
    let r = run(&l);
    let (p2, done) = (p.clone(), AtomicBool::new(false));
    let c = collect(&r, &l.out, &writing(move |_| {
        if !done.swap(true, Ordering::SeqCst) {
            let mut f = File::options().write(true).open(&p2).unwrap();
            f.seek(SeekFrom::Start(2_400_000)).unwrap();
            f.write_all(b"new tail").unwrap();
        }
    }), &no(), &mut |_| {}).unwrap();
    assert_eq!((c.copied.len(), c.changed.len()), (0, 1));
    assert_eq!(kept(&c.folder), vec![]);

    // but when the check read the content whole, the hash proves the copy whatever happened to the name meanwhile
    let l = lab();
    let p = put(&l.old, "a.bin", &stuff(2_500_000, 16));
    let mut near = stuff(2_500_000, 16);
    near[1_000_000] ^= 1;
    put(&l.old, "almost a.bin", &near); // same size and ends: both are read whole
    let spare = put(&l.root, "spare.bin", &stuff(2_500_000, 17));
    let r = run(&l);
    let (p2, done) = (p.clone(), AtomicBool::new(false));
    let c = collect(&r, &l.out, &writing(move |tmp| {
        if tmp.to_string_lossy().contains("/a.bin") && !done.swap(true, Ordering::SeqCst) {
            fs::rename(&spare, &p2).unwrap();
        }
    }), &no(), &mut |_| {}).unwrap();
    assert_eq!(c.copied.len(), 2);
    assert_eq!(fs::read(c.folder.join("a.bin")).unwrap(), stuff(2_500_000, 16));
}

#[test]
fn q32_a_copy_changed_while_it_is_read_back_is_not_counted() {
    let l = lab();
    put(&l.old, "a.bin", &vec![42u8; 2 * MB]);
    let r = run(&l);
    let done = AtomicBool::new(false);
    let opts = CollectOptions {
        verify_hook: Some(Box::new(move |copy| {
            // the first megabyte has just been read back; its first byte changes on the disk
            if !done.swap(true, Ordering::SeqCst) {
                let mut f = File::options().write(true).open(copy).unwrap();
                f.write_all(&[33]).unwrap();
            }
        })),
        ..Default::default()
    };
    let c = collect(&r, &l.out, &opts, &no(), &mut |_| {}).unwrap();
    assert_eq!((c.copied.len(), c.failed.len()), (0, 1));
    assert!(kept(&c.folder).is_empty(), "the spoiled copy got a real name");
}

#[test]
fn q15_q43_a_finished_copy_damaged_or_moved_away_before_the_end_is_not_counted() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(1_200_000, 19));
    put(&l.old, "b.bin", &stuff(1_200_000, 20));
    let r = run(&l);
    let done = AtomicBool::new(false);
    let c = collect(&r, &l.out, &writing(move |tmp| {
        if tmp.to_string_lossy().contains("b.bin") && !done.swap(true, Ordering::SeqCst) {
            let mut f = File::options().write(true).open(tmp.with_file_name("a.bin")).unwrap();
            f.write_all(b"scribble").unwrap();
        }
    }), &no(), &mut |_| {}).unwrap();
    assert_eq!(c.copied.iter().map(|(s, _)| s.file_name().unwrap().to_owned()).collect::<Vec<_>>(), vec![OsStr::new("b.bin")]);
    assert_eq!(c.failed.len(), 1, "the number on the screen comes from what is really there at the end");
    assert!(!c.finished, "a folder with a file we cannot vouch for is not called finished");

    // q43: while B is written, the finished folder A is carried out of the collection and a link is left in its place
    let l = lab();
    put(&l.old, "A/a.bin", &stuff(1_200_000, 21));
    put(&l.old, "B/b.bin", &stuff(1_200_000, 22));
    let r = run(&l);
    let (away, done) = (l.root.join("carried away"), AtomicBool::new(false));
    let c = collect(&r, &l.out, &writing(move |tmp| {
        if tmp.to_string_lossy().contains("b.bin") && !done.swap(true, Ordering::SeqCst) {
            let a = tmp.parent().unwrap().parent().unwrap().join("A");
            fs::rename(&a, &away).unwrap();
            #[cfg(unix)] // Windows also requires the moved file to disappear from the result.
            std::os::unix::fs::symlink(&away, &a).unwrap();
        }
    }), &no(), &mut |_| {}).unwrap();
    assert_eq!(c.copied.iter().map(|(s, _)| s.file_name().unwrap().to_owned()).collect::<Vec<_>>(), vec![OsStr::new("b.bin")]);
    assert_eq!((c.failed.len(), c.finished), (1, false));
}

// ------------------------------------------------------------------ false match

const BIG: usize = 17 * 1024 * 1024;

#[test]
fn q01_a_file_replaced_under_its_name_while_it_is_read_is_not_matched() {
    let l = lab();
    let a = put(&l.old, "a.bin", &stuff(BIG, 21));
    put(&l.new, "a.bin", &stuff(BIG, 21));
    let spare = put(&l.root, "spare.bin", &stuff(BIG, 22));
    let done = AtomicBool::new(false);
    let r = check(&l.old, &l.new, &CheckOptions::default(), &no(), &mut |p| {
        if p.phase == Phase::Reading && p.bytes_done >= 16 * 1024 * 1024 && !done.swap(true, Ordering::SeqCst) {
            #[cfg(windows)] // An open target may be moved aside but not replaced in one operation.
            fs::rename(&a, spare.with_file_name("retired")).unwrap();
            fs::rename(&spare, &a).unwrap(); // the name now holds other content
        }
    })
    .unwrap();
    assert!(done.load(Ordering::SeqCst));
    assert_eq!(r.matched, 0);
    assert_eq!(r.not_checked.iter().map(|p| (p.kind, p.path.clone())).collect::<Vec<_>>(), vec![(ProblemKind::Changed, a)]);
}

#[test]
#[cfg_attr(windows, ignore = "Windows blocks writers while reading; tested by pinned_folders")]
fn q29_a_byte_changed_with_the_date_put_back_is_not_matched() {
    let l = lab();
    let a = put(&l.old, "a.bin", &stuff(BIG, 23));
    put(&l.new, "a.bin", &stuff(BIG, 23));
    let done = AtomicBool::new(false);
    let r = check(&l.old, &l.new, &CheckOptions::default(), &no(), &mut |p| {
        if p.phase == Phase::Reading && p.bytes_done >= 16 * 1024 * 1024 && !done.swap(true, Ordering::SeqCst) {
            let when = fs::metadata(&a).unwrap().modified().unwrap();
            let mut f = File::options().write(true).open(&a).unwrap();
            f.write_all(b"X").unwrap(); // the first byte was already read
            f.set_modified(when).unwrap();
        }
    })
    .unwrap();
    assert!(done.load(Ordering::SeqCst));
    assert_eq!(r.matched, 0);
    assert_eq!(r.not_checked.iter().map(|p| p.kind).collect::<Vec<_>>(), vec![ProblemKind::Changed]);
}

fn hooked(f: impl Fn(&Path) -> Option<std::io::Error> + Send + Sync + 'static) -> CheckOptions {
    CheckOptions { read_hook: Some(Box::new(f)) }
}

#[test]
fn q02_a_twin_deleted_after_it_was_read_does_not_count() {
    let l = lab();
    put(&l.old, "a.txt", b"the content in question");
    let twin = put(&l.new, "a.txt", b"the content in question");
    put(&l.old, "z.txt", b"zzz");
    let z = put(&l.new, "z.txt", b"zzz");
    let t = twin.clone();
    let r = check(&l.old, &l.new, &hooked(move |p| {
        if p == z {
            let _ = fs::remove_file(&t); // read a moment ago, gone now
        }
        None
    }), &no(), &mut |_| {})
    .unwrap();
    assert_eq!((r.matched, names(&r, &l)), (1, vec!["a.txt".to_string()]));
}

#[test]
fn q23_a_file_that_appears_in_the_old_place_during_the_check_is_shown() {
    let l = lab();
    put(&l.old, "a.txt", b"alpha");
    put(&l.new, "a.txt", b"alpha");
    let extra = l.old.join("extra.txt");
    let (e, done) = (extra.clone(), AtomicBool::new(false));
    let r = check(&l.old, &l.new, &CheckOptions::default(), &no(), &mut |p| {
        if p.phase == Phase::Sampling && !done.swap(true, Ordering::SeqCst) {
            fs::write(&e, b"arrived late").unwrap();
        }
    })
    .unwrap();
    assert_eq!(r.matched, 1);
    assert_eq!(r.not_checked.iter().map(|p| (p.kind, p.path.clone())).collect::<Vec<_>>(), vec![(ProblemKind::Appeared, extra)]);
}

fn same_date(a: &Path, b: &Path) {
    let when = fs::metadata(a).unwrap().modified().unwrap();
    File::options().write(true).open(b).unwrap().set_modified(when).unwrap();
}

#[test]
fn q03_a_file_turned_into_a_hard_link_to_the_old_one_is_not_its_copy() {
    let l = lab();
    let a = put(&l.old, "a.bin", &stuff(9000, 24));
    let b = put(&l.new, "b.bin", &stuff(9000, 25));
    same_date(&a, &b);
    let (a2, b2, done) = (a.clone(), b.clone(), AtomicBool::new(false));
    let r = check(&l.old, &l.new, &hooked(move |p| {
        if p == b2 && !done.swap(true, Ordering::SeqCst) {
            fs::remove_file(&b2).unwrap();
            fs::hard_link(&a2, &b2).unwrap(); // same size, same date, and it IS the old file
        }
        None
    }), &no(), &mut |_| {})
    .unwrap();
    assert_eq!(r.matched, 0, "a file matched itself");
}

#[test]
fn q28_a_hard_link_split_during_the_check_is_not_called_found() {
    let l = lab();
    let a = put(&l.old, "a.bin", &stuff(9000, 26));
    let b = l.old.join("b.bin");
    fs::hard_link(&a, &b).unwrap();
    put(&l.new, "copy.bin", &stuff(9000, 26));
    let (b2, done) = (b.clone(), AtomicBool::new(false));
    let r = check(&l.old, &l.new, &hooked(move |_| {
        if !done.swap(true, Ordering::SeqCst) {
            fs::remove_file(&b2).unwrap();
            fs::write(&b2, stuff(9000, 27)).unwrap(); // b is now a different file
        }
        None
    }), &no(), &mut |_| {})
    .unwrap();
    // b.bin is another file now. a.bin lost a link, which moves its change time: we cannot tell that from an edit,
    // so it is "changed during the check" too. Neither is called found.
    assert_eq!(r.matched, 0);
    assert_eq!(r.not_checked.iter().map(|p| (p.kind, p.path.clone())).collect::<Vec<_>>(), vec![(ProblemKind::Changed, a), (ProblemKind::Changed, b)]);
}

#[cfg(unix)] // chmod fixtures use Unix permission bits; Windows uses a sharing violation test.
#[test]
fn q33_what_the_second_look_cannot_read_is_reported_too() {
    let l = lab();
    put(&l.old, "a.txt", b"alpha");
    put(&l.new, "a.txt", b"alpha");
    let (old, done) = (l.old.clone(), AtomicBool::new(false));
    let r = check(&l.old, &l.new, &CheckOptions::default(), &no(), &mut |p| {
        if p.phase == Phase::Sampling && !done.swap(true, Ordering::SeqCst) {
            put(&old, "closed/thesis.doc", b"arrived late and locked away");
            fs::set_permissions(old.join("closed"), fs::Permissions::from_mode(0o000)).unwrap();
            put(&old, "Documents/.ticket.pdf.icloud", b"");
        }
    })
    .unwrap();
    fs::set_permissions(l.old.join("closed"), fs::Permissions::from_mode(0o755)).unwrap();
    let mut seen: Vec<_> = r.not_checked.iter().map(|p| (p.kind, p.path.strip_prefix(&l.old).unwrap().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"))).collect();
    seen.sort();
    assert_eq!(seen, vec![(ProblemKind::CloudOnly, "Documents/.ticket.pdf.icloud".to_string()), (ProblemKind::FolderUnreadable, "closed".to_string())]);
}

#[cfg(unix)] // Unix symlink fixture; Windows reparse points are checked separately without privileges.
#[test]
fn q42_a_twin_carried_into_the_trash_with_a_link_left_behind_does_not_count() {
    let l = lab();
    put(&l.old, "a.txt", b"the content in question");
    put(&l.new, "box/a.txt", b"the content in question");
    let (new, done) = (l.new.clone(), AtomicBool::new(false));
    let r = check(&l.old, &l.new, &CheckOptions::default(), &no(), &mut |p| {
        if p.phase == Phase::Sampling && p.files_done == p.files_total && !done.swap(true, Ordering::SeqCst) {
            fs::create_dir_all(new.join(".Trash-1000/files")).unwrap();
            fs::rename(new.join("box"), new.join(".Trash-1000/files/box")).unwrap();
            std::os::unix::fs::symlink(new.join(".Trash-1000/files/box"), new.join("box")).unwrap();
        }
    })
    .unwrap();
    assert!(done.load(Ordering::SeqCst));
    assert_eq!((r.matched, names(&r, &l)), (0, vec!["a.txt".to_string()]));
}

#[test]
fn q38_an_interrupted_collection_in_the_new_place_gives_no_twins_and_is_named() {
    let l = lab();
    let archive = vec![7u8; 2 * MB];
    put(&l.old, "archive.bin", &archive);
    put(&l.old, "first half.bin", &archive[..MB]);
    // A collection into the new place was cut off by a power loss after the first block of the archive: a file of
    // exactly the archive's first megabyte is left lying there. It is not a twin of "first half.bin".
    let left = l.new.join(format!("{FOLDER}{UNFINISHED}"));
    put(&left, "archive.bin.last-copy-partial", &archive[..MB]);
    let r = run(&l);
    assert_eq!((r.matched, r.only_old.len()), (0, 2));
    assert_eq!(r.new_unfinished, vec![left.clone()], "the answer names the interrupted collection");
    // The same for one stopped politely: whole, proven copies lie in it, and still it is not a place to count on,
    // because its name says the person is free to throw it away.
    fs::remove_dir_all(&left).unwrap();
    let stopped = stop_after_first(&r, &l.new);
    // (written and named, but Stop came before the last reading: listed apart, not counted)
    assert_eq!((stopped.copied.len(), stopped.unproven.len()), (0, 1));
    let r = run(&l);
    assert_eq!((r.matched, r.only_old.len(), r.new_unfinished.clone()), (0, 2, vec![stopped.folder]));
}

#[test]
fn q11_a_trash_can_is_not_accepted_as_the_new_place() {
    let l = lab();
    put(&l.old, "a.txt", b"alpha");
    let trash = l.root.join("disk/.Trash-1000/files");
    put(&trash, "a.txt", b"alpha");
    for new in [trash.clone(), l.root.join("disk/.Trash-1000")] {
        let res = check(&l.old, &new, &CheckOptions::default(), &no(), &mut |_| {});
        assert!(matches!(res, Err(Error::NewInTrash)), "{:?}", res.map(|r| r.matched));
    }
    let r = check(&l.old, &l.root.join("disk"), &CheckOptions::default(), &no(), &mut |_| {}).unwrap();
    assert_eq!(r.matched, 0);
}

// ------------------------------------------------------------------ what went missing from the answer

#[test]
fn q12_a_file_that_lives_in_two_folders_is_collected_with_either_of_them() {
    let l = lab();
    put(&l.old, "A/common.bin", &stuff(4000, 28));
    put(&l.old, "A/only a.bin", &stuff(4000, 29));
    put(&l.old, "B/common.bin", &stuff(4000, 28));
    put(&l.old, "B/only b.bin", &stuff(4000, 30));
    let r = run(&l);
    let hs = heaps(&r);
    assert_eq!(hs.len(), 2);
    for h in &hs {
        assert_eq!(h.items.len(), 2, "each folder shows both of its files: {h:?}");
    }
    let b = hs.iter().position(|h| h.folder.ends_with("B")).unwrap();
    let chosen = pick(&r, &hs, &[b]);
    assert_eq!(chosen.len(), 2);
    let refs: Vec<&Missing> = chosen.iter().collect();
    collect_items(&r, &refs, &l.out, &CollectOptions::default(), &no(), &mut |_| {}).unwrap();
    assert_eq!(kept(&l.got()).into_iter().map(|f| f.0).collect::<Vec<_>>(), vec!["B/common.bin", "B/only b.bin"]);
    assert_eq!(pick(&r, &hs, &[0, 1]).len(), 3, "both folders ticked: the common file is taken once");
}

#[cfg(unix)] // chmod fixtures use Unix permission bits; Windows uses a sharing violation test.
#[test]
fn q22_a_closed_folder_is_reported_even_when_its_name_looks_like_junk() {
    let l = lab();
    put(&l.old, "work/Recycled/thesis.doc", b"not junk at all");
    fs::set_permissions(l.old.join("work/Recycled"), fs::Permissions::from_mode(0o000)).unwrap();
    let r = run(&l);
    fs::set_permissions(l.old.join("work/Recycled"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(r.not_checked.iter().map(|p| (p.kind, p.path.clone())).collect::<Vec<_>>(), vec![(ProblemKind::FolderUnreadable, l.old.join("work/Recycled"))]);
}

#[test]
fn q10_an_empty_cloud_placeholder_is_still_a_file_we_did_not_check() {
    let l = lab();
    let stub = put(&l.old, "Documents/.ticket.pdf.icloud", b"");
    let r = run(&l);
    assert_eq!(r.not_checked.iter().map(|p| (p.kind, p.path.clone())).collect::<Vec<_>>(), vec![(ProblemKind::CloudOnly, stub)]);
    assert_eq!(r.skipped.get(&SkipReason::Empty), None);
}

#[cfg(unix)] // Non-UTF-8 Unix bytes; Windows uses UTF-16 including unpaired surrogates.
#[test]
fn q16_q34_two_different_names_never_look_the_same_on_the_screen() {
    // q34: bytes that are not text, and a name that literally spells out our way of showing such bytes
    let (raw, spelled) = (PathBuf::from(OsStr::from_bytes(b"a\xff")), PathBuf::from("a\\xFF"));
    assert_ne!(shown(&raw), shown(&spelled));
    assert_eq!((shown(&raw), shown(&spelled)), ("a\\xFF".to_string(), "a\\\\xFF".to_string()));
    let (a, b) = (PathBuf::from(OsStr::from_bytes(b"dir/a\xfe")), PathBuf::from(OsStr::from_bytes(b"dir/a\xff")));
    assert_ne!(shown(&a), shown(&b));
    assert_eq!(shown(&a), "dir/a\\xFE");
    assert_eq!(shown(Path::new("Фото/été.jpg")), "Фото/été.jpg");
}

#[test]
fn the_collection_is_never_made_inside_the_old_place() {
    let l = lab();
    put(&l.old, "a.txt", b"alpha");
    fs::create_dir(l.old.join("x")).unwrap();
    let r = run(&l);
    #[cfg(unix)]
    let via_link = l.root.join("shortcut");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&l.old, &via_link).unwrap();
    let before = tree(&l.old);
    for parent in [l.old.join("x"), #[cfg(unix)] via_link.join("x"), #[cfg(unix)] via_link.clone(), l.old.clone()] {
        assert!(matches!(collect(&r, &parent, &CollectOptions::default(), &no(), &mut |_| {}), Err(Error::DestInsideOld)));
    }
    assert_eq!(tree(&l.old), before);
    // a folder that holds the old place is fine: ours is a new folder next to it
    let c = collect(&r, &l.root, &CollectOptions::default(), &no(), &mut |_| {}).unwrap();
    assert_eq!((c.copied.len(), c.folder.clone()), (1, l.root.join(FOLDER)));
    assert_eq!(tree(&l.old), before);
}

// ------------------------------------------------------------------ the third review round, q47-q56

/// An interrupted collection in `l.new`: one whole copy inside, the rest never written.
fn interrupted(l: &Lab) -> (Report, Collected) {
    put(&l.old, "set/a.bin", &stuff(300_000, 1));
    put(&l.old, "set/b.bin", &stuff(300_000, 2));
    let r = run(l);
    let c = stop_after_first(&r, &l.new);
    // (the whole copy is there; Stop came before its last reading, so it is listed apart and not counted)
    assert_eq!((c.copied.len(), c.unproven.len()), (0, 1));
    (r, c)
}

fn look(old: &Path, new: &Path) -> Report {
    check(old, new, &CheckOptions::default(), &no(), &mut |_| {}).unwrap()
}

#[test]
fn q47_q56_an_unfinished_collection_is_no_copy_however_it_is_picked_or_renamed() {
    let l = lab();
    let (_, c) = interrupted(&l);
    assert!(c.folder.join(MARK).is_file(), "the sign lies inside the folder");
    // the folder itself, a folder inside it, and the place above it
    for new in [c.folder.clone(), c.folder.join("set"), l.new.clone()] {
        let r = look(&l.old, &new);
        assert_eq!((r.matched, r.only_old.len()), (0, 2), "{new:?}");
        assert_eq!(r.new_unfinished, [c.folder.clone()], "{new:?}");
    }
    // renamed the way a file manager or a sync program duplicates a folder: the name no longer says anything
    let renamed = l.new.join("Only on the old disk (2)");
    fs::rename(&c.folder, &renamed).unwrap();
    let r = look(&l.old, &l.new);
    assert_eq!((r.matched, r.new_unfinished.clone()), (0, vec![renamed.clone()]));
    // and moved deep into the new place
    fs::create_dir_all(l.new.join("x/y")).unwrap();
    let deep = l.new.join("x/y/photos");
    fs::rename(&renamed, &deep).unwrap();
    let r = look(&l.old, &l.new);
    assert_eq!((r.matched, r.new_unfinished.clone()), (0, vec![deep.clone()]));
    assert_eq!(look(&l.old, &deep.join("set")).matched, 0);
}

#[test]
fn q48_a_new_collection_is_never_put_into_an_unfinished_one() {
    let l = lab();
    let (r, c) = interrupted(&l);
    let before = tree(&l.new);
    for parent in [c.folder.clone(), c.folder.join("set")] {
        match collect(&r, &parent, &CollectOptions::default(), &no(), &mut |_| {}) {
            Err(Error::DestUnfinished(p)) => assert_eq!(p, c.folder),
            other => panic!("{:?}", other.map(|c| c.folder)),
        }
    }
    assert_eq!(tree(&l.new), before, "a refusal writes nothing");
}

#[test]
fn q54_an_unfinished_folder_that_holds_the_old_place_is_not_pointed_at() {
    let l = lab();
    let (_, c) = interrupted(&l);
    let old = c.folder.join("photos");
    put(&old, "only.jpg", b"only");
    let r = look(&old, &l.new);
    assert_eq!((r.only_old.len(), r.matched), (1, 0));
    assert!(r.new_unfinished.is_empty() && r.new_active.is_empty(), "{:?}", r.new_unfinished);
}

#[test]
fn q55_a_collection_that_is_running_is_called_running_not_interrupted() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(200_000, 3));
    let r = run(&l);
    let (old, new) = (l.old.clone(), l.new.clone());
    let seen = Arc::new(Mutex::new(None));
    let s2 = seen.clone();
    let c = collect(&r, &l.new, &writing(move |p| {
        let now = look(&old, &new);
        *s2.lock().unwrap() = Some((now.matched, now.new_unfinished.clone(), now.new_active.iter().any(|q| p.starts_with(q))));
    }), &no(), &mut |_| {}).unwrap();
    assert_eq!(*seen.lock().unwrap(), Some((0, vec![], true)));
    assert!(c.finished && !c.folder.join(MARK).exists(), "the sign comes off a finished collection");
    let after = run(&l);
    assert_eq!((after.matched, after.new_unfinished.len(), after.new_active.len()), (1, 0, 0));
}

fn not_confirmed(c: &Collected, n: usize) {
    assert!(!c.finished && c.copied.is_empty() && c.bytes == 0, "{c:?}");
    assert_eq!(c.failed.len(), n, "{c:?}");
}

#[test]
#[cfg_attr(windows, ignore = "Windows pins the collection and ancestors; tested by pinned_folders")]
fn q49_a_folder_renamed_during_the_work_is_not_reported_at_its_old_address() {
    let l = lab();
    put(&l.old, "a.bin", &stuff(2 * MB, 4));
    let r = run(&l);
    let away = l.root.join("archive");
    let (a2, once) = (away.clone(), AtomicBool::new(true));
    let c = collect(&r, &l.out, &writing(move |p| {
        if once.swap(false, Ordering::SeqCst) {
            fs::rename(p.parent().unwrap(), &a2).unwrap();
        }
    }), &no(), &mut |_| {}).unwrap();
    assert!(c.moved);
    not_confirmed(&c, 1);
    // the bytes are whole where the folder went, and the folder still says it is not finished
    assert_eq!(fs::read(away.join("a.bin")).unwrap(), stuff(2 * MB, 4));
    assert!(away.join(MARK).is_file());
    assert_eq!(look(&l.old, &l.root).matched, 0, "and a later check does not take it for a copy");
}

#[test]
#[cfg_attr(windows, ignore = "Windows pins the collection and ancestors; tested by pinned_folders")]
fn q50_a_parent_folder_moved_during_the_work_is_noticed() {
    let l = lab();
    put(&l.old, "a.bin", b"first");
    let r = run(&l);
    let away = l.root.join("archive");
    let (a2, once) = (away.clone(), AtomicBool::new(true));
    let c = collect(&r, &l.out, &writing(move |p| {
        if once.swap(false, Ordering::SeqCst) {
            fs::rename(p.parent().unwrap().parent().unwrap(), &a2).unwrap();
        }
    }), &no(), &mut |_| {}).unwrap();
    assert!(c.moved && !l.out.exists());
    not_confirmed(&c, 1);
    let there = away.join(format!("{FOLDER}{UNFINISHED}"));
    assert!(there.join(MARK).is_file(), "not renamed to the finished name: {:?}", tree(&away));
}

#[test]
#[cfg_attr(windows, ignore = "Windows pins the collection and ancestors; tested by pinned_folders")]
fn q51_another_run_under_the_same_name_is_not_renamed_or_counted() {
    let l = lab();
    put(&l.old, "a.bin", b"first");
    let r = run(&l);
    let other = lab();
    put(&other.old, "b.bin", b"second");
    put(&other.old, "z.bin", b"last");
    let rr = run(&other);
    let (out, kept) = (l.out.clone(), l.root.join("kept"));
    let k2 = kept.clone();
    let c = collect(&r, &l.out, &writing(move |p| {
        fs::rename(p.parent().unwrap(), &k2).unwrap();
        let second = stop_after_first(&rr, &out);
        assert_eq!(fs::read(second.folder.join("b.bin")).unwrap(), b"second");
    }), &no(), &mut |_| {}).unwrap();
    assert!(c.moved);
    not_confirmed(&c, 1);
    let second = l.out.join(format!("{FOLDER}{UNFINISHED}"));
    assert_eq!(kept_names(&second), ["b.bin"], "the second run's folder is left as it was");
    assert!(second.join(MARK).is_file() && !l.got().exists());
    assert_eq!(fs::read(kept.join("a.bin")).unwrap(), b"first");
}

fn kept_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/")).filter(|n| n != MARK).collect();
    v.sort();
    v
}

#[test]
fn q52_a_disk_that_fails_to_keep_the_folder_confirms_nothing() {
    #[cfg(unix)]
    let cases = [(libc::EIO, false), (libc::EINVAL, true), (libc::ENOTSUP, true)];
    #[cfg(windows)] // No directory fsync. An actual write fault still invalidates the run.
    let cases = [(windows_sys::Win32::Foundation::ERROR_WRITE_FAULT as i32, false)];
    for (errno, fine) in cases {
        let l = lab();
        put(&l.old, "a.bin", b"only");
        put(&l.old, "dir/b.bin", b"more");
        let r = run(&l);
        let opts = CollectOptions { flush_hook: Some(Box::new(move || Some(errno))), ..Default::default() };
        let c = collect(&r, &l.out, &opts, &no(), &mut |_| {}).unwrap();
        if fine {
            assert!(c.finished && !c.not_flushed && c.copied.len() == 2, "{errno}: {c:?}");
        } else {
            assert!(c.not_flushed && !c.moved);
            not_confirmed(&c, 2);
            assert!(c.folder.to_string_lossy().ends_with(UNFINISHED) && c.folder.join(MARK).is_file());
        }
    }
}

#[test]
fn the_sign_itself_is_never_taken_for_a_file_of_the_person() {
    let l = lab();
    let (_, c) = interrupted(&l);
    // the interrupted folder picked as the OLD place: its files are listed, the sign is not
    let r = look(&c.folder, &l.root.join("picked"));
    assert_eq!(r.only_old.len(), 1);
    assert!(r.only_old.iter().all(|m| m.paths.iter().all(|p| p.file_name().unwrap() != MARK)));
    // a finished folder that still carries the sign (a crash between the two last steps) reads as not finished
    let done = gather(&l, &run(&l));
    assert!(done.finished);
    fs::write(done.folder.join(MARK), SIGN).unwrap();
    assert_eq!(look(&l.old, &l.out).new_unfinished, [done.folder.clone()]);
}

#[test]
#[cfg_attr(windows, ignore = "Windows pins the collection and ancestors; tested by pinned_folders")]
fn q50_a_folder_moved_right_after_it_got_its_name_is_not_reported_either() {
    let l = lab();
    put(&l.old, "a.bin", b"first");
    let r = run(&l);
    let (out, got, away) = (l.out.clone(), l.got(), l.root.join("archive"));
    // the disk is asked to keep the picked folder right after the collection got its real name: move it at that moment
    let opts = CollectOptions {
        flush_hook: Some(Box::new(move || {
            if got.exists() && out.exists() {
                fs::rename(&out, &away).unwrap();
            }
            None
        })),
        ..Default::default()
    };
    let c = collect(&r, &l.out, &opts, &no(), &mut |_| {}).unwrap();
    assert!(c.moved && !l.out.exists());
    not_confirmed(&c, 1);
    let there = l.root.join("archive").join(FOLDER);
    assert!(there.join(MARK).is_file(), "it has the real name but still says, inside, that it is not finished");
    assert_eq!(look(&l.old, &l.root).matched, 0);
}

// ------------------------------------------------------------------ the fourth review round, q57-q76

#[test]
fn q60_q74_only_our_exact_file_is_the_sign() {
    let l = lab();
    put(&l.old, "one.jpg", b"1");
    put(&l.old, "two.jpg", b"22");
    put(&l.new, "photos/copy.jpg", b"1");
    let mark = l.new.join("photos").join(MARK);
    // an empty file, somebody's notes, our text with one byte more, a folder, a link to the real thing
    let real = l.root.join("real-sign");
    fs::write(&real, SIGN).unwrap();
    for kind in 0..6 {
        match kind {
            5 => fs::write(&mark, vec![b'.'; SIGN.len()]).unwrap(), // as long as ours, other bytes
            0 => fs::write(&mark, b"").unwrap(),
            1 => fs::write(&mark, b"ordinary contents").unwrap(),
            2 => fs::write(&mark, [SIGN, b"x"].concat()).unwrap(),
            3 => fs::create_dir(&mark).unwrap(),
            #[cfg(unix)]
            _ => std::os::unix::fs::symlink(&real, &mark).unwrap(),
            #[cfg(windows)]
            _ => continue, // Creating symlinks can require a privilege. All other cases run.
        }
        let r = run(&l);
        assert_eq!((r.matched, r.only_old.len(), r.new_unfinished.len()), (1, 1, 0), "kind {kind}: the album is not hidden");
        let c = collect(&r, &l.new.join("photos"), &CollectOptions::default(), &no(), &mut |_| {}).unwrap();
        assert!(c.finished && c.copied.len() == 1, "kind {kind}: {c:?}");
        if kind == 3 { fs::remove_dir(&mark).unwrap() } else { fs::remove_file(&mark).unwrap() }
        fs::remove_dir_all(&c.folder).unwrap();
    }
    // the real sign, copied there by a sync program, does hide it, and the refusal names the folder
    fs::copy(&real, &mark).unwrap();
    let r = run(&l);
    assert_eq!((r.matched, r.only_old.len(), r.new_unfinished.clone()), (0, 2, vec![l.new.join("photos")]));
    assert!(matches!(collect(&r, &l.new.join("photos"), &CollectOptions::default(), &no(), &mut |_| {}), Err(Error::DestUnfinished(p)) if p == l.new.join("photos")));
    // the way out the window offers: whole files copied into a clean folder outside, and the check against that
    fs::create_dir_all(l.root.join("clean")).unwrap();
    fs::copy(l.new.join("photos/copy.jpg"), l.root.join("clean/copy.jpg")).unwrap();
    assert_eq!(look(&l.old, &l.root.join("clean")).matched, 1);
}

#[test]
fn q57_a_half_written_piece_is_never_a_twin_wherever_it_lies() {
    let l = lab();
    put(&l.old, "first.bin", &stuff(100_000, 7));
    // exactly the bytes of an old file, under a name that ends like our unfinished pieces, in an ordinary folder
    put(&l.new, "Pictures/set/archive.last-copy-partial", &stuff(100_000, 7));
    let r = run(&l);
    assert_eq!((r.matched, r.only_old.len()), (0, 1));
    // the same bytes under an ordinary name are a twin
    put(&l.new, "Pictures/set/archive.bin", &stuff(100_000, 7));
    assert_eq!(run(&l).matched, 1);
}

#[test]
fn q58_q76_a_sign_that_arrives_during_the_check_is_seen_before_the_answer() {
    for above in [false, true] {
        let l = lab();
        put(&l.old, "photo.jpg", &stuff(300_000, 9));
        put(&l.new, "album/photos/copy.jpg", &stuff(300_000, 9));
        let new = l.new.join("album/photos");
        let mark = if above { l.new.join("album") } else { new.clone() }.join(MARK);
        let (m2, once) = (mark.clone(), AtomicBool::new(true));
        let opts = CheckOptions {
            read_hook: Some(Box::new(move |_| {
                if once.swap(false, Ordering::SeqCst) {
                    fs::write(&m2, SIGN).unwrap();
                }
                None
            })),
            ..Default::default()
        };
        let r = check(&l.old, &new, &opts, &no(), &mut |_| {}).unwrap();
        assert!(mark.is_file());
        assert_eq!((r.matched, r.only_old.len(), r.new_unfinished.clone()), (0, 1, vec![mark.parent().unwrap().to_path_buf()]), "above: {above}");
    }
}

#[test]
fn q59_a_sign_that_arrives_above_the_picked_folder_during_the_work_stops_the_naming() {
    let l = lab();
    put(&l.old, "photo.jpg", b"photo");
    let r = run(&l);
    let picked = l.new.join("album");
    fs::create_dir_all(&picked).unwrap();
    let outer = l.new.clone();
    let c = collect(&r, &picked, &writing(move |_| fs::write(outer.join(MARK), SIGN).unwrap()), &no(), &mut |_| {}).unwrap();
    assert_eq!(c.sign_above, Some(l.new.clone()));
    not_confirmed(&c, 1);
    assert!(c.folder.to_string_lossy().ends_with(UNFINISHED) && c.folder.join(MARK).is_file(), "{:?}", c.folder);
}

#[test]
fn q63_q72_files_of_an_interrupted_collection_in_the_old_place_are_rescued_under_plain_names() {
    let l = lab();
    put(&l.old, "a.jpg", b"one");
    put(&l.old, "b.jpg", b"two");
    let first = stop_after_first(&run(&l), &l.new);
    assert!(first.folder.join(MARK).is_file());
    // what such a run leaves when it is cut off in the middle of a file
    put(&first.folder, "deep/c.jpg.last-copy-partial", b"half of c");
    let fresh = l.root.join("external");
    fs::create_dir_all(&fresh).unwrap();
    // the disk with the interrupted collection is now the OLD place
    let r = look(&l.new, &fresh);
    assert_eq!(r.only_old.len(), 1);
    assert_eq!(r.skipped.get(&SkipReason::Partial), Some(&(1, 9)), "our half-written piece is counted on a line of its own");
    let c = collect(&r, &fresh, &CollectOptions::default(), &no(), &mut |_| {}).unwrap();
    assert!(c.finished && c.copied.len() == 1);
    let copy = &c.copied[0].1;
    assert!(!copy.to_string_lossy().contains(UNFINISHED), "{copy:?}");
    assert_eq!(copy, &fresh.join(FOLDER).join(FOLDER).join("a.jpg"));
    assert!(tree(&fresh).iter().all(|f| !f.0.ends_with(PARTIAL) && !f.0.ends_with(MARK)), "{:?}", tree(&fresh).iter().map(|f| &f.0).collect::<Vec<_>>());
    let again = look(&l.new, &fresh);
    assert_eq!((again.matched, again.only_old.len(), again.new_unfinished.len()), (1, 0, 0), "the rescued photo is found by the next check");
}

#[test]
fn q71_the_old_place_is_known_by_what_it_is_not_by_its_name() {
    let l = lab();
    put(&l.old, "album/photo.jpg", b"single");
    let r = run(&l);
    let moved = l.root.join("Pictures");
    fs::rename(&l.old, &moved).unwrap();
    let before = tree(&moved);
    for parent in [moved.clone(), moved.join("album")] {
        assert!(matches!(collect(&r, &parent, &CollectOptions::default(), &no(), &mut |_| {}), Err(Error::DestInsideOld)), "{parent:?}");
    }
    // Unix follows the picked link; on Windows a picked reparse point is rejected.
    #[cfg(unix)]
    std::os::unix::fs::symlink(&moved, l.root.join("shortcut")).unwrap();
    #[cfg(unix)]
    assert!(matches!(collect(&r, &l.root.join("shortcut"), &CollectOptions::default(), &no(), &mut |_| {}), Err(Error::DestInsideOld)));
    assert_eq!(tree(&moved), before, "nothing was made inside the old place");
}

/// The disk is asked to keep a folder six times for one file in the top of the collection: the picked folder, ours,
/// ours after the file, ours before the name, the picked folder after the name, ours after the sign came off.
fn at_flush(n: usize, f: impl Fn() -> Option<i32> + Send + Sync + 'static) -> CollectOptions {
    let count = std::sync::atomic::AtomicUsize::new(0);
    CollectOptions { flush_hook: Some(Box::new(move || if count.fetch_add(1, Ordering::SeqCst) + 1 == n { f() } else { None })), ..Default::default() }
}

#[test]
fn q69_a_copy_changed_after_the_folder_got_its_name_is_not_counted() {
    let l = lab();
    put(&l.old, "photo.jpg", b"real photo");
    put(&l.old, "other.jpg", b"another");
    let r = run(&l);
    let got = l.got();
    // during the very last request to the disk, after the sign came off, another program saves over one copy
    let last = 7;
    let c = collect(&r, &l.out, &at_flush(last, move || {
        assert!(!got.join(MARK).exists());
        fs::write(got.join("photo.jpg"), b"edited").unwrap();
        None
    }), &no(), &mut |_| {}).unwrap();
    assert!(c.late && !c.finished && !c.moved, "{c:?}");
    assert_eq!(c.copied.len(), 1, "the untouched copy is still counted");
    assert_eq!(c.copied[0].1, l.got().join("other.jpg"));
    assert_eq!(c.failed.len(), 1);
    assert_eq!(c.bytes, 7);
}

#[test]
#[cfg_attr(windows, ignore = "Windows pins the collection and ancestors; tested by pinned_folders")]
fn q70_q64_a_folder_moved_during_the_last_request_to_the_disk_is_not_reported() {
    for parent_moves in [false, true] {
        let l = lab();
        put(&l.old, "photo.jpg", b"real photo");
        let r = run(&l);
        let (out, got, away) = (l.out.clone(), l.got(), l.root.join("Pictures"));
        let c = collect(&r, &l.out, &at_flush(6, move || {
            assert!(!got.join(MARK).exists(), "the sign is already off");
            fs::rename(if parent_moves { &out } else { &got }, &away).unwrap();
            None
        }), &no(), &mut |_| {}).unwrap();
        assert!(c.moved);
        not_confirmed(&c, 1);
        let there = if parent_moves { l.root.join("Pictures").join(FOLDER) } else { l.root.join("Pictures") };
        assert_eq!(fs::read(there.join("photo.jpg")).unwrap(), b"real photo", "the bytes are whole where the folder went");
    }
}

#[test]
fn q65_when_the_disk_fails_after_the_sign_came_off_the_sign_goes_back() {
    let l = lab();
    put(&l.old, "photo.jpg", b"real photo");
    let r = run(&l);
    let c = collect(&r, &l.out, &at_flush(6, || Some(5)), &no(), &mut |_| {}).unwrap();
    assert!(c.not_flushed);
    not_confirmed(&c, 1);
    assert_eq!(fs::read(c.folder.join(MARK)).unwrap(), SIGN);
    let again = look(&l.old, &l.out);
    assert_eq!((again.matched, again.new_unfinished.clone()), (0, vec![c.folder.clone()]));
}

#[test]
fn q68_every_folder_made_on_the_way_is_kept() {
    let l = lab();
    put(&l.old, "albums/2026/winter/photo.jpg", b"real photo");
    put(&l.old, "albums/2026/summer/photo.jpg", b"another");
    let r = run(&l);
    // a failure at any single request, wherever it falls, is a failure of the collection
    let mut n = 0;
    loop {
        n += 1;
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let a2 = asked.clone();
        let opts = CollectOptions { flush_hook: Some(Box::new(move || (a2.fetch_add(1, Ordering::SeqCst) + 1 == n).then_some(5))), ..Default::default() };
        let c = collect(&r, &l.out, &opts, &no(), &mut |_| {}).unwrap();
        if asked.load(Ordering::SeqCst) < n {
            assert!(c.finished && c.copied.len() == 2);
            break;
        }
        assert!(c.not_flushed && c.copied.is_empty() && !c.finished, "request {n}: {c:?}");
    }
    // top, ours, three folders made for the first file and its own, one made for the second and its own, then three at the end
    assert_eq!(n - 1, 2 + 3 + 1 + 1 + 1 + 3, "requests for two files three folders deep");
}

// ------------------------------------------------------------------ the fifth review round, q77-q94

#[cfg(unix)]
fn mode(p: &Path, m: u32) {
    fs::set_permissions(p, fs::Permissions::from_mode(m)).unwrap()
}

#[cfg(unix)] // chmod fixtures use Unix permission bits; Windows uses a sharing violation test.
#[test]
fn q78_q89_a_sign_that_cannot_be_read_counts_as_a_sign() {
    let l = lab();
    let (_, c) = interrupted(&l);
    let dir = l.new.join("photos");
    fs::rename(&c.folder, &dir).unwrap();
    let mark = dir.join(MARK);
    mode(&mark, 0);
    assert!(fs::read(&mark).is_err(), "this test must not run as root");
    for new in [l.new.clone(), dir.clone(), dir.join("set")] {
        let r = look(&l.old, &new);
        assert_eq!((r.matched, r.only_old.len()), (0, 2), "{new:?}");
        assert_eq!(r.new_unfinished, [dir.clone()], "{new:?}");
        // the path of the file and the error are in the report
        let p: Vec<_> = r.new_problems.iter().filter(|p| p.path == mark).collect();
        assert_eq!(p.len(), 1, "{new:?}: {:?}", r.new_problems);
        assert!(p[0].kind == ProblemKind::NoAccess && !p[0].detail.is_empty());
    }
    let r = look(&l.old, &l.new);
    let before = tree_names(&l.new);
    for parent in [dir.clone(), dir.join("set")] {
        assert!(matches!(collect(&r, &parent, &CollectOptions::default(), &no(), &mut |_| {}), Err(Error::DestUnfinished(p)) if p == dir), "{parent:?}");
    }
    assert_eq!(tree_names(&l.new), before, "a refusal writes nothing");
    mode(&mark, 0o600);
    let r = look(&l.old, &l.new);
    assert_eq!((r.matched, r.new_unfinished.clone(), r.new_problems.len()), (0, vec![dir.clone()], 0));
}

/// Names only: some files here cannot be read.
#[cfg(unix)]
fn tree_names(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p.clone());
            }
            out.push(p);
        }
    }
    out.sort();
    out
}

#[test]
fn q77_q93_a_sign_that_arrives_on_the_way_to_a_twin_takes_only_that_twin() {
    for spare in [false, true] {
        let l = lab();
        put(&l.old, "a.jpg", &stuff(300_000, 5));
        put(&l.new, "photos/winter/a.jpg", &stuff(300_000, 5));
        if spare {
            put(&l.new, "copies/a.jpg", &stuff(300_000, 5)); // an independent twin in a clean branch
        }
        let album = l.new.join("photos/winter");
        let (mark, once) = (album.join(MARK), AtomicBool::new(true));
        let opts = CheckOptions {
            read_hook: Some(Box::new(move |_| {
                if once.swap(false, Ordering::SeqCst) {
                    fs::write(&mark, SIGN).unwrap();
                }
                None
            })),
            ..Default::default()
        };
        let r = check(&l.old, &l.new, &opts, &no(), &mut |_| {}).unwrap();
        assert_eq!(r.new_unfinished, [album.clone()], "the folder with the late sign is named");
        assert_eq!((r.matched, r.only_old.len()), if spare { (1, 0) } else { (0, 1) }, "spare twin: {spare}");
        // exactly what the next check says
        let again = run(&l);
        assert_eq!((again.matched, again.new_unfinished), (r.matched, r.new_unfinished));
    }
    // the sign one folder higher, between the new place and the twin, counts the same
    let l = lab();
    put(&l.old, "a.jpg", &stuff(300_000, 5));
    put(&l.new, "photos/winter/deep/a.jpg", &stuff(300_000, 5));
    let (mark, once) = (l.new.join("photos").join(MARK), AtomicBool::new(true));
    let opts = CheckOptions {
        read_hook: Some(Box::new(move |_| {
            if once.swap(false, Ordering::SeqCst) {
                fs::write(&mark, SIGN).unwrap();
            }
            None
        })),
        ..Default::default()
    };
    let r = check(&l.old, &l.new, &opts, &no(), &mut |_| {}).unwrap();
    assert_eq!((r.matched, r.new_unfinished), (0, vec![l.new.join("photos")]));
}

#[test]
fn q84_a_sign_that_arrives_above_the_picked_folder_at_the_very_end_is_seen() {
    let l = lab();
    put(&l.old, "photo.jpg", b"only");
    let r = run(&l);
    let picked = l.new.join("album");
    fs::create_dir_all(&picked).unwrap();
    let outer = l.new.clone();
    // the last request to the disk, after the folder got its name and its own sign came off
    let c = collect(&r, &picked, &at_flush(6, move || {
        fs::write(outer.join(MARK), SIGN).unwrap();
        None
    }), &no(), &mut |_| {}).unwrap();
    assert_eq!(c.sign_above, Some(l.new.clone()));
    not_confirmed(&c, 1);
    assert_eq!(run(&l).matched, 0, "and the next check agrees");
}

#[test]
fn q85_a_sign_that_arrives_in_a_folder_of_the_collection_takes_the_copies_under_it() {
    let l = lab();
    put(&l.old, "winter/deep/one.jpg", b"photo");
    put(&l.old, "z.jpg", b"next");
    let r = run(&l);
    let c = collect(&r, &l.new, &writing(|p| {
        if p.parent().unwrap().ends_with("deep") {
            fs::write(p.parent().unwrap().parent().unwrap().join(MARK), SIGN).unwrap();
        }
    }), &no(), &mut |_| {}).unwrap();
    assert!(c.late && !c.finished && c.sign_above.is_none(), "{c:?}");
    assert_eq!(c.copied.len(), 1);
    assert_eq!(c.copied[0].1.file_name().unwrap(), "z.jpg");
    assert_eq!(c.failed.len(), 1);
    assert_eq!(run(&l).matched, 1, "the next check counts the same one");
}

#[cfg(unix)] // chmod fixtures use Unix permission bits; Windows uses a sharing violation test.
#[test]
fn q87_q88_q90_when_the_sign_cannot_go_back_the_folder_says_so_by_its_name_or_the_result_says_so_in_words() {
    // 1. the sign goes back, and the folder is asked to keep its name
    let l = lab();
    put(&l.old, "photo.jpg", b"only");
    let r = run(&l);
    let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let a2 = asked.clone();
    let opts = CollectOptions { flush_hook: Some(Box::new(move || (a2.fetch_add(1, Ordering::SeqCst) + 1 == 6).then_some(5))), ..Default::default() };
    let c = collect(&r, &l.out, &opts, &no(), &mut |_| {}).unwrap();
    assert!(c.not_flushed && !c.sign_lost && c.folder == l.got());
    assert_eq!(fs::read(c.folder.join(MARK)).unwrap(), SIGN);
    assert_eq!(asked.load(Ordering::SeqCst), 7, "one more request to the disk after the sign went back");

    // 2. the folder cannot be written any more, so the sign cannot go back. Since the sixth review round nothing else is
    //    tried: a folder that has its real name is never renamed again. The result says it in so many words.
    let l = lab();
    put(&l.old, "photo.jpg", b"only");
    let r = run(&l);
    let got = l.got();
    let before = dir_id(&l.out);
    let c = collect(&r, &l.out, &at_flush(6, move || {
        mode(&got, 0o555);
        Some(5)
    }), &no(), &mut |_| {}).unwrap();
    mode(&c.folder, 0o755);
    assert!(c.sign_lost && c.not_flushed && !c.moved && c.folder == l.got(), "{c:?}");
    not_confirmed(&c, 1);
    assert!(!c.folder.join(MARK).exists());
    assert_eq!(kept_names(&l.out), [FOLDER], "nothing was renamed and nothing else appeared");
    assert_eq!(dir_id(&l.out), before);
    assert_eq!(fs::read(c.folder.join("photo.jpg")).unwrap(), b"only");
    // the next check reads the bytes themselves; what it finds is true of what it read
    assert_eq!(run_out(&l).matched, 1);

    // 3. a file of somebody else already has the sign's name: it is left exactly as it is
    let l = lab();
    put(&l.old, "photo.jpg", b"only");
    let r = run(&l);
    let got = l.got();
    let c = collect(&r, &l.out, &at_flush(6, move || {
        fs::write(got.join(MARK), b"somebody's own notes").unwrap();
        Some(5)
    }), &no(), &mut |_| {}).unwrap();
    assert!(c.sign_lost && c.folder == l.got(), "{c:?}");
    not_confirmed(&c, 1);
    assert_eq!(fs::read(c.folder.join(MARK)).unwrap(), b"somebody's own notes");
}

#[cfg(unix)]
fn dir_id(p: &Path) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt;
    let m = fs::metadata(p).unwrap();
    (m.dev(), m.ino())
}

#[test]
#[cfg_attr(windows, ignore = "Windows pins the collection and ancestors; tested by pinned_folders")]
fn q96_q97_q102_a_folder_that_has_its_name_is_never_renamed_again() {
    // The disk fails at the very end, the sign cannot go back, and meanwhile the collection was moved away and
    // something else stands under its name: another folder, a file, the old place itself. Nothing of it is touched.
    for kind in 0..3 {
        let l = lab();
        put(&l.old, "photo.jpg", b"only");
        let r = run(&l);
        let (got, out, old, away) = (l.got(), l.out.clone(), l.old.clone(), l.root.join("archive"));
        let moved_old = l.root.join("old-moved");
        let c = collect(&r, &l.out, &at_flush(6, move || {
            fs::write(got.join(MARK), b"in the way").unwrap();
            fs::rename(&got, &away).unwrap();
            match kind {
                0 => put(&got, "notes", b"unrelated").parent().map(|_| ()).unwrap(),
                1 => fs::write(&got, b"unrelated").unwrap(),
                _ => {
                    fs::rename(&old, &moved_old).unwrap();
                    fs::rename(&moved_old, &got).unwrap();
                }
            }
            let _ = &out;
            Some(5)
        }), &no(), &mut |_| {}).unwrap();
        assert!(c.moved && !c.finished && c.copied.is_empty(), "{kind}: {c:?}");
        assert_eq!(kept_names(&l.out), [FOLDER], "{kind}: what stands under the name keeps it");
        assert!(!l.out.join(format!("{FOLDER}{UNFINISHED}")).exists(), "{kind}: nothing got the name that says not finished");
        match kind {
            0 => assert_eq!(fs::read(l.got().join("notes")).unwrap(), b"unrelated"),
            1 => assert_eq!(fs::read(l.got()).unwrap(), b"unrelated"),
            _ => assert_eq!(fs::read(l.got().join("photo.jpg")).unwrap(), b"only"),
        }
        assert_eq!(fs::read(l.root.join("archive/photo.jpg")).unwrap(), b"only");
    }
}

#[test]
fn q98_a_sign_that_arrives_in_the_collection_itself_after_ours_came_off_is_seen() {
    for kind in 0..3 {
        let l = lab();
        put(&l.old, "a.jpg", b"example");
        let r = run(&l);
        let got = l.got();
        let c = collect(&r, &l.out, &at_flush(6, move || {
            let p = got.join(MARK);
            assert!(!p.exists(), "our own sign is off by now");
            fs::write(&p, if kind == 0 { vec![b'x'; SIGN.len()] } else { SIGN.to_vec() }).unwrap();
            #[cfg(unix)]
            if kind == 2 {
                mode(&p, 0);
            }
            None
        }), &no(), &mut |_| {}).unwrap();
        let next = run_out(&l);
        #[cfg(unix)]
        if kind == 2 {
            mode(&c.folder.join(MARK), 0o600);
        }
        if kind == 0 {
            // other bytes of the same length: no sign, the collection is finished
            assert!(c.finished && c.copied.len() == 1 && next.matched == 1, "{c:?}");
        } else {
            assert_eq!(c.sign_above, Some(l.got()), "{kind}");
            not_confirmed(&c, 1);
            assert_eq!((next.matched, next.new_unfinished), (0, vec![l.got()]), "{kind}: the result and the next check agree");
        }
        assert_eq!(fs::read(c.folder.join("a.jpg")).unwrap(), b"example");
    }
}

/// A check of the old place against the folder picked for collecting.
fn run_out(l: &Lab) -> Report {
    look(&l.old, &l.out)
}

#[test]
fn q80_a_file_of_the_person_named_like_the_sign_is_a_file() {
    let l = lab();
    let mut notes = SIGN.to_vec();
    notes[0] = b'X';
    put(&l.old, MARK, &notes);
    put(&l.old, "album/photo.jpg", b"photo");
    let r = run(&l);
    assert_eq!(r.only_old.len(), 2, "{:?}", r.skipped);
    assert!(r.skipped.get(&SkipReason::System).is_none());
    let c = gather(&l, &r);
    assert!(c.finished && c.copied.len() == 2);
    // In the top of the collection its name is taken by our own sign while we work, so it gets the usual " (2)".
    let copy = &c.copied.iter().find(|(src, _)| src.file_name().unwrap() == MARK).unwrap().1;
    assert_eq!(copy, &c.folder.join(numbered(OsStr::new(MARK), 2)));
    assert_eq!(fs::read(copy).unwrap(), notes);
    assert!(!c.folder.join(MARK).exists(), "our own sign is gone from the finished collection");
    let again = look(&l.old, &l.out);
    assert_eq!((again.matched, again.new_unfinished.len()), (2, 0));
}
