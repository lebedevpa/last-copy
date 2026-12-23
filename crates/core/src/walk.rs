//! Lists one place without changing it and without following links.
use crate::{Error, Problem, ProblemKind, SkipReason};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub path: PathBuf,
    pub size: u64,
    pub dev: u64,
    pub ino: u64,
    pub nlink: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
}

/// What makes a file "the same file as before": where it lives on the disk, its size and both of its times.
/// The change time cannot be set back by ordinary tools, so a file edited and re-dated still gets a new stamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    pub mtime_ns: i128,
    pub ctime_ns: i128,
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

impl FileEntry {
    pub fn stamp(&self) -> Stamp {
        Stamp { dev: self.dev, ino: self.ino, size: self.size, mtime_ns: self.mtime_ns, ctime_ns: self.ctime_ns }
    }
}

/// Whether the path is a trash can or lies in one.
pub fn in_trash(path: &Path) -> bool {
    let mut parent: Option<String> = None;
    for c in path.components() {
        let name = lower(c.as_os_str());
        if junk_dir(&name, parent.as_deref()) == Some(SkipReason::Trash) {
            return true;
        }
        parent = Some(name);
    }
    false
}

/// A collection of ours that was never finished carries this at the end of its folder's name.
pub const UNFINISHED: &str = " (not finished, Last Copy)";
/// And this file inside it, from the first moment to the very last step. The name can be changed by a file manager
/// or a sync program; the file stays. While the collection runs, the file is held locked.
pub const MARK: &str = ".last-copy-not-finished";
/// What the file holds, to the byte. Only a plain file with exactly this content is the sign: an empty file, a
/// folder or somebody's own notes under that name hide nothing.
pub const SIGN: &[u8] = b"Last Copy: this collection is not finished.\n";
/// A file that is still being written carries this ending, so it never looks like a whole file.
pub const PARTIAL: &str = ".last-copy-partial";

/// What a folder says about itself.
#[derive(Clone, Debug)]
pub enum Left {
    /// A collection was interrupted here.
    Unfinished,
    /// A collection is being written here right now.
    Active,
    /// Something that may be the sign lies here and could not be read (no permission, a disk error). Doubt counts as
    /// "the sign is there": nothing in the folder is a copy, and no collection is put into it. The problem names
    /// the file and the error.
    Unsure(Problem),
}

/// What the file `path`, named like the sign, turned out to be.
pub enum Sign {
    Ours,
    /// Not there, or something else under that name: a folder, a link, other content.
    No,
    /// A plain file of exactly our length that could not be read.
    Unsure(io::Error),
}

pub fn sign_at(path: &Path) -> Sign {
    use std::io::Read;
    let m = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Sign::No,
        Err(e) => return Sign::Unsure(e),
    };
    if !m.file_type().is_file() || m.len() != SIGN.len() as u64 {
        return Sign::No;
    }
    let mut held = Vec::new();
    match fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).and_then(|f| f.take(SIGN.len() as u64 + 1).read_to_end(&mut held)) {
        Ok(_) if held == SIGN => Sign::Ours,
        Ok(_) => Sign::No,
        // swapped for a link or gone since we looked: then it is not our file
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) || e.kind() == io::ErrorKind::NotFound => Sign::No,
        Err(e) => Sign::Unsure(e),
    }
}

/// Whether `dir` itself is the folder of a collection that is not finished.
pub fn left(dir: &Path) -> Option<Left> {
    use std::os::fd::AsRawFd;
    let mark = dir.join(MARK);
    match sign_at(&mark) {
        Sign::No => dir.file_name().is_some_and(|n| n.as_encoded_bytes().ends_with(UNFINISHED.as_bytes())).then_some(Left::Unfinished),
        Sign::Unsure(e) => Some(Left::Unsure(Problem { path: mark, kind: kind_of(&e), detail: e.to_string() })),
        Sign::Ours => {
            // The run that writes here holds the lock for as long as it lives. Where locks do not work (some network
            // disks) a running collection simply reads as an interrupted one.
            let busy = fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(&mark).is_ok_and(|f| unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EWOULDBLOCK));
            Some(if busy { Left::Active } else { Left::Unfinished })
        }
    }
}

