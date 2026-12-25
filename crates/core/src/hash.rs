//! Reading file content: a sample (both ends) and the whole file. Nothing here writes.
use crate::walk::{kind_of, FileEntry, Stamp};
use crate::ProblemKind;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub type Hash = [u8; 32];
/// The sample is this much from the start and this much from the end.
pub const PART: u64 = 64 * 1024;
const BLOCK: usize = 1024 * 1024;

/// Called before a file is opened for reading. Tests use it to pull a file away or to play a bad sector.
pub type ReadHook = dyn Fn(&Path) -> Option<io::Error> + Send + Sync;

pub enum Fail {
    Cancelled,
    Problem(ProblemKind, String),
}

impl From<io::Error> for Fail {
    fn from(e: io::Error) -> Self {
        Fail::Problem(kind_of(&e), e.to_string())
    }
}

pub struct Reader<'a> {
    pub cancel: &'a AtomicBool,
    pub hook: Option<&'a ReadHook>,
    /// Bytes actually read from the disks.
    pub bytes: u64,
    buf: Vec<u8>,
    /// Looked at with every block read, so that a clock set back and forth again between two files does not pass.
    clock: &'a crate::clock::Clock,
}

impl<'a> Reader<'a> {
    pub fn new(cancel: &'a AtomicBool, hook: Option<&'a ReadHook>, clock: &'a crate::clock::Clock) -> Self {
        Reader { cancel, hook, bytes: 0, buf: vec![0; BLOCK], clock }
    }

    fn open(&self, e: &FileEntry) -> Result<File, Fail> {
        if let Some(h) = self.hook {
            if let Some(err) = h(&e.path) {
                return Err(err.into());
            }
        }
        // A link put in place of the file is not followed, and the file we got must be the very one that was listed.
        let f = open_plain(&e.path)?;
        Self::same(&f, e)?;
        Ok(f)
    }

    fn feed(&mut self, f: &mut File, h: &mut blake3::Hasher, mut left: u64, tick: &mut dyn FnMut(u64)) -> Result<u64, Fail> {
        let mut got = 0u64;
        while left > 0 {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(Fail::Cancelled);
            }
            self.clock.look();
            let want = left.min(BLOCK as u64) as usize;
            let n = match f.read(&mut self.buf[..want]) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            h.update(&self.buf[..n]);
            self.bytes += n as u64;
            got += n as u64;
            left -= n as u64;
            tick(n as u64);
        }
        Ok(got)
    }

    /// The file must still be what the listing saw. Otherwise what we read is a mix of two versions.
    fn same(f: &File, e: &FileEntry) -> Result<(), Fail> {
        if Stamp::of(&f.metadata()?) != e.stamp() {
            return Err(Fail::Problem(ProblemKind::Changed, String::new()));
        }
        Ok(())
    }

    /// After reading: the open file is untouched, and its name still leads to it and not to a file swapped in meanwhile.
    fn still(f: &File, e: &FileEntry) -> Result<(), Fail> {
        Self::same(f, e)?;
        match e.path.symlink_metadata() {
            Ok(m) if m.file_type().is_file() && Stamp::of(&m) == e.stamp() => Ok(()),
            Ok(_) => Err(Fail::Problem(ProblemKind::Changed, String::new())),
            Err(_) => Err(Fail::Problem(ProblemKind::Vanished, String::new())),
        }
    }

    /// Hash of both ends. For a file no longer than two samples this is the hash of the whole file (`true`).
    pub fn sample(&mut self, e: &FileEntry) -> Result<(Hash, bool), Fail> {
        let mut f = self.open(e)?;
        let mut h = blake3::Hasher::new();
        let whole = e.size <= 2 * PART;
        let got = if whole {
            self.feed(&mut f, &mut h, u64::MAX, &mut |_| {})?
        } else {
            let a = self.feed(&mut f, &mut h, PART, &mut |_| {})?;
            f.seek(SeekFrom::Start(e.size - PART))?;
            a + self.feed(&mut f, &mut h, PART, &mut |_| {})?
        };
        if got != if whole { e.size } else { 2 * PART } {
            return Err(Fail::Problem(ProblemKind::Changed, String::new()));
        }
        Self::still(&f, e)?;
        Ok((*h.finalize().as_bytes(), whole))
    }

    /// Hash of every byte.
    pub fn whole(&mut self, e: &FileEntry, tick: &mut dyn FnMut(u64)) -> Result<Hash, Fail> {
        let mut f = self.open(e)?;
        let mut h = blake3::Hasher::new();
        let got = self.feed(&mut f, &mut h, u64::MAX, tick)?;
        if got != e.size {
            return Err(Fail::Problem(ProblemKind::Changed, String::new()));
        }
        Self::still(&f, e)?;
        Ok(*h.finalize().as_bytes())
    }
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
