//! Local NTFS/ReFS. Pin every directory on a write path without FILE_SHARE_DELETE.
//! Open reparse points themselves, never their targets. A failure to establish
//! identity is an error, never a fallback to size, timestamps or a path string.
use crate::walk::{Stamp, UNFINISHED};
use crate::ProblemKind;
use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::null_mut;
use std::rc::Rc;
use windows_sys::Win32::Foundation::{ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_LOCK_VIOLATION};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};
use windows_sys::Win32::System::IO::OVERLAPPED;

pub type Number = u128;
type Id = (u64, Number);
const RECALL: u32 = FILE_ATTRIBUTE_OFFLINE | FILE_ATTRIBUTE_RECALL_ON_OPEN | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS;
const FLAGS: u32 = FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_BACKUP_SEMANTICS;
const SHARED: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}
fn ok(rc: i32) -> io::Result<()> {
    if rc == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
fn wide(p: &OsStr) -> Vec<u16> {
    p.encode_wide().chain([0]).collect()
}
fn valid(name: &OsStr) -> bool {
    let n = name.to_string_lossy();
    if n.is_empty()
        || n.ends_with([' ', '.'])
        || n.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || n.chars().any(|c| c < ' ')
    {
        return false;
    }
    let stem = n.split('.').next().unwrap().trim_end_matches(' ').to_ascii_uppercase();
    !matches!(stem.as_str(), "CON" | "NUL" | "AUX" | "PRN" | "CONIN$" | "CONOUT$")
        && !["COM", "LPT"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|s| matches!(s, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
        })
}
/// Keep the native UTF-16 spelling for Explorer. Display escapes are never file names.
pub fn explorer_path(p: &Path) -> PathBuf {
    let path = crate::windows_path::ordinary(p.as_os_str().encode_wide().collect());
    PathBuf::from(OsString::from_wide(&path))
}

pub fn shown(p: &Path) -> String {
    crate::windows_path::display(p.as_os_str().encode_wide().collect())
}
pub fn numbered(name: &OsStr, n: u32) -> OsString {
    if n < 2 {
        return name.to_owned();
    }
    let mut v: Vec<_> = name.encode_wide().collect();
    let at = v.iter().rposition(|&x| x == b'.' as u16).filter(|&i| i > 0).unwrap_or(v.len());
    v.splice(at..at, format!(" ({n})").encode_utf16());
    OsString::from_wide(&v)
}
pub fn short_name(name: &OsStr) -> OsString {
    OsString::from_wide(&name.encode_wide().take(200).collect::<Vec<_>>())
}
pub fn plain_names(rel: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let suffix: Vec<_> = UNFINISHED.encode_utf16().collect();
    let mut parts = rel.components().peekable();
    while let Some(c) = parts.next() {
        let v: Vec<_> = c.as_os_str().encode_wide().collect();
        if parts.peek().is_some() && v.len() > suffix.len() && v.ends_with(&suffix) {
            out.push(OsString::from_wide(&v[..v.len() - suffix.len()]));
        } else {
            out.push(c);
        }
    }
    out
}
pub fn hint(e: &fs::DirEntry) -> u32 {
    // Directory enumeration is the only source of RECALL_ON_OPEN.
    e.metadata().map(|m| m.file_attributes()).unwrap_or(u32::MAX)
}
fn blocked(a: u32) -> Option<(ProblemKind, &'static str)> {
    if a == u32::MAX {
        return Some((ProblemKind::ReadError, "attributes unavailable"));
    }
    if a & RECALL != 0 {
        return Some((ProblemKind::CloudOnly, "not fully available locally"));
    }
    if a & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        let k = if a & FILE_ATTRIBUTE_DIRECTORY != 0 { ProblemKind::FolderUnreadable } else { ProblemKind::ReadError };
        return Some((k, "reparse point not followed"));
    }
    None
}
pub fn skip_before_open(name: &OsStr, a: u32) -> Option<(ProblemKind, &'static str)> {
    blocked(a).or_else(|| (!valid(name)).then_some((ProblemKind::ReadError, "unsupported Windows name")))
}
pub fn unavailable(m: &fs::Metadata) -> Option<(ProblemKind, &'static str)> {
    blocked(m.file_attributes())
}
pub fn cloud_only(name: &str, _: &fs::Metadata) -> bool {
    name.starts_with('.') && name.ends_with(".icloud") && name.len() > ".icloud".len() + 1
}
pub fn link_error(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::InvalidInput
}

