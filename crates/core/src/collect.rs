//! Copies what exists only in the old place into a brand-new folder and proves every copy by reading it back.
//!
//! Every collection gets a folder of its own, made here, inside the folder the person picked. While the work goes on
//! the folder's name says "not finished" and a locked file inside it says the same; the real name comes at the end and
//! the file is removed as the very last step. There is no continuing an interrupted collection: a new one starts in
//! a new folder. Before the name is given and before any copy is reported, the folder we hold open must still be
//! what the path leads to: a folder moved or renamed meanwhile is neither renamed nor reported by its old address.
//! So this file never has to
//! - believe anything it finds on the disk from an earlier run,
//! - write into a folder that holds anything it did not put there itself,
//! - delete anything, except a file of its own that it began a moment ago and could not finish.
use crate::clock::{rests, settle, Clock};
use crate::dirs::{id_at, judge, Dir};
use crate::hash::{open_plain, Hash};
use crate::walk::{kind_of, left, left_above, Stamp, MARK, PARTIAL, SIGN, UNFINISHED};
use crate::{resolve, Error, Missing, Phase, Problem, ProblemKind, Progress, Report};
use std::collections::HashSet;
use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, UNIX_EPOCH};

/// The folder a collection is called once it is finished. A second one next to it gets " 2", and so on.
pub const FOLDER: &str = "Only on the old disk";
const RESERVE: u64 = 32 * 1024 * 1024;
const BLOCK: usize = 1024 * 1024;
const NEAR_DATE: &str = "new folder: the date of this file is too close to this computer's clock to prove that the copy stayed untouched";

#[derive(Default)]
pub struct CollectOptions {
    /// Tests: pretend the new folder's disk has this many free bytes.
    pub free_space: Option<u64>,
    /// Tests: called after each block written, with the path of the file being written.
    pub write_hook: Option<Box<dyn Fn(&Path) + Send + Sync>>,
    /// Tests: called after each block read back from the copy.
    pub verify_hook: Option<Box<dyn Fn(&Path) + Send + Sync>>,
    /// Tests: called after each block of the last reading, when every copy has its name and has rested.
    pub reread_hook: Option<Box<dyn Fn(&Path) + Send + Sync>>,
    /// Tests: called for each copy at the very last look, before that copy is looked at.
    pub last_look_hook: Option<Box<dyn Fn(&Path) + Send + Sync>>,
    /// Tests: the answer of the disk when asked to keep a folder (an error number), instead of asking it.
    pub flush_hook: Option<Box<dyn Fn() -> Option<i32> + Send + Sync>>,
}

#[derive(Debug, Default)]
pub struct Collected {
    /// The folder made for this collection. Its name ends in "(not finished, Last Copy)" unless `finished`.
    pub folder: PathBuf,
    /// Everything went through and the folder has its real name. Otherwise the folder stays as it is, clearly named,
    /// for the person to look at and remove: we do not delete it.
    pub finished: bool,
    /// The person pressed Stop.
    pub stopped: bool,
    /// (where it was in the old place, where the copy is). Every copy here was read once more from the disk, under
    /// its real name, to the end, after its stamp had rested, and was looked at again at the very end: it is in
    /// the folder and is the file we proved. Also in a collection that was stopped: what was not read again to the
    /// end is in `unproven`, never here.
    pub copied: Vec<(PathBuf, PathBuf)>,
    /// (where it was in the old place, where the copy is) for copies that were written and got their names, but
    /// that Stop left without the last reading: read back once before the name, not compared since. They are in
    /// the folder with an untouched stamp and are not vouched for. Only a stopped collection has them.
    pub unproven: Vec<(PathBuf, PathBuf)>,
    /// Could not be copied, or the copy did not survive until the end.
    pub failed: Vec<Problem>,
    /// Not copied: the file in the old place is not, or did not stay, what the check saw. Never counted as a success.
    pub changed: Vec<Problem>,
    /// Bytes of the copies in `copied`.
    pub bytes: u64,
    /// The folder, or a folder above it, was moved or renamed while we wrote. The files are wherever it went; we do not
    /// know that address, so `copied` is empty and `folder` is only where the folder used to be.
    pub moved: bool,
    /// The disk refused to confirm that the names in the folder are kept (fsync of a folder failed). Nothing is
    /// reported as copied then.
    pub not_flushed: bool,
    /// While we wrote, the picked folder or a folder above it became an unfinished collection (its sign arrived
    /// there), or a sign arrived in the collection's own folder after ours had come off. Everything inside is hidden from every later check, so nothing is reported as copied.
    pub sign_above: Option<PathBuf>,
    /// The folder got its real name, and then, before we were done, a copy in it was changed or went away, or the
    /// folder it lies in got a sign of an unfinished collection.
    pub late: bool,
    /// The disk failed after the sign had come off, and the sign could not be put back. The folder has its real name,
    /// looks finished and is not confirmed: nothing is counted. The next check reads the files themselves and may
    /// find twins there, which is then true of what it read.
    pub sign_lost: bool,
    /// The clock of this computer fell behind at some point between the first write and the very last look. File
    /// times could then not tell a changed copy from an untouched one: nothing is reported as copied and `finished`
    /// is false. The folder keeps its "not finished" name and its sign, unless the clock fell behind only after the
    /// folder had got its real name: then it has that name, looks finished and is not confirmed.
    pub clock_back: bool,
}

