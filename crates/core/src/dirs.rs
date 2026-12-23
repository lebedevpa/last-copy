//! Folders held open. Everything `collect` does inside its own new folder goes through these handles, name by name:
//! a folder swapped for a link behind our back cannot lead a write, or a look, anywhere else.
use crate::walk::Stamp;
use std::ffi::{CString, OsStr};
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

pub struct Dir(OwnedFd);

fn c(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "name"))
}

fn check(rc: libc::c_int) -> io::Result<libc::c_int> {
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(rc)
    }
}

impl Dir {
    /// The folder the person picked. Its path was resolved before; this is the only place a path is trusted.
    pub fn open(path: &Path) -> io::Result<Dir> {
        let fd = check(unsafe { libc::open(c(path.as_os_str())?.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) })?;
        Ok(Dir(unsafe { OwnedFd::from_raw_fd(fd) }))
    }

    fn at(&self, name: &OsStr, flags: libc::c_int) -> io::Result<OwnedFd> {
        let fd = check(unsafe { libc::openat(self.0.as_raw_fd(), c(name)?.as_ptr(), flags | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o644 as libc::c_uint) })?;
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// Makes a new folder. Fails if anything has that name.
    pub fn make(&self, name: &OsStr) -> io::Result<()> {
        check(unsafe { libc::mkdirat(self.0.as_raw_fd(), c(name)?.as_ptr(), 0o755) }).map(|_| ())
    }

    /// Opens the real folder `name` here. A link with that name is an error.
    pub fn sub(&self, name: &OsStr) -> io::Result<Dir> {
        self.at(name, libc::O_RDONLY | libc::O_DIRECTORY).map(Dir)
    }

    /// Creates a new file here for writing. Fails if anything has that name.
    pub fn create(&self, name: &OsStr) -> io::Result<File> {
        self.at(name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL).map(File::from)
    }

    /// Opens the plain file `name` here for reading. A link with that name is an error.
    pub fn read(&self, name: &OsStr) -> io::Result<File> {
        self.at(name, libc::O_RDONLY).map(File::from)
    }

    fn stat(&self, name: &OsStr) -> Option<libc::stat> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::fstatat(self.0.as_raw_fd(), c(name).ok()?.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
        (rc == 0).then_some(st)
    }

    pub fn exists(&self, name: &OsStr) -> bool {
        self.stat(name).is_some()
    }

    /// The stamp of the plain file `name` here; `None` for a link, a folder or nothing.
    pub fn stamp(&self, name: &OsStr) -> Option<Stamp> {
        let st = self.stat(name)?;
        (st.st_mode & libc::S_IFMT == libc::S_IFREG).then(|| Stamp {
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
            size: st.st_size as u64,
            mtime_ns: st.st_mtime as i128 * 1_000_000_000 + st.st_mtime_nsec as i128,
            ctime_ns: st.st_ctime as i128 * 1_000_000_000 + st.st_ctime_nsec as i128,
        })
    }

    /// Renames `from` here to `to` in `into`, only if nothing is called `to`. `Ok(false)`: the name is taken.
    pub fn rename_new(&self, from: &OsStr, into: &Dir, to: &OsStr) -> io::Result<bool> {
        let (a, b) = (c(from)?, c(to)?);
        #[cfg(target_os = "linux")]
        let rc = unsafe { libc::renameat2(self.0.as_raw_fd(), a.as_ptr(), into.0.as_raw_fd(), b.as_ptr(), libc::RENAME_NOREPLACE) };
        #[cfg(target_os = "macos")]
        let rc = unsafe { libc::renameatx_np(self.0.as_raw_fd(), a.as_ptr(), into.0.as_raw_fd(), b.as_ptr(), libc::RENAME_EXCL) };
        if rc == 0 {
            return Ok(true);
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EEXIST) | Some(libc::ENOTEMPTY) => Ok(false),
            // This disk cannot do "rename unless taken" (FAT, exFAT). We look, then rename. The folder is ours and brand
            // new, so the only one who could take the name in between is another file of this same run, and those are
            // tracked by the caller.
            Some(libc::EINVAL) | Some(libc::ENOSYS) | Some(libc::ENOTSUP) => {
                if into.exists(to) {
                    return Ok(false);
                }
                check(unsafe { libc::renameat(self.0.as_raw_fd(), a.as_ptr(), into.0.as_raw_fd(), b.as_ptr()) }).map(|_| true)
            }
            _ => Err(e),
        }
    }

    /// Removes a file this run created a moment ago and did not finish: the one thing this program ever deletes.
    /// It goes through the open folder, and only if the name still leads to the very file we made.
    pub fn remove_own(&self, name: &OsStr, made: &Stamp) -> bool {
        match self.stamp(name) {
            Some(s) if (s.dev, s.ino) == (made.dev, made.ino) => c(name).is_ok_and(|n| unsafe { libc::unlinkat(self.0.as_raw_fd(), n.as_ptr(), 0) } == 0),
            Some(_) => false,
            None => !self.exists(name),
        }
    }

    /// Asks the disk to keep the names in this folder. `Ok(true)`: it said yes. `Ok(false)`: this kind of disk has no
    /// such request for folders at all (EINVAL, ENOTSUP: some network and FUSE file systems), which is not a failure.
    /// `Err`: the disk tried and failed (EIO and the like): the names written here may not survive.
    pub fn sync(&self) -> io::Result<bool> {
        loop {
            if unsafe { libc::fsync(self.0.as_raw_fd()) } == 0 {
                return Ok(true);
            }
            let e = io::Error::last_os_error();
            if e.raw_os_error() != Some(libc::EINTR) {
                return judge(e);
            }
        }
    }

    /// Which folder this is on the disk: (device, number). A folder moved or renamed keeps it; another folder that
    /// took its name has another.
    pub fn id(&self) -> Option<(u64, u64)> {
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        (unsafe { libc::fstat(self.0.as_raw_fd(), &mut st) } == 0).then_some((st.st_dev as u64, st.st_ino as u64))
    }

    /// The same for whatever is called `name` here, if it is a real folder.
    pub fn id_of(&self, name: &OsStr) -> Option<(u64, u64)> {
        let st = self.stat(name)?;
        (st.st_mode & libc::S_IFMT == libc::S_IFDIR).then_some((st.st_dev as u64, st.st_ino as u64))
    }
}

/// What a failed request to keep a folder means: "this disk has no such request" is not a failure, anything else is.
pub fn judge(e: io::Error) -> io::Result<bool> {
    match e.raw_os_error() {
        Some(libc::EINVAL) | Some(libc::ENOTSUP) => Ok(false),
        _ => Err(e),
    }
}

/// Which folder the path leads to right now, no link followed at its last step.
pub fn id_at(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(path).ok()?;
    m.file_type().is_dir().then(|| (m.dev(), m.ino()))
}