// The class and buffer type must always agree. No bytes are inspected on failure.
macro_rules! info {
    ($f:expr, $class:ident, $ty:ty) => {{
        let mut v = <$ty>::default();
        ok(unsafe {
            GetFileInformationByHandleEx(
                ($f).as_raw_handle(),
                $class,
                (&mut v as *mut $ty).cast(),
                size_of::<$ty>() as u32,
            )
        })?;
        v
    }};
}
fn id(f: &File) -> io::Result<Id> {
    let i = info!(f, FileIdInfo, FILE_ID_INFO);
    let num = u128::from_le_bytes(i.FileId.Identifier);
    if num == 0 {
        return Err(invalid("missing file ID"));
    }
    Ok((i.VolumeSerialNumber, num))
}
fn times(f: &File, dir: bool) -> io::Result<FILE_BASIC_INFO> {
    let b = info!(f, FileBasicInfo, FILE_BASIC_INFO);
    if let Some((_, msg)) = blocked(b.FileAttributes) {
        return Err(invalid(msg));
    }
    if (b.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) != dir {
        return Err(invalid("object type changed"));
    }
    Ok(b)
}
fn details(f: &File) -> io::Result<(Stamp, u64)> {
    let b = times(f, false)?;
    let st = info!(f, FileStandardInfo, FILE_STANDARD_INFO);
    if st.DeletePending || st.EndOfFile < 0 || b.ChangeTime <= 0 {
        return Err(invalid("file is changing or lacks ChangeTime"));
    }
    let (dev, ino) = id(f)?;
    let ns = |t: i64| (i128::from(t) - 116_444_736_000_000_000) * 100;
    Ok((
        Stamp { dev, ino, size: st.EndOfFile as u64, mtime_ns: ns(b.LastWriteTime), ctime_ns: ns(b.ChangeTime) },
        u64::from(st.NumberOfLinks),
    ))
}
pub fn stamp(f: &File) -> io::Result<Stamp> {
    Ok(details(f)?.0)
}

fn handle(path: &Path, access: u32, share: u32, dir: bool) -> io::Result<File> {
    let f = OpenOptions::new().access_mode(access).share_mode(share).custom_flags(FLAGS).open(path)?;
    times(&f, dir)?;
    Ok(f)
}
fn attr(p: &Path, dir: bool) -> io::Result<File> {
    handle(p, FILE_READ_ATTRIBUTES, SHARED, dir)
}

fn local(path: &Path) -> io::Result<()> {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return Err(invalid("drive path required"));
    };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
        return Err(invalid("network and device paths unsupported"));
    };
    if !path.is_absolute()
        || path.components().any(|p| match p {
            Component::ParentDir | Component::CurDir => true,
            Component::Normal(n) => !valid(n),
            _ => false,
        })
    {
        return Err(invalid("invalid local path"));
    }
    let root = [drive as u16, 58, 92, 0];
    if !matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, DRIVE_FIXED | DRIVE_REMOVABLE) {
        return Err(invalid("local drive required"));
    }
    Ok(())
}
fn volume(f: &File) -> io::Result<()> {
    let mut buf = [0u16; 32];
    ok(unsafe {
        GetVolumeInformationByHandleW(
            f.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
        )
    })?;
    let name = String::from_utf16_lossy(&buf[..buf.iter().position(|&x| x == 0).unwrap_or(buf.len())]);
    if !matches!(name.as_str(), "NTFS" | "ReFS") {
        return Err(invalid("requires local NTFS or ReFS file IDs"));
    }
    Ok(())
}