impl Walked {
    /// Records a folder that is, or may be, a collection not finished.
    pub fn note(&mut self, dir: PathBuf, state: Left) {
        match state {
            Left::Unfinished => self.unfinished.push(dir),
            Left::Active => self.active.push(dir),
            Left::Unsure(problem) => {
                self.unfinished.push(dir);
                self.problems.push(problem);
            }
        }
    }
}

/// The nearest folder, from `path` itself upwards, that is a collection not finished.
pub fn left_above(path: &Path) -> Option<(PathBuf, Left)> {
    path.ancestors().find_map(|a| left(a).map(|l| (a.to_path_buf(), l)))
}

#[derive(Default)]
pub struct Walked {
    /// Folders left by a collection of ours that was interrupted. Their content is not listed.
    pub unfinished: Vec<PathBuf>,
    /// Folders a collection is being written into right now. Their content is not listed either.
    pub active: Vec<PathBuf>,
    pub files: Vec<FileEntry>,
    pub problems: Vec<Problem>,
    pub skipped: BTreeMap<SkipReason, (u64, u64)>,
}

pub fn kind_of(e: &io::Error) -> ProblemKind {
    match e.kind() {
        io::ErrorKind::PermissionDenied => ProblemKind::NoAccess,
        io::ErrorKind::NotFound => ProblemKind::Vanished,
        _ => ProblemKind::ReadError,
    }
}

fn lower(name: &std::ffi::OsStr) -> String {
    name.to_string_lossy().to_lowercase()
}

/// Folders whose whole content is not the person's files.
fn junk_dir(name: &str, parent: Option<&str>) -> Option<SkipReason> {
    match name {
        ".trashes" | ".trash" | "$recycle.bin" | "recycler" | "recycled" => Some(SkipReason::Trash),
        "trash" if parent == Some("share") => Some(SkipReason::Trash),
        ".spotlight-v100" | ".fseventsd" | ".documentrevisions-v100" | ".temporaryitems" | "system volume information" => Some(SkipReason::System),
        ".cache" | "__pycache__" | ".thumbnails" => Some(SkipReason::Cache),
        "caches" if parent == Some("library") => Some(SkipReason::Cache),
        _ if name.starts_with(".trash-") => Some(SkipReason::Trash),
        _ => None,
    }
}

/// Service files that every system recreates on its own.
fn junk_file(name: &str) -> Option<SkipReason> {
    match name {
        ".ds_store" | "thumbs.db" | "ehthumbs.db" | "desktop.ini" | ".localized" => Some(SkipReason::System),
        _ if name.starts_with("._") => Some(SkipReason::System),
        _ => None,
    }
}