fn io_err(e: io::Error) -> Error {
    Error::Io(e.to_string())
}

fn free_bytes(p: &Path) -> io::Result<u64> {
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
fn drop_cache(f: &File) {
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::fd::AsRawFd;
        libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
    }
    #[cfg(target_os = "macos")]
    unsafe {
        use std::os::fd::AsRawFd;
        libc::fcntl(f.as_raw_fd(), libc::F_NOCACHE, 1);
    }
    let _ = f;
}

enum CopyFail {
    Cancelled,
    /// The old file could not be read.
    Source(io::Error),
    /// The old file is not, or did not stay, the file the check saw.
    Changed,
    /// The new folder could not be written, or the copy did not read back the same.
    Dest(String),
}

fn dest_err(e: io::Error) -> CopyFail {
    CopyFail::Dest(e.to_string())
}

struct Job<'a> {
    cancel: &'a AtomicBool,
    opts: &'a CollectOptions,
    buf: Vec<u8>,
    clock: &'a Clock,
}

/// What a copy in progress has to say.
enum Note {
    Wrote(u64),
    Read(u64),
    Waiting,
}

impl Job<'_> {
    /// Copies the old file `src`, which must be the file with `stamp`, into the new file `name` in `dir`, then reads
    /// the copy back. Returns what the proven copy looks like on the disk.
    ///
    /// Three things are held together here: the hash of the bytes that were actually written; the old file's stamp
    /// before the first byte and after the last; and the copy's stamp, taken before it is read back and compared after.
    fn copy_proven(&mut self, src: &Path, stamp: &Stamp, expect: Option<Hash>, dir: &Dir, name: &OsStr, shown_as: &Path, made: &mut Option<Stamp>, tick: &mut dyn FnMut(Note)) -> Result<(Stamp, Hash), CopyFail> {
        // The stamp of the old file was taken by the check, maybe a moment after the file was last touched. Before
        // the first byte is read it must have rested: only then does a change made during the copying move it.
        let seen = settle(self.clock, [stamp.mtime_ns, stamp.ctime_ns].into_iter(), self.cancel, &mut || tick(Note::Waiting)).map_err(|_| CopyFail::Cancelled)?;
        // No link is followed, and the file we hold open must be the one the check saw: same place on the disk,
        // same size, same times. A file edited, replaced or swapped for a link since then is not that file.
        let mut from = open_plain(src).map_err(|e| if e.raw_os_error() == Some(libc::ELOOP) { CopyFail::Changed } else { CopyFail::Source(e) })?;
        if Stamp::of(&from.metadata().map_err(CopyFail::Source)?) != *stamp {
            return Err(CopyFail::Changed);
        }
        let mut to = dir.create(name).map_err(dest_err)?;
        *made = Some(Stamp::of(&to.metadata().map_err(dest_err)?));
        let mut h = blake3::Hasher::new();
        let mut written = 0u64;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(CopyFail::Cancelled);
            }
            let n = match from.read(&mut self.buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(CopyFail::Source(e)),
            };
            h.update(&self.buf[..n]);
            to.write_all(&self.buf[..n]).map_err(dest_err)?;
            written += n as u64;
            self.clock.look();
            tick(Note::Wrote(n as u64));
            if let Some(hook) = &self.opts.write_hook {
                hook(shown_as);
            }
        }
        let wrote = *h.finalize().as_bytes();
        // The old file must have stayed untouched from the first byte to the last, or the check must have read this
        // very content whole (then the hash proves it). Anything else may be a mix of two versions: not a copy.
        // The stamp is a witness only if it had rested before the first byte and the clock did not fall behind since.
        let after = Stamp::of(&from.metadata().map_err(CopyFail::Source)?);
        let untouched = after == *stamp && rests(stamp, seen, self.clock.look()) && !self.clock.went_back();
        if written != stamp.size || !(untouched || expect == Some(wrote)) {
            return Err(CopyFail::Changed);
        }
        to.sync_all().map_err(dest_err)?;
        if stamp.mtime_ns >= 0 {
            let _ = to.set_modified(UNIX_EPOCH + Duration::new((stamp.mtime_ns / 1_000_000_000) as u64, (stamp.mtime_ns % 1_000_000_000) as u32));
        }
        // What the copy looks like now, before anyone reads it back. A change made during or after the reading below
        // moves this stamp, and both the comparison here and the last look at the end of the run will see it.
        let copy = Stamp::of(&to.metadata().map_err(dest_err)?);
        drop_cache(&to);
        drop(to);
        let mut back = dir.read(name).map_err(dest_err)?;
        drop_cache(&back);
        let mut h = blake3::Hasher::new();
        let mut read = 0u64;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(CopyFail::Cancelled);
            }
            let n = match back.read(&mut self.buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(dest_err(e)),
            };
            h.update(&self.buf[..n]);
            read += n as u64;
            if let Some(hook) = &self.opts.verify_hook {
                hook(shown_as);
            }
        }
        if read != written || *h.finalize().as_bytes() != wrote || Stamp::of(&back.metadata().map_err(dest_err)?) != copy {
            return Err(CopyFail::Dest("the copy does not read back the same".into()));
        }
        Ok((copy, wrote))
    }

    /// The last reading of a copy: under its real name, after its stamp has rested, from the disk. The file must be
    /// the one we named (`stamp`) before the first byte and after the last, and its bytes must be the bytes written.
    /// `Ok(false)`: it is not.
    fn reread(&mut self, dir: &Dir, name: &OsStr, stamp: &Stamp, wrote: &Hash, shown_as: &Path, tick: &mut dyn FnMut(Note)) -> Result<bool, CopyFail> {
        let Ok(mut back) = dir.read(name) else { return Ok(false) };
        if back.metadata().map(|m| Stamp::of(&m)).ok() != Some(*stamp) {
            return Ok(false);
        }
        drop_cache(&back);
        let mut h = blake3::Hasher::new();
        let mut read = 0u64;
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err(CopyFail::Cancelled);
            }
            let n = match back.read(&mut self.buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Ok(false),
            };
            h.update(&self.buf[..n]);
            read += n as u64;
            self.clock.look();
            tick(Note::Read(n as u64));
            if let Some(hook) = &self.opts.reread_hook {
                hook(shown_as);
            }
        }
        Ok(read == stamp.size && h.finalize().as_bytes() == wrote && back.metadata().map(|m| Stamp::of(&m)).ok() == Some(*stamp) && dir.stamp(name) == Some(*stamp))
    }
}