pub fn canonicalize(p: &Path) -> io::Result<PathBuf> {
    // Refuse device paths and reserved names before Win32 normalizes them.
    if p.has_root() || p.is_absolute() {
        local(p)?;
    }
    let p = std::path::absolute(p)?;
    let guard = Dir::open(&p)?;
    volume(&guard.file)?;
    let full = fs::canonicalize(&p)?;
    local(&full)?;
    if id_at(&full) != Some(id(&guard.file)?) {
        return Err(invalid("folder moved"));
    }
    Ok(full)
}
pub fn resolve(p: &Path) -> io::Result<PathBuf> {
    // Collect must recognise a destination inside the old place even if
    // the last folders do not exist. Never walk past a denial or a link.
    let absolute = std::path::absolute(p)?;
    local(&absolute)?;
    for ancestor in absolute.ancestors() {
        match canonicalize(ancestor) {
            Ok(mut base) => {
                if ancestor != absolute {
                    base.push(absolute.strip_prefix(ancestor).unwrap());
                }
                return Ok(base);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, "no existing parent"))
}
pub fn free_bytes(p: &Path) -> io::Result<u64> {
    let mut n = 0;
    ok(unsafe { GetDiskFreeSpaceExW(wide(p.as_os_str()).as_ptr(), &mut n, null_mut(), null_mut()) })?;
    Ok(n)
}

pub fn list(p: &Path) -> io::Result<(fs::ReadDir, Dir)> {
    let guard = Dir::open(p)?;
    Ok((fs::read_dir(p)?, guard))
}
pub fn entry(p: &Path, _: &fs::Metadata) -> io::Result<(Stamp, u64)> {
    // The parent chain is already held by list().
    details(&stable(p)?)
}
fn parent(p: &Path) -> io::Result<Dir> {
    if !p.file_name().is_some_and(valid) {
        return Err(invalid("invalid file name"));
    }
    Dir::open(p.parent().ok_or_else(|| invalid("missing parent"))?)
}
// A writer can keep the NTFS times from settling until close. Never
// rely on the stamp of a file that someone still has open for writing.
fn stable(p: &Path) -> io::Result<File> {
    handle(p, FILE_READ_DATA | FILE_READ_ATTRIBUTES, FILE_SHARE_READ | FILE_SHARE_DELETE, false)
}
pub fn named(p: &Path) -> io::Result<Option<Stamp>> {
    let _guard = parent(p)?;
    Ok(Some(stamp(&stable(p)?)?))
}
impl Stamp {
    pub fn under(root: &Path, path: &Path) -> Option<Self> {
        path.strip_prefix(root).ok()?;
        named(path).ok()?
    }
}
pub fn open_plain(p: &Path) -> io::Result<File> {
    let _guard = parent(p)?;
    stable(p)
}
pub fn open_mark(p: &Path) -> io::Result<File> {
    handle(p, FILE_READ_DATA | FILE_READ_ATTRIBUTES, SHARED, false)
}
pub fn after_close(back: &File, copy: Stamp) -> io::Result<Stamp> {
    // NTFS can finish updating the times when the final writer closes. The
    // reopened file must be ours, then both full reads still have to match.
    let s = stamp(back)?;
    if (s.dev, s.ino, s.size) != (copy.dev, copy.ino, copy.size) {
        return Err(invalid("copy replaced"));
    }
    Ok(s)
}
// Write-through and File::sync_all (FlushFileBuffers). No unbuffered-read claim:
// FILE_FLAG_NO_BUFFERING also requires aligned buffers and sector-sized requests.
pub fn drop_cache(_: &File) {}

fn lock(f: &File, flags: u32) -> io::Result<()> {
    // Lock outside the payload, so another run can still read the sign.
    let mut at = OVERLAPPED::default();
    at.Anonymous.Anonymous.Offset = 1024;
    ok(unsafe { LockFileEx(f.as_raw_handle(), flags | LOCKFILE_FAIL_IMMEDIATELY, 0, 1, 0, &mut at) })
}
pub fn lock_mark(f: &File) -> io::Result<()> {
    lock(f, LOCKFILE_EXCLUSIVE_LOCK)
}
pub fn mark_busy(mark: &Path) -> bool {
    open_mark(mark).and_then(|f| lock(&f, 0)).is_err_and(|e| e.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32))
}