/// A file that lives only in iCloud: reading it would download it, so it is reported instead.
fn cloud_only(name: &str, _meta: &fs::Metadata) -> bool {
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

/// `root` must be canonical. `exclude` is the other place when it sits inside this one.
/// `skip_unfinished` is set for the new place. There a file with our "still being written" ending is never listed,
/// wherever it lies: half a file is no copy. And a folder of a collection that is not finished is named in the result and not entered,
/// at any depth and whatever it is called now: what lies in it may be half a file. The one exception is such a folder
/// that holds the other place (`exclude`): it is passed through in silence, because naming it would point at the
/// folder that holds the person's originals.
/// In the old place such a folder is listed like any other, its files are the person's to rescue; only our own
/// half-written pieces in it are left out and counted under `SkipReason::Partial`.
pub fn walk(root: &Path, exclude: Option<&Path>, skip_unfinished: bool, cancel: &AtomicBool, tick: &mut dyn FnMut(u64)) -> Result<Walked, Error> {
    let mut out = Walked::default();
    // (folder, junk kind, whether it is or lies inside a collection of ours that was not finished)
    let mut stack: Vec<(PathBuf, Option<SkipReason>, bool)> = vec![(root.to_path_buf(), None, !skip_unfinished && left_above(root).is_some())];
    let mut seen = 0u64;
    while let Some((dir, junk, ours)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let rd = match fs::read_dir(&dir) {
            Ok(rd) => rd,
            Err(e) => {
                // Reported whatever the folder is called: a name that looks like junk proves nothing about what we could not see.
                out.problems.push(Problem { path: dir, kind: ProblemKind::FolderUnreadable, detail: e.to_string() });
                continue;
            }
        };
        let mut names = Vec::new();
        for ent in rd {
            match ent {
                Ok(ent) => names.push(ent.file_name()),
                Err(e) => {
                    out.problems.push(Problem { path: dir.clone(), kind: ProblemKind::FolderUnreadable, detail: e.to_string() });
                    break;
                }
            }
        }
        names.sort();
        let parent = dir.file_name().map(lower);
        let mut subdirs = Vec::new();
        for name in names {
            let path = dir.join(&name);
            let low = lower(&name);
            let meta = match fs::symlink_metadata(&path) {
                Ok(m) => m,
                Err(e) => {
                    if junk.is_none() {
                        out.problems.push(Problem { path, kind: kind_of(&e), detail: e.to_string() });
                    }
                    continue;
                }
            };
            let ft = meta.file_type();
            if ft.is_dir() {
                if exclude == Some(path.as_path()) {
                    continue;
                }
                if skip_unfinished {
                    if let Some(state) = left(&path) {
                        if !exclude.is_some_and(|e| e.starts_with(&path)) {
                            out.note(path, state);
                        }
                        continue;
                    }
                }
                let j = junk.or_else(|| junk_dir(&low, parent.as_deref()));
                let inner = ours || (!skip_unfinished && left(&path).is_some());
                subdirs.push((path, j, inner));
                continue;
            }
            seen += 1;
            if seen % 256 == 0 {
                tick(seen);
            }
            let mut skip = |why: SkipReason, bytes: u64| {
                let s = out.skipped.entry(why).or_insert((0, 0));
                s.0 += 1;
                s.1 += bytes;
            };
            if let Some(why) = junk {
                skip(why, if ft.is_file() { meta.len() } else { 0 });
            } else if ft.is_symlink() {
                // The content behind a link is not copied by us and not counted as present. A link that stays inside this
                // place points at a file we check anyway; any other link is named so the person can look at it.
                let inside = fs::canonicalize(&path).map(|t| t.starts_with(root)).unwrap_or(false);
                skip(if inside { SkipReason::LinkInside } else { SkipReason::LinkOutside }, 0);
            } else if ft.is_fifo() || ft.is_socket() || ft.is_block_device() || ft.is_char_device() || !ft.is_file() {
                skip(SkipReason::Special, 0);
            } else if let Some(why) = junk_file(&low) {
                skip(why, meta.len());
            } else if low == MARK && matches!(sign_at(&path), Sign::Ours) {
                // Our sign is no file of the person. Anything else under that name is: it is listed like any file.
                skip(SkipReason::System, meta.len());
            } else if skip_unfinished && name.as_encoded_bytes().ends_with(PARTIAL.as_bytes()) {
                // in the new place: never a twin of anything
            } else if ours && name.as_encoded_bytes().ends_with(PARTIAL.as_bytes()) {
                skip(SkipReason::Partial, meta.len());
            } else if cloud_only(&low, &meta) {
                // Asked before "is it empty": a placeholder of a cloud file may well have no bytes of its own.
                out.problems.push(Problem { path, kind: ProblemKind::CloudOnly, detail: String::new() });
            } else if meta.len() == 0 {
                // An empty file holds nothing that could be lost. It is neither a loss nor a match: it is counted and left out.
                skip(SkipReason::Empty, 0);
            } else {
                out.files.push(FileEntry {
                    path,
                    size: meta.len(),
                    dev: meta.dev(),
                    ino: meta.ino(),
                    nlink: meta.nlink(),
                    mtime_ns: meta.mtime() as i128 * 1_000_000_000 + meta.mtime_nsec() as i128,
                    ctime_ns: meta.ctime() as i128 * 1_000_000_000 + meta.ctime_nsec() as i128,
                });
            }
        }
        // Depth first, in name order: on a spinning disk neighbours in a folder tend to be neighbours on the platter.
        stack.extend(subdirs.into_iter().rev());
    }
    tick(seen);
    Ok(out)
}