/// The folders from the collection's own folder down to `rel`'s parent, each opened by name through the one above.
/// With `make`, missing ones are created. A link anywhere on the way is an error.
fn descend(root: &Dir, rel: &Path, make: Option<&mut dyn FnMut(&Dir)>) -> io::Result<Option<Dir>> {
    let mut make = make;
    let mut cur: Option<Dir> = None;
    let parts: Vec<Component> = rel.parent().map(|p| p.components().collect()).unwrap_or_default();
    for c in parts {
        let Component::Normal(name) = c else { return Err(io::Error::new(io::ErrorKind::InvalidInput, "path leaves the folder")) };
        let here = cur.as_ref().unwrap_or(root);
        if let Some(keep) = make.as_mut() {
            match here.make(name) {
                // a folder made on the way is a name in the folder above it: that one is asked to keep it
                Ok(()) => keep(here),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        cur = Some(here.sub(name)?);
    }
    Ok(cur)
}

/// The place of a file inside the collection. A folder in the old place may itself be a collection of ours that was
/// never finished; its files are rescued like any others, but the folder's "not finished" ending is not carried
/// over: under that name every later check would pass the new copies by.
fn plain_names(rel: &Path) -> PathBuf {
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

/// Copies every item of `report.only_old` into a new folder inside `parent`.
pub fn collect(report: &Report, parent: &Path, opts: &CollectOptions, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<Collected, Error> {
    let all: Vec<&Missing> = report.only_old.iter().collect();
    collect_items(report, &all, parent, opts, cancel, progress)
}

/// The same for a chosen part of the list.
///
/// `parent` is the folder the person picked; it may hold anything, we touch none of it. Inside it a new folder is
/// made, named "Only on the old disk" (with a number if that name is taken). `parent` may not be inside the old place.
pub fn collect_items(report: &Report, items: &[&Missing], parent: &Path, opts: &CollectOptions, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<Collected, Error> {
    let old_root = report.old_root.as_path();
    let parent = resolve(parent).map_err(io_err)?;
    if parent.starts_with(old_root) {
        return Err(Error::DestInsideOld);
    }
    if !parent.is_dir() {
        return Err(Error::NotAFolder(parent));
    }
    if let Some((dir, _)) = left_above(&parent) {
        return Err(Error::DestUnfinished(dir));
    }
    // Does it fit? Said before a single byte is written.
    let needed: u64 = items.iter().map(|m| m.size).sum();
    let available = match opts.free_space {
        Some(v) => v,
        None => free_bytes(&parent).map_err(io_err)?.saturating_sub(RESERVE),
    };
    if needed > available {
        return Err(Error::NoSpace { needed, available });
    }

    // A folder nobody has: the first free number, and the folder is made with "fail if the name exists".
    let top = Dir::open(&parent).map_err(io_err)?;
    // From the first write to the last look the wall clock is watched: file times mean something only while it does
    // not go back.
    let clock = Clock::start();
    // Right before the first write: the folder we hold open, and every folder above it, must not be the old place,
    // whatever it is called now. The old place is known by where it is on the disk, as the check saw it.
    let olds = [report.old_id, id_at(old_root)];
    if std::iter::once(top.id()).chain(parent.ancestors().map(id_at)).any(|id| id.is_some() && olds.contains(&id)) {
        return Err(Error::DestInsideOld);
    }
    let name_of = |n: u32| OsString::from(if n < 2 { FOLDER.to_string() } else { format!("{FOLDER} {n}") });
    let unfinished = |n: u32| {
        let mut s = name_of(n);
        s.push(UNFINISHED);
        s
    };
    let mut number = 1u32;
    let work = loop {
        if !top.exists(&name_of(number)) {
            match top.make(&unfinished(number)) {
                Ok(()) => break unfinished(number),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(io_err(e)),
            }
        }
        number += 1;
    };
    let root = top.sub(&work).map_err(io_err)?;
    // The sign that this folder is not finished, inside it, before anything else: a name can be changed from outside.
    // It stays locked while we work, so a check running meanwhile can tell a live collection from an abandoned one.
    let mark = {
        use std::os::fd::AsRawFd;
        let mut f = root.create(OsStr::new(MARK)).map_err(io_err)?;
        f.write_all(SIGN).map_err(io_err)?;
        f.sync_all().map_err(io_err)?;
        unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        f
    };
    let mark_stamp = Stamp::of(&mark.metadata().map_err(io_err)?);
    let (top_id, root_id) = (top.id(), root.id());
    // True while the path still leads, step by step, to the very folders we hold open.
    let in_place = |name: &OsStr| root_id.is_some() && top_id.is_some() && id_at(&parent) == top_id && top.id_of(name) == root_id && id_at(&parent.join(name)) == root_id;
    // Asks the disk to keep the names in a folder. False: it tried and failed, and then nothing is reported as copied.
    let keep = |d: &Dir| match opts.flush_hook.as_ref().and_then(|h| h()) {
        Some(errno) => judge(io::Error::from_raw_os_error(errno)).is_ok(),
        None => d.sync().is_ok(),
    };
    let flushed = std::cell::Cell::new(true);
    let keep = |d: &Dir| flushed.set(flushed.get() & keep(d));
    keep(&top);
    keep(&root);
    let mut out = Collected { folder: parent.join(&work), ..Default::default() };
    let mut job = Job { cancel, opts, buf: vec![0; BLOCK], clock: &clock };
    // (old path, place in the folder, what the copy looked like when it was proven, the hash of what was written)
    let mut proven: Vec<(PathBuf, PathBuf, Stamp, Hash)> = Vec::new();
    let mut taken: HashSet<PathBuf> = HashSet::new();
    let (mut debris, mut tainted) = (false, false);
    let (files_total, bytes_total) = (items.len() as u64, needed);
    let mut bytes_done = 0u64;

    'items: for (i, m) in items.iter().enumerate() {
        let start = bytes_done;
        let mut last: Option<Problem> = None;
        let mut stale: Option<Problem> = None;
        // Any of the copies in the old place will do, as long as it is still the file the check saw.
        for (src, stamp) in m.paths.iter().zip(&m.stamps) {
            if Stamp::under(old_root, src) != Some(*stamp) {
                let kind = if src.symlink_metadata().is_ok() { ProblemKind::Changed } else { ProblemKind::Vanished };
                stale.get_or_insert(Problem { path: src.clone(), kind, detail: String::new() });
                continue;
            }
            let rel = plain_names(src.strip_prefix(old_root).unwrap_or(Path::new(src.file_name().unwrap_or_default())));
            let in_new = |what: &dyn std::fmt::Display| Problem { path: src.clone(), kind: ProblemKind::ReadError, detail: format!("new folder: {what}") };
            let sub = match descend(&root, &rel, Some(&mut |d: &Dir| keep(d))) {
                Ok(d) => d,
                Err(e) => {
                    last = Some(in_new(&e));
                    break;
                }
            };
            let dir = sub.as_ref().unwrap_or(&root);
            let rel_dir = rel.parent().unwrap_or(Path::new("")).to_path_buf();
            // The copy is written under a name that says it is not finished and renamed only when proven.
            let wanted = rel.file_name().unwrap_or_default();
            // (a name near the 255-byte limit is cut for this, never for the real name)
            let mut tmp = OsString::from_vec(wanted.as_bytes()[..wanted.len().min(200)].to_vec());
            tmp.push(PARTIAL);
            while dir.exists(&tmp) {
                tmp.push(PARTIAL); // a file of the person's own may be called exactly that
            }
            let mut made = None;
            bytes_done = start;
            let mut since = 0u64;
            let res = job.copy_proven(src, stamp, m.hash, dir, &tmp, &out.folder.join(&rel_dir).join(&tmp), &mut made, &mut |note| match note {
                Note::Waiting => progress(&Progress { phase: Phase::Waiting, files_done: i as u64, files_total, bytes_done, bytes_total }),
                Note::Wrote(b) | Note::Read(b) => {
                    bytes_done += b;
                    since += b;
                    if since >= 16 * 1024 * 1024 {
                        since = 0;
                        progress(&Progress { phase: Phase::Copying, files_done: i as u64, files_total, bytes_done, bytes_total });
                    }
                }
            });
            // Whatever went wrong, the unfinished file is ours, made a moment ago. If even that cannot be removed,
            // the folder never gets its real name.
            let mut scrap = |made: &Option<Stamp>| {
                if let Some(s) = made {
                    debris |= !dir.remove_own(&tmp, s);
                }
            };
            match res {
                Ok((copy, wrote)) => {
                    let mut n = 1;
                    let placed = loop {
                        let name = numbered(wanted, n);
                        if !taken.contains(&rel_dir.join(&name)) {
                            match dir.rename_new(&tmp, dir, &name) {
                                Ok(true) => break Ok(name),
                                Ok(false) => {}
                                Err(e) => break Err(e),
                            }
                        }
                        n += 1;
                    };
                    match placed {
                        // Giving the file its name moves its change time and nothing else. Under its real name it must
                        // still be the file we proved: same place on the disk, same size, same date.
                        Ok(name) if dir.stamp(&name).is_some_and(|s| Stamp { ctime_ns: copy.ctime_ns, ..s } == copy) => {
                            let copy = dir.stamp(&name).unwrap_or(copy);
                            keep(dir);
                            taken.insert(rel_dir.join(&name));
                            proven.push((src.clone(), rel_dir.join(&name), copy, wrote));
                            bytes_done = start + m.size;
                            progress(&Progress { phase: Phase::Copying, files_done: i as u64 + 1, files_total, bytes_done, bytes_total });
                            continue 'items;
                        }
                        Ok(_) => {
                            tainted = true; // a file we cannot vouch for now carries a real name
                            last = Some(in_new(&"the copy changed while it was given its name"));
                            break;
                        }
                        Err(e) => {
                            scrap(&made);
                            last = Some(in_new(&e));
                            break;
                        }
                    }
                }
                Err(CopyFail::Cancelled) => {
                    scrap(&made);
                    out.stopped = true;
                    break 'items;
                }
                Err(CopyFail::Changed) => {
                    scrap(&made);
                    stale.get_or_insert(Problem { path: src.clone(), kind: ProblemKind::Changed, detail: String::new() });
                }
                Err(CopyFail::Source(e)) => {
                    scrap(&made);
                    last = Some(Problem { path: src.clone(), kind: kind_of(&e), detail: e.to_string() });
                }
                Err(CopyFail::Dest(detail)) => {
                    scrap(&made);
                    last = Some(in_new(&detail));
                    break;
                }
            }
        }
        match (last, stale) {
            (Some(p), _) => out.failed.push(p),
            (None, Some(p)) => out.changed.push(p),
            (None, None) => out.failed.push(Problem { path: m.paths.first().cloned().unwrap_or_default(), kind: ProblemKind::Vanished, detail: String::new() }),
        }
        bytes_done = start + m.size;
        progress(&Progress { phase: Phase::Copying, files_done: i as u64 + 1, files_total, bytes_done, bytes_total });
    }

    // A look through the folders we hold open, name by name: which of the proven copies are in the folder now and are
    // still the files we proved.
    let look = |rel: &Path| descend(&root, rel, None).ok().and_then(|d| d.as_ref().unwrap_or(&root).stamp(rel.file_name().unwrap_or_default()));
    let mut intact = true;
    // (old path, place in the folder, stamp, whether this very copy was read again to the end and had rested)
    let mut kept: Vec<(PathBuf, PathBuf, Stamp, bool)> = Vec::new();
    // Every copy got its name a moment ago, and that moved its change time: a stamp this fresh cannot tell a change
    // made in the same step of the disk's times. So, once for the whole folder, we wait until the stamps have rested,
    // and then every copy is read once more from the disk, under its real name, and must be the bytes we wrote, with
    // the same stamp before the reading and after it. From then on every change moves the stamp, and the last looks
    // below see it. All of this comes before the folder gets its name and before the sign comes off.
    // A collection that was stopped is not waited for and not read on: it stays "not finished" whatever it holds,
    // and a copy that was not read again to the end is never counted, only listed as written and not compared.
    let total: u64 = proven.iter().map(|p| p.2.size).sum();
    let mut seen = clock.look();
    if !out.stopped && !proven.is_empty() {
        let times = proven.iter().flat_map(|p| [p.2.mtime_ns, p.2.ctime_ns]);
        match settle(&clock, times, cancel, &mut || progress(&Progress { phase: Phase::Waiting, files_done: 0, files_total: proven.len() as u64, bytes_done: 0, bytes_total: total })) {
            Ok(now) => seen = now,
            Err(_) => out.stopped = true,
        }
    }
    let (count, mut read) = (proven.len() as u64, 0u64);
    for (i, (src, rel, stamp, wrote)) in proven.into_iter().enumerate() {
        let mut good = look(&rel) == Some(stamp);
        let mut near = false;
        let mut again = false;
        if good && !out.stopped {
            let before = read;
            let mut since = 0u64;
            let dir = descend(&root, &rel, None).ok().flatten();
            let res = job.reread(dir.as_ref().unwrap_or(&root), rel.file_name().unwrap_or_default(), &stamp, &wrote, &out.folder.join(&rel), &mut |note| {
                if let Note::Read(b) = note {
                    read += b;
                    since += b;
                    if since >= 16 * 1024 * 1024 {
                        since = 0;
                        progress(&Progress { phase: Phase::Rereading, files_done: i as u64, files_total: count, bytes_done: read, bytes_total: total });
                    }
                }
            });
            read = before + stamp.size;
            match res {
                // its stamp must have rested before this reading began, or the reading proves nothing about later
                Ok(same) => {
                    near = same && !rests(&stamp, seen, clock.look());
                    good = same && !near;
                    again = good;
                }
                Err(_) => out.stopped = true,
            }
            progress(&Progress { phase: Phase::Rereading, files_done: i as u64 + 1, files_total: count, bytes_done: read, bytes_total: total });
        }
        if good {
            kept.push((src, rel, stamp, again));
        } else {
            intact = false;
            let detail = if near { NEAR_DATE } else { "new folder: the copy was changed or removed before the collection ended" };
            out.failed.push(Problem { path: src, kind: ProblemKind::ReadError, detail: detail.into() });
        }
    }
    // The real name comes late, only onto a free name, only while the path still leads to our folder, and only if no
    // sign of an unfinished collection has arrived on the picked path meanwhile: under such a sign every later check
    // would pass our folder by.
    out.moved = !in_place(&work);
    out.sign_above = left_above(&parent).map(|(dir, _)| dir);
    let mut name = work.clone();
    let mut sign_off = false;
    if intact && !debris && !tainted && !out.stopped && !out.moved && out.sign_above.is_none() && !clock.went_back() {
        keep(&root);
        while flushed.get() {
            match top.rename_new(&work, &top, &name_of(number)) {
                Ok(true) => {
                    name = name_of(number);
                    break;
                }
                Ok(false) => number += 1,
                Err(_) => break,
            }
        }
        if name != work {
            out.folder = parent.join(&name);
            keep(&top);
            out.moved = !in_place(&name);
            // The sign comes off. A crash before this line leaves a folder that still says "not finished", whatever
            // it is called.
            if flushed.get() && !out.moved && root.remove_own(OsStr::new(MARK), &mark_stamp) {
                sign_off = true;
                keep(&root);
                out.finished = flushed.get();
                if !out.finished {
                    // The disk would not confirm that the sign is gone, so nothing here is vouched for. The sign goes
                    // back, or the next check would count these files without a word.
                    // Only that: one new file of ours, never written over anything. If a file of that name is in the
                    // way, or the write fails half way, nothing is removed and nothing is renamed: a folder that has its
                    // real name is never renamed again, and what cannot be marked is said in words (`sign_lost`).
                    let back = root.create(OsStr::new(MARK)).and_then(|mut f| f.write_all(SIGN).and_then(|_| f.sync_all())).is_ok();
                    // the name of the sign in the folder is asked to be kept like any other name
                    let _ = keep(&root);
                    out.sign_lost = !back;
                }
            }
        }
    }
    out.not_flushed = !flushed.get();
    // The very last look, after the last request to the disk and after the sign came off: those steps can take long
    // on a slow drive, and what is reported must be true now. The path must still lead to our folder, and every
    // copy must still be the file we proved: same place on the disk, size and both times.
    out.moved |= !in_place(&name);
    if out.sign_above.is_none() {
        out.sign_above = left_above(&parent).map(|(dir, _)| dir);
    }
    // And the collection's own folder: our sign came off, but a sign (or something that may be one and cannot be read)
    // may be lying there again by now. Then the next check would pass the whole folder by.
    if out.sign_above.is_none() && sign_off && flushed.get() && !out.moved && left(&out.folder).is_some() {
        out.sign_above = Some(out.folder.clone());
    }
    // A sign that arrived inside our own folder, in a folder on the way to a copy: every later check will pass that
    // folder by. Each folder is looked at once. Our own sign in the top of an unfinished collection is not this.
    let mut signed: std::collections::HashMap<PathBuf, bool> = std::collections::HashMap::new();
    let mut under_sign = |rel: &Path| rel.ancestors().skip(1).filter(|d| !d.as_os_str().is_empty()).any(|d| *signed.entry(d.to_path_buf()).or_insert_with(|| left(&out.folder.join(d)).is_some()));
    const CLOCK: &str = "new folder: the clock of this computer went back during the collection, so file times prove nothing";
    let why = if out.moved {
        Some("new folder: the folder was moved or renamed during the collection")
    } else if out.not_flushed {
        Some("new folder: the disk did not confirm that the folder was written")
    } else if out.sign_above.is_some() {
        Some("new folder: the picked folder became part of a collection that is not finished")
    } else {
        None
    };
    // (what is counted is put aside until the clock has been asked one last time, after the last of these looks)
    let mut counted: Vec<(PathBuf, PathBuf, u64, bool)> = Vec::new();
    for (src, rel, stamp, again) in kept {
        if let Some(hook) = &opts.last_look_hook {
            hook(&out.folder.join(&rel));
        }
        match why {
            // No copy is confirmed at an address we could not check, on a disk that would not confirm the write, or
            // in a place every later check will pass by.
            Some(detail) => out.failed.push(Problem { path: src, kind: ProblemKind::ReadError, detail: detail.into() }),
            // a date that the clock has come close to since the copy was read: its stamp no longer proves anything
            // (asked of the copies that were read again; one that Stop left unread claims nothing a stamp could spoil)
            None if again && !rests(&stamp, seen, clock.look()) => {
                out.late = true;
                out.failed.push(Problem { path: src, kind: ProblemKind::ReadError, detail: NEAR_DATE.into() });
            }
            None if look(&rel) != Some(stamp) => {
                out.late = true;
                out.failed.push(Problem { path: src, kind: ProblemKind::ReadError, detail: "new folder: the copy was changed or removed while the collection was being finished".into() });
            }
            None if under_sign(&rel) => {
                out.late = true;
                out.failed.push(Problem { path: src, kind: ProblemKind::ReadError, detail: "new folder: the folder of this copy got a sign of an unfinished collection".into() });
            }
            None => counted.push((src, out.folder.join(rel), stamp.size, again)),
        }
    }
    // The watch on the clock is asked after the very last look at the very last copy. If the clock fell behind at
    // any point up to here, also during the looks above, no stamp of this run proves anything: nothing is counted.
    out.clock_back = clock.went_back();
    for (src, copy, size, again) in counted {
        if !again {
            out.unproven.push((src, copy));
        } else if out.clock_back {
            out.failed.push(Problem { path: src, kind: ProblemKind::ReadError, detail: CLOCK.into() });
        } else {
            out.bytes += size;
            out.copied.push((src, copy));
        }
    }
    out.finished &= why.is_none() && !out.late && !out.clock_back;
    drop(mark);
    let _ = fs::metadata(&out.folder);
    Ok(out)
}