pub struct Dir {
    path: RefCell<PathBuf>,
    file: Rc<File>,
    // Descend replaces each parent. Retain all pins until the last child drops.
    parents: Vec<Rc<File>>,
}
impl Dir {
    fn pin(path: &Path, access: u32) -> io::Result<Rc<File>> {
        handle(path, FILE_TRAVERSE | FILE_READ_ATTRIBUTES | access, FILE_SHARE_READ | FILE_SHARE_WRITE, true)
            .map(Rc::new)
    }
    pub fn open(path: &Path) -> io::Result<Self> {
        local(path)?;
        let mut parents = Vec::new();
        for part in path.ancestors().skip(1).collect::<Vec<_>>().into_iter().rev() {
            parents.push(Self::pin(part, 0)?);
        }
        Ok(Self { path: RefCell::new(path.into()), file: Self::pin(path, 0)?, parents })
    }
    fn child(&self, n: &OsStr) -> io::Result<PathBuf> {
        if !valid(n) {
            return Err(invalid("unsupported Windows name"));
        }
        Ok(self.path.borrow().join(n))
    }
    fn sub_with(&self, n: &OsStr, access: u32) -> io::Result<Self> {
        let path = self.child(n)?;
        let mut parents = self.parents.clone();
        parents.push(self.file.clone());
        let file = Self::pin(&path, access)?;
        Ok(Self { path: RefCell::new(path), file, parents })
    }
    pub fn sub(&self, n: &OsStr) -> io::Result<Self> {
        self.sub_with(n, 0)
    }
    pub fn make(&self, n: &OsStr) -> io::Result<()> {
        fs::create_dir(self.child(n)?)
    }
    pub fn create(&self, n: &OsStr) -> io::Result<File> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(FLAGS | FILE_FLAG_WRITE_THROUGH)
            .open(self.child(n)?)
    }
    pub fn read(&self, n: &OsStr) -> io::Result<File> {
        open_mark(&self.child(n)?)
    }
    pub fn exists(&self, n: &OsStr) -> bool {
        self.child(n).is_ok_and(|p| p.symlink_metadata().is_ok())
    }
    pub fn stamp(&self, n: &OsStr) -> Option<Stamp> {
        stamp(&stable(&self.child(n).ok()?).ok()?).ok()
    }
    pub fn remove_own(&self, n: &OsStr, made: &Stamp) -> bool {
        let Ok(path) = self.child(n) else { return false };
        let Ok(f) = handle(&path, DELETE | FILE_READ_ATTRIBUTES, FILE_SHARE_READ, false) else { return false };
        if id(&f).ok() != Some((made.dev, made.ino)) {
            return false;
        }
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        unsafe {
            SetFileInformationByHandle(
                f.as_raw_handle(),
                FileDispositionInfo,
                (&info as *const FILE_DISPOSITION_INFO).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            ) != 0
        }
    }
    pub fn id(&self) -> Option<Id> {
        id(&self.file).ok()
    }
    pub fn id_of(&self, n: &OsStr) -> Option<Id> {
        id_at(&self.child(n).ok()?)
    }
    // There is no documented per-directory equivalent of Unix directory fsync.
    pub fn sync(&self) -> io::Result<bool> {
        Ok(false)
    }
}
pub fn judge(e: io::Error) -> io::Result<bool> {
    Err(e)
}
pub fn id_at(p: &Path) -> Option<Id> {
    id(&attr(p, true).ok()?).ok()
}
pub fn work_dir(top: &Dir, work: &OsStr) -> io::Result<Dir> {
    top.sub_with(work, DELETE)
}

