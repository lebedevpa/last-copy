//! Platform operations. The algorithms use the same checks on every system.
mod dirs;
pub use dirs::{id_at, judge, Dir};
use crate::walk::{Stamp, UNFINISHED};
use crate::ProblemKind;
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub type Number = u64;
pub use fs::canonicalize;

/// A path as text for the screen. Bytes that are not text are shown as \xNN, so two different names never look alike.
pub fn shown(p: &Path) -> String {
    let mut out = String::new();
    for chunk in p.as_os_str().as_bytes().utf8_chunks() {
        // A real backslash is doubled, so a name that literally reads "\xFF" cannot pass for a byte we escaped.
        out.push_str(&chunk.valid().replace('\\', "\\\\"));
        for b in chunk.invalid() {
            out.push_str(&format!("\\x{b:02X}"));
        }
    }
    out
}

/// The deepest part of `p` that exists, with every link in it followed, and the rest appended as written.
pub(crate) fn resolve(p: &Path) -> std::io::Result<PathBuf> {
    let abs = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir()?.join(p) };
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = abs.as_path();
    loop {
        if let Ok(c) = std::fs::canonicalize(cur) {
            return Ok(tail.iter().rev().fold(c, |acc, t| acc.join(t)));
        }
        match (cur.parent(), cur.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_os_string());
                cur = parent;
            }
            _ => return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no existing parent")),
        }
    }
}

impl Stamp {
    pub fn of(m: &fs::Metadata) -> Stamp {
        Stamp {
            dev: m.dev(),
            ino: m.ino(),
            size: m.len(),
            mtime_ns: m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128,
            ctime_ns: m.ctime() as i128 * 1_000_000_000 + m.ctime_nsec() as i128,
        }
    }

    /// The stamp of the plain file at `path`, which lies under `root`. No link is followed anywhere on the way from
    /// `root` down: with a link in place of the file or of any folder above it, with a folder or nothing there, `None`.
    pub fn under(root: &Path, path: &Path) -> Option<Stamp> {
        let rel = path.strip_prefix(root).ok()?;
        let mut cur = root.to_path_buf();
        let mut parts = rel.components().peekable();
        while let Some(c) = parts.next() {
            cur.push(c);
            let m = fs::symlink_metadata(&cur).ok()?;
            if parts.peek().is_none() {
                return m.file_type().is_file().then(|| Stamp::of(&m));
            }
            if !m.file_type().is_dir() {
                return None;
            }
        }
        None
    }
}

/// A file that lives only in iCloud: reading it would download it, so it is reported instead.
pub fn cloud_only(name: &str, _meta: &fs::Metadata) -> bool {
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt as _;
        const SF_DATALESS: u32 = 0x4000_0000;
        if _meta.st_flags() & SF_DATALESS != 0 {
            return true;
        }
    }
    name.starts_with('.') && name.ends_with(".icloud") && name.len() > ".icloud".len() + 1
}

pub fn mark_busy(mark: &Path) -> bool {
    open_mark(mark).is_ok_and(|f| unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK))
}

/// Opens a plain file for reading. A symbolic link at that name is an error, not a way through.
pub fn open_plain(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).and_then(|f| {
        if f.metadata()?.file_type().is_file() {
            Ok(f)
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidInput, "not a plain file any more"))
        }
    })
}

pub fn free_bytes(p: &Path) -> io::Result<u64> {
    let c = CString::new(p.as_os_str().as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path"))?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(s.f_bavail as u64 * s.f_frsize as u64)
}

/// "photo.jpg", then "photo (2).jpg", "photo (3).jpg"... Two files end up with one name when the new disk does not
/// tell "A.jpg" from "a.jpg", or one spelling of "é" from the other.
pub fn numbered(name: &OsStr, n: u32) -> OsString {
    if n < 2 {
        return name.to_os_string();
    }
    let bytes = name.as_bytes();
    let dot = bytes.iter().rposition(|&b| b == b'.').filter(|&i| i > 0).unwrap_or(bytes.len());
    let mut v = bytes[..dot].to_vec();
    v.extend_from_slice(format!(" ({n})").as_bytes());
    v.extend_from_slice(&bytes[dot..]);
    OsString::from_vec(v)
}

/// Ask the system to forget its cached pages of this file, so that reading it back comes from the disk and not from memory.
pub fn drop_cache(f: &File) {
    #[cfg(target_os = "linux")]
    unsafe {
        libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        libc::fcntl(f.as_raw_fd(), libc::F_NOCACHE, 1);
    }
    let _ = f;
}

/// The place of a file inside the collection. A folder in the old place may itself be a collection of ours that was
/// never finished; its files are rescued like any others, but the folder's "not finished" ending is not carried
/// over: under that name every later check would pass the new copies by.
pub fn plain_names(rel: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let n = rel.components().count();
    for (i, c) in rel.components().enumerate() {
        let name = c.as_os_str().as_bytes();
        match name.strip_suffix(UNFINISHED.as_bytes()) {
            Some(short) if i + 1 < n && !short.is_empty() => out.push(OsStr::from_bytes(short)),
            _ => out.push(c),
        }
    }
    out
}


pub fn open_mark(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}

pub fn lock_mark(f: &File) -> io::Result<()> {
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    Ok(())
}

pub fn link_error(e: &io::Error) -> bool { e.raw_os_error() == Some(libc::ELOOP) }
pub fn short_name(name: &OsStr) -> OsString {
    OsString::from_vec(name.as_bytes()[..name.len().min(200)].to_vec())
}

pub fn stamp(f: &File) -> io::Result<Stamp> { Ok(Stamp::of(&f.metadata()?)) }
pub fn named(path: &Path) -> io::Result<Option<Stamp>> {
    let m = path.symlink_metadata()?;
    Ok(m.is_file().then(|| Stamp::of(&m)))
}
pub fn entry(_: &Path, m: &fs::Metadata) -> io::Result<(Stamp, u64)> {
    Ok((Stamp::of(m), m.nlink()))
}
pub fn list(path: &Path) -> io::Result<(fs::ReadDir, ())> { Ok((fs::read_dir(path)?, ())) }
pub fn hint(_: &fs::DirEntry) -> u32 { 0 }
pub fn skip_before_open(_: &OsStr, _: u32) -> Option<(ProblemKind, &'static str)> { None }
pub fn unavailable(_: &fs::Metadata) -> Option<(ProblemKind, &'static str)> { None }
pub fn after_close(_: &File, copy: Stamp) -> io::Result<Stamp> { Ok(copy) }
pub fn work_dir(top: &Dir, work: &OsStr) -> io::Result<Dir> { top.sub(work) }
pub fn place(dir: &Dir, from: &OsStr, name: &OsStr, _: &Stamp) -> io::Result<bool> {
    dir.rename_new(from, dir, name)
}
pub fn before_finish(_: &mut Option<File>) {}
pub fn finish(top: &Dir, _: &Dir, work: &OsStr, name: &OsStr) -> io::Result<bool> {
    top.rename_new(work, top, name)
}
