//! Run with TMPDIR set to the disposable lab. Never point a test at a user's files.
use lastcopy_core::*;
use std::fs;
use std::io::Write;
use std::sync::atomic::AtomicBool;

#[test]
fn cyrillic_names_and_a_case_collision_during_collect() {
    let lab = tempfile::tempdir().unwrap();
    let root = lab.path().canonicalize().unwrap();
    let (old, new, out) = (root.join("old"), root.join("new"), root.join("out"));
    for dir in [&old, &new, &out] {
        fs::create_dir(dir).unwrap();
    }
    fs::write(old.join("ёжик-й.txt"), b"mine").unwrap();
    fs::write(old.join("чай"), b"same").unwrap();
    fs::write(new.join("чаи\u{306}"), b"same").unwrap();
    let folded = old.join("ЁЖИК-Й.TXT").try_exists().unwrap();
    eprintln!("case insensitive = {folded}");
    let stop = AtomicBool::new(false);
    let r = check(&old, &new, &CheckOptions::default(), &stop, &mut |_| {}).unwrap();
    assert_eq!(
        (r.matched, r.only_old.len(), r.not_checked.len()),
        (1, 1, 0)
    );
    let opts = CollectOptions {
        verify_hook: Some(Box::new(|tmp| {
            let other = tmp.with_file_name("ЁЖИК-Й.TXT");
            fs::File::create_new(&other)
                .unwrap()
                .write_all(b"taken")
                .unwrap();
        })),
        ..Default::default()
    };
    let c = collect(&r, &out, &opts, &stop, &mut |_| {}).unwrap();
    assert!(
        c.finished && c.failed.is_empty() && c.copied.len() == 1,
        "{:?}",
        c.failed
    );
    let name = if folded {
        "ёжик-й (2).txt"
    } else {
        "ёжик-й.txt"
    };
    assert_eq!(fs::read(c.folder.join(name)).unwrap(), b"mine");
    assert_eq!(fs::read(c.folder.join("ЁЖИК-Й.TXT")).unwrap(), b"taken");
    assert_eq!(fs::read(old.join("ёжик-й.txt")).unwrap(), b"mine");
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::ffi::CStr;
    use std::io;
    use std::os::fd::AsRawFd;
    use std::os::macos::fs::MetadataExt;

    #[test]
    fn full_sync_then_exclusive_rename_and_observed_times() -> io::Result<()> {
        let lab = tempfile::tempdir()?;
        let root = lab.path();
        let dir = fs::File::open(root)?;
        let fd = dir.as_raw_fd();
        let mut volume: libc::statfs = unsafe { std::mem::zeroed() };
        assert_eq!(unsafe { libc::fstatfs(fd, &mut volume) }, 0);
        let kind = unsafe { CStr::from_ptr(volume.f_fstypename.as_ptr()) };
        assert_eq!(kind.to_bytes(), b"apfs");
        let mut file = fs::File::create_new(root.join("part"))?;
        let times = |f: &fs::File| -> io::Result<[i128; 2]> {
            use std::os::unix::fs::MetadataExt;
            let m = f.metadata()?;
            Ok([
                m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128,
                m.ctime() as i128 * 1_000_000_000 + m.ctime_nsec() as i128,
            ])
        };
        let mut prev = times(&file)?;
        let mut steps = [i128::MAX; 2];
        for n in 0..256 {
            if n % 32 == 0 {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            file.write_all(b"a")?;
            let next = times(&file)?;
            for i in 0..2 {
                if next[i] > prev[i] {
                    steps[i] = steps[i].min(next[i] - prev[i]);
                }
            }
            prev = next;
        }
        assert!(
            !steps.contains(&i128::MAX),
            "no positive step observed: {steps:?}"
        );
        eprintln!("APFS minimum observed step in ns (mtime, ctime) = {steps:?}");
        assert_eq!(
            unsafe { libc::fcntl(file.as_raw_fd(), libc::F_FULLFSYNC) },
            0
        );
        drop(file);
        fs::write(root.join("taken"), b"keep")?;
        let rename = |to: &CStr| unsafe {
            libc::renameatx_np(fd, c"part".as_ptr(), fd, to.as_ptr(), libc::RENAME_EXCL)
        };
        assert_eq!(rename(c"taken"), -1);
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::EEXIST)
        );
        assert_eq!(fs::read(root.join("taken"))?, b"keep");
        assert_eq!(rename(c"free"), 0);
        assert_eq!(fs::read(root.join("free"))?, [b'a'; 256]);
        Ok(())
    }

    #[test]
    fn synthetic_dataless_if_supported() -> io::Result<()> {
        const DATALESS: u32 = 0x4000_0000;
        let lab = tempfile::tempdir()?;
        let root = lab.path().canonicalize()?;
        let (old, new) = (root.join("old"), root.join("new"));
        fs::create_dir(&old)?;
        fs::create_dir(&new)?;
        let path = old.join("placeholder");
        let file = fs::File::create_new(&path)?;
        let flags = file.metadata()?.st_flags();
        if unsafe { libc::fchflags(file.as_raw_fd(), flags | DATALESS) } != 0 {
            eprintln!("DATALESS untested: {}", io::Error::last_os_error());
            return Ok(());
        }
        drop(file);
        if fs::metadata(&path)?.st_flags() & DATALESS == 0 {
            eprintln!("DATALESS untested: flag did not stick");
            return Ok(());
        }
        let opts = CheckOptions {
            read_hook: Some(Box::new(|_| panic!("read placeholder"))),
        };
        let r = check(&old, &new, &opts, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert_eq!(r.not_checked.len(), 1);
        assert_eq!(r.not_checked[0].kind, ProblemKind::CloudOnly);
        assert_eq!(r.not_checked[0].path, path);
        assert!(r.only_old.is_empty() && r.matched == 0);
        assert_ne!(fs::metadata(&path)?.st_flags() & DATALESS, 0);
        eprintln!("synthetic DATALESS still set, reported CloudOnly");
        Ok(())
    }
}