fn rename(f: &File, dir: &Dir, name: &OsStr) -> io::Result<bool> {
    // Use the canonical extended-length DOS path. The destination directory and
    // its ancestors remain pinned, even though Win32 gets no RootDirectory.
    let path = dir.child(name)?;
    if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::VerbatimDisk(_))) {
        return Err(invalid("rename requires an absolute extended drive path"));
    }
    let units = wide(path.as_os_str());
    if units.len() > 32768 {
        return Err(invalid("rename path too long"));
    }
    // FileNameLength excludes the NUL. Keep the entire struct (including
    // FileName[1] and any ABI padding) plus the name bytes, as required by
    // FILE_RENAME_INFORMATION. Copy from the field offset, not sizeof.
    let offset = offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = (units.len() - 1) * size_of::<u16>();
    let size = size_of::<FILE_RENAME_INFO>() + bytes;
    debug_assert!(offset + units.len() * size_of::<u16>() <= size);
    let mut buf = vec![0usize; size.div_ceil(size_of::<usize>())];
    let p = buf.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    let result = unsafe {
        (*p).Anonymous.ReplaceIfExists = false;
        (*p).RootDirectory = null_mut();
        (*p).FileNameLength = bytes as u32;
        let dest = p.cast::<u8>().add(offset).cast::<u16>();
        std::ptr::copy_nonoverlapping(units.as_ptr(), dest, units.len());
        SetFileInformationByHandle(f.as_raw_handle(), FileRenameInfo, p.cast(), size as u32)
    };
    if result != 0 {
        return Ok(true);
    }
    let err = io::Error::last_os_error();
    match err.raw_os_error().map(|v| v as u32) {
        Some(ERROR_ALREADY_EXISTS | ERROR_FILE_EXISTS) => Ok(false),
        _ => Err(io::Error::new(err.kind(), format!("FileRenameInfo ({bytes} bytes of UTF-16): {err}"))),
    }
}
pub fn place(dir: &Dir, from: &OsStr, name: &OsStr, copy: &Stamp) -> io::Result<bool> {
    let f = handle(&dir.child(from)?, DELETE | FILE_READ_ATTRIBUTES, FILE_SHARE_READ, false)?;
    if stamp(&f)? != *copy {
        return Err(invalid("temporary file changed"));
    }
    rename(&f, dir, name)
}
pub fn before_finish(mark: &mut Option<File>) {
    // The sign remains on disk while the folder changes name. Windows may
    // refuse this rename if a child file still has an open handle.
    drop(mark.take());
}
pub fn finish(top: &Dir, root: &Dir, _: &OsStr, name: &OsStr) -> io::Result<bool> {
    let path = top.child(name)?;
    if !rename(&root.file, top, name)? {
        return Ok(false);
    }
    root.path.replace(path);
    Ok(true)
}

#[test]
fn unsupported_names_and_cloud_flags_stop_before_open() {
    for s in ["NUL", "con.txt", "a.", "a ", "LPT1.prn", "com²", "file:stream", ".."] {
        assert!(!valid(OsStr::new(s)), "{s}");
    }
    for a in [FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_OFFLINE] {
        assert_eq!(skip_before_open(OsStr::new("file"), a).unwrap().0, ProblemKind::CloudOnly);
    }
    assert!(skip_before_open(OsStr::new("OneDrive"), FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT).is_some());
}

#[test]
fn rename_a_file_then_its_pinned_folder_without_replacing_a_neighbour() {
    let lab = tempfile::tempdir().unwrap();
    let base = canonicalize(lab.path()).unwrap();
    let top = Dir::open(&base).unwrap();
    let work = OsStr::new("working");
    top.make(work).unwrap();
    let root = work_dir(&top, work).unwrap();
    let part = OsStr::new("test.partial");
    let source = base.join(work).join(part);
    fs::write(&source, b"ours").unwrap();
    fs::write(base.join(work).join("taken"), b"keep").unwrap();
    let s = root.stamp(part).unwrap();
    assert!(!place(&root, part, OsStr::new("taken"), &s).expect("collision on file rename"));
    assert_eq!(fs::read(base.join(work).join("taken")).unwrap(), b"keep");
    assert_eq!(fs::read(&source).unwrap(), b"ours");
    assert!(place(&root, part, OsStr::new("new"), &s).expect("file rename"));
    assert!(finish(&top, &root, work, OsStr::new("finished")).expect("directory rename"));
    assert_eq!(fs::read(base.join("finished").join("new")).unwrap(), b"ours");
    assert_eq!(fs::read(base.join("finished").join("taken")).unwrap(), b"keep");
    assert!(!source.exists());
}
