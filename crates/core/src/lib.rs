//! What is left only in the old place?
//!
//! Two places are compared by content, never by names or folders. The answer is the list of files of the old place
//! whose content is nowhere in the new one.
//!
//! Rules this crate keeps:
//! 1. The two places are only read. A check writes nothing at all, anywhere. The only writes are those of `collect`,
//!    into a brand-new folder it makes itself inside the folder the person chose.
//! 2. It never says a disk may be erased. It says what it found and what it could not check.
//! 3. Doubt is never "found": a file counts as matched only when every byte of it and of its twin was read and the
//!    BLAKE3 hashes of the two full contents are equal. Anything unreadable, changed or gone is listed apart.
//!    Nothing is deleted that this very run did not create, and nothing that exists is ever written over.
//! 4. Nothing here touches the network.
mod clock;
mod collect;
mod dirs;
mod eta;
mod hash;
mod heaps;
mod walk;

pub use collect::{collect, collect_items, numbered, CollectOptions, Collected, FOLDER};
pub use heaps::{heaps, pick, Heap};
pub use walk::{MARK, PARTIAL, SIGN, UNFINISHED};
#[doc(hidden)]
pub use clock::shift_wall_for_tests;
pub use eta::Eta;
pub use hash::{Hash, ReadHook};

use hash::{Fail, Reader};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use walk::FileEntry;
pub use walk::Stamp;

#[derive(Debug)]
pub enum Error {
    /// The place is missing or is not a folder.
    NotAFolder(PathBuf),
    /// Old and new are the same folder.
    SamePlace,
    Cancelled,
    /// The folder for the collected files would be inside the old place: writing there would change it.
    DestInsideOld,
    /// The new place is a trash can: what lies there is on its way out and cannot count as kept.
    NewInTrash,
    /// The folder picked for the collected files is, or lies inside, a collection that was not finished. A new one is
    /// never put there: it would be hidden from every later check together with the half-written files around it.
    DestUnfinished(PathBuf),
    NoSpace { needed: u64, available: u64 },
    Io(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ProblemKind {
    /// The system refused to open it.
    NoAccess,
    /// It opened, but reading failed part way (a damaged disk does this).
    ReadError,
    /// It was there when the folders were listed and gone when we came to read it.
    Vanished,
    /// It changed while the check was running.
    Changed,
    /// It lives only in iCloud. We do not download; it is not checked.
    CloudOnly,
    /// A folder that could not be opened: whatever is inside was not checked.
    FolderUnreadable,
    /// It was not there when the folders were listed and showed up while the check was running.
    Appeared,
}

#[derive(Clone, Debug)]
pub struct Problem {
    pub path: PathBuf,
    pub kind: ProblemKind,
    pub detail: String,
}

/// Why something in the old place was neither compared nor reported as missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SkipReason {
    /// Service files every system recreates: .DS_Store, Thumbs.db, desktop.ini, Spotlight indexes.
    System,
    /// Caches: .cache, Library/Caches, __pycache__, thumbnails.
    Cache,
    /// The trash of the old place. The new place's trash is skipped as well, so a file found only there is not "found".
    Trash,
    /// A link to something inside the same place: the target itself is checked.
    LinkInside,
    /// A link that leads out of the place or nowhere.
    LinkOutside,
    /// Not a file with content: device, pipe, socket.
    Special,
    /// A half-written piece left by an interrupted collection of ours that lies in the old place. Not carried over.
    Partial,
    /// A file of zero bytes: there is nothing in it to lose.
    Empty,
}

/// One piece of content that exists only in the old place. Several copies of it there are still one item.
#[derive(Clone, Debug)]
pub struct Missing {
    /// Every path in the old place that holds this content.
    pub paths: Vec<PathBuf>,
    /// What each of those files looked like when it was checked. Collecting takes a file only while it still looks so.
    pub stamps: Vec<Stamp>,
    pub size: u64,
    /// Hash of the whole content when it was read in full. A file with a size no other file has is not read to the end.
    pub hash: Option<Hash>,
}

#[derive(Debug, Default)]
pub struct Report {
    pub old_root: PathBuf,
    /// Which folder the old place was on the disk when it was checked (device, number). A folder renamed afterwards
    /// keeps it, so the old place is recognised under any name.
    pub old_id: Option<(u64, u64)>,
    pub new_root: PathBuf,
    /// Present in the old place, absent from the new one.
    pub only_old: Vec<Missing>,
    /// Files of the old place whose full content was found in the new place.
    pub matched: u64,
    /// Files and folders of the old place we could not check. Never counted as matched.
    pub not_checked: Vec<Problem>,
    /// Files and folders of the new place we could not read. Whatever they hold was not used as a match.
    pub new_problems: Vec<Problem>,
    /// Skipped in the old place: reason -> (files, bytes).
    pub skipped: BTreeMap<SkipReason, (u64, u64)>,
    /// How many comparable files lie directly in each folder of the old place (absolute paths).
    pub old_dirs: HashMap<PathBuf, u64>,
    /// Every file, link and special entry seen in the old place.
    pub old_files: u64,
    pub new_files: u64,
    pub bytes_read: u64,
    /// Folders in the new place left by a collection of ours that was interrupted. Nothing in them counts as a twin:
    /// a file there may be half written.
    pub new_unfinished: Vec<PathBuf>,
    /// Folders in the new place that a collection is being written into right now. Not counted either.
    pub new_active: Vec<PathBuf>,
    /// The clock of this computer fell behind while the check ran. File times could then not tell a changed file from
    /// an untouched one, so nothing was counted as found: every file that had a twin is listed in `only_old`.
    pub clock_back: bool,
    /// Files of the old place that had a twin and are listed in `only_old` all the same, because the times of the
    /// file or of its twin were too close to the clock to prove that neither changed while it was read.
    pub unsure: u64,
}

impl Report {
    pub fn only_old_bytes(&self) -> u64 {
        self.only_old.iter().map(|m| m.size).sum()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Walking the folders.
    Listing,
    /// Reading the two ends of files.
    Sampling,
    /// Reading files to the end.
    Reading,
    /// Looking at both places once more: is everything still as it was when we started?
    Confirming,
    Copying,
    /// Waiting a few seconds: a file touched a moment ago is given time before its stamp is believed.
    Waiting,
    /// Reading every copy once more from the disk, after all of them have their names and have rested.
    Rereading,
}

#[derive(Clone, Copy, Debug)]
pub struct Progress {
    pub phase: Phase,
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
}

#[derive(Default)]
pub struct CheckOptions {
    pub read_hook: Option<Box<ReadHook>>,
}

/// One physical file: usually one path, several when they are hard links to the same inode.
struct Unit {
    entry: FileEntry,
    paths: Vec<PathBuf>,
}

fn units(files: Vec<FileEntry>) -> Vec<Unit> {
    let mut by_inode: HashMap<(u64, u64, u64), usize> = HashMap::new();
    let mut out: Vec<Unit> = Vec::new();
    for f in files {
        // Only a link count above one makes two paths the same file: some filesystems hand out meaningless inode numbers.
        if f.nlink > 1 {
            if let Some(&i) = by_inode.get(&(f.dev, f.ino, f.size)) {
                out[i].paths.push(f.path);
                continue;
            }
            by_inode.insert((f.dev, f.ino, f.size), out.len());
        }
        out.push(Unit { paths: vec![f.path.clone()], entry: f });
    }
    out
}

/// A path as text for the screen. Bytes that are not text are shown as \xNN, so two different names never look alike.
pub fn shown(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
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

fn canon(p: &Path) -> Result<PathBuf, Error> {
    match std::fs::canonicalize(p) {
        Ok(c) if c.is_dir() => Ok(c),
        _ => Err(Error::NotAFolder(p.to_path_buf())),
    }
}

/// Content identity: size, hash, and whether the hash covers the whole content.
type Key = (u64, Hash, bool);

/// The check. The wait for files touched a moment ago is not reported here: between `Listing` and `Sampling` nothing
/// is sent. `check_shown` is the same check and says `Waiting` while it waits.
pub fn check(old: &Path, new: &Path, opts: &CheckOptions, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<Report, Error> {
    check_shown(old, new, opts, cancel, &mut |p| {
        if p.phase != Phase::Waiting {
            progress(p)
        }
    })
}

pub fn check_shown(old: &Path, new: &Path, opts: &CheckOptions, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<Report, Error> {
    let rep = check_once(old, new, opts, cancel, progress)?;
    // Before the answer: the sign of an unfinished collection may have arrived on the chosen path or above it while
    // we read (a sync program brings files first and hidden ones later). Then nothing we matched there is a copy:
    // the check is done again, and this time it starts from the sign.
    match walk::left_above(&rep.new_root) {
        Some((dir, _)) if !rep.new_unfinished.contains(&dir) && !rep.new_active.contains(&dir) => check_once(old, new, opts, cancel, progress),
        _ => Ok(rep),
    }
}

fn check_once(old: &Path, new: &Path, opts: &CheckOptions, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<Report, Error> {
    let old_root = canon(old)?;
    let new_root = canon(new)?;
    if old_root == new_root {
        return Err(Error::SamePlace);
    }
    // A copy that lies in a trash can is on its way out. Inside a normal new place trash folders are skipped;
    // a trash can picked as the new place itself would turn every such copy into "found".
    if walk::in_trash(&new_root) {
        return Err(Error::NewInTrash);
    }
    let mut rep = Report { old_root: old_root.clone(), old_id: dirs::id_at(&old_root), new_root: new_root.clone(), ..Default::default() };
    // From here to the last look the wall clock is watched: file times mean something only while it does not go back.
    let clock = clock::Clock::start();

    // 1. List both places. When one sits inside the other, the inner one is left out of the outer listing:
    //    otherwise every file would "match" itself.
    let mut listed = 0u64;
    let say = |n: u64, base: u64, progress: &mut dyn FnMut(&Progress)| {
        progress(&Progress { phase: Phase::Listing, files_done: base + n, files_total: 0, bytes_done: 0, bytes_total: 0 })
    };
    let wo = walk::walk(&old_root, new_root.starts_with(&old_root).then_some(new_root.as_path()), false, cancel, &mut |n| say(n, 0, progress))?;
    listed += wo.files.len() as u64;
    // The new place itself may be, or lie inside, a collection that is not finished: then nothing in it is a copy.
    let wn = match walk::left_above(&new_root) {
        Some((dir, state)) => {
            let mut w = walk::Walked::default();
            w.note(dir, state);
            w
        }
        None => walk::walk(&new_root, old_root.starts_with(&new_root).then_some(old_root.as_path()), true, cancel, &mut |n| say(n, listed, progress))?,
    };
    // A file touched a moment ago is given time: only then can its stamp tell a later change apart. Nothing has been
    // read yet, so whatever a file is after the wait is what gets read. `seen` is what the clock shows after the wait;
    // a stamp that has not rested by then (the wait ran out) is not believed at the end.
    let times = wo.files.iter().chain(&wn.files).flat_map(|f| [f.mtime_ns, f.ctime_ns]);
    let seen = clock::settle(&clock, times, cancel, &mut || progress(&Progress { phase: Phase::Waiting, files_done: 0, files_total: 0, bytes_done: 0, bytes_total: 0 }))?;
    rep.new_unfinished = wn.unfinished;
    rep.new_active = wn.active;

    rep.skipped = wo.skipped;
    rep.not_checked = wo.problems;
    rep.new_problems = wn.problems;
    rep.old_files = wo.files.len() as u64 + rep.skipped.values().map(|v| v.0).sum::<u64>() + rep.not_checked.iter().filter(|p| p.kind != ProblemKind::FolderUnreadable).count() as u64;
    rep.new_files = wn.files.len() as u64;

    // The very same file reachable from both places (a hard link, a second mount) is not a copy of itself.
    for f in &wo.files {
        if let Some(dir) = f.path.parent() {
            *rep.old_dirs.entry(dir.to_path_buf()).or_default() += 1;
        }
    }
    let old_ids: HashSet<(u64, u64)> = wo.files.iter().map(|f| (f.dev, f.ino)).collect();
    let olds = units(wo.files);
    let news = units(wn.files.into_iter().filter(|f| !old_ids.contains(&(f.dev, f.ino))).collect());

    // 2. Size first: a new file whose size no old file has cannot be a twin and is never opened.
    let old_sizes: HashSet<u64> = olds.iter().map(|u| u.entry.size).collect();
    let cand: Vec<&Unit> = news.iter().filter(|u| old_sizes.contains(&u.entry.size)).collect();

    let mut reader = Reader::new(cancel, opts.read_hook.as_deref(), &clock);

    // 3. Samples: both ends of every old file and of every candidate.
    let all: Vec<(&Unit, bool)> = olds.iter().map(|u| (u, true)).chain(cand.iter().map(|u| (*u, false))).collect();
    let mut keys: Vec<Option<Key>> = Vec::with_capacity(all.len());
    let total = all.len() as u64;
    for (i, (u, is_old)) in all.iter().enumerate() {
        let e = &u.entry;
        let got = if e.size == 0 {
            Ok((*blake3::hash(b"").as_bytes(), true))
        } else {
            reader.sample(e)
        };
        match got {
            Ok((h, whole)) => keys.push(Some((e.size, h, whole))),
            Err(Fail::Cancelled) => return Err(Error::Cancelled),
            Err(Fail::Problem(kind, detail)) => {
                keys.push(None);
                trouble(&mut rep, u, *is_old, kind, &detail);
            }
        }
        if i % 64 == 0 || i as u64 + 1 == total {
            progress(&Progress { phase: Phase::Sampling, files_done: i as u64 + 1, files_total: total, bytes_done: 0, bytes_total: 0 });
        }
    }

    // 4. Read to the end wherever a sample left a question: an old file with a candidate, or two old files that may be
    //    copies of each other. A sample alone never makes a match.
    let mut groups: HashMap<Key, (u32, u32)> = HashMap::new();
    for (k, (_, is_old)) in keys.iter().zip(&all) {
        if let Some(k) = k {
            let g = groups.entry(*k).or_default();
            if *is_old { g.0 += 1 } else { g.1 += 1 }
        }
    }
    let need: Vec<usize> = (0..all.len())
        .filter(|&i| matches!(keys[i], Some(k) if !k.2 && { let g = groups[&k]; g.0 >= 1 && g.0 + g.1 >= 2 }))
        .collect();
    let bytes_total: u64 = need.iter().map(|&i| all[i].0.entry.size).sum();
    let (mut bytes_done, files_total) = (0u64, need.len() as u64);
    for (n, &i) in need.iter().enumerate() {
        let (u, is_old) = all[i];
        let e = &u.entry;
        let before = bytes_done;
        let mut since = 0u64;
        let got = reader.whole(e, &mut |b| {
            bytes_done += b;
            since += b;
            if since >= 16 * 1024 * 1024 {
                since = 0;
                progress(&Progress { phase: Phase::Reading, files_done: n as u64, files_total, bytes_done, bytes_total });
            }
        });
        bytes_done = before + e.size;
        match got {
            Ok(h) => keys[i] = Some((e.size, h, true)),
            Err(Fail::Cancelled) => return Err(Error::Cancelled),
            Err(Fail::Problem(kind, detail)) => {
                keys[i] = None;
                trouble(&mut rep, u, is_old, kind, &detail);
            }
        }
        progress(&Progress { phase: Phase::Reading, files_done: n as u64 + 1, files_total, bytes_done, bytes_total });
    }

    // 5. Before answering, look again. Reading took a while, and an answer about files as they were an hour ago is not
    //    an answer. The old place is listed a second time: a file that changed, vanished or appeared since the first
    //    listing is reported as not checked. A twin in the new place counts only if it is still there, untouched.
    let again = walk::walk(&old_root, new_root.starts_with(&old_root).then_some(new_root.as_path()), false, cancel, &mut |n| {
        progress(&Progress { phase: Phase::Confirming, files_done: n, files_total: 0, bytes_done: 0, bytes_total: 0 })
    })?;
    // What the second look could not open or would not read (a folder closed meanwhile, a cloud placeholder that
    // arrived) is as much "not checked" as what the first look reported.
    let known: HashSet<PathBuf> = rep.not_checked.iter().map(|p| p.path.clone()).collect();
    for p in again.problems {
        if !known.contains(&p.path) {
            rep.old_files += (p.kind != ProblemKind::FolderUnreadable) as u64;
            rep.not_checked.push(p);
        }
    }
    let now: HashMap<&Path, Stamp> = again.files.iter().map(|f| (f.path.as_path(), f.stamp())).collect();
    let listed: HashSet<&Path> = olds.iter().flat_map(|u| u.paths.iter().map(|p| p.as_path())).collect();
    for f in &again.files {
        if !listed.contains(f.path.as_path()) {
            rep.not_checked.push(Problem { path: f.path.clone(), kind: ProblemKind::Appeared, detail: String::new() });
            rep.old_files += 1;
        }
    }
    let old_keys: HashSet<Key> = keys.iter().zip(&all).filter(|(_, (_, is_old))| *is_old).filter_map(|(k, _)| *k).collect();
    // Before the answer: every folder from the new place down to a twin is looked at once more, each folder once.
    // A sign of an unfinished collection that arrived there while we read (a sync program brings hidden files late)
    // takes the twin away and is named, exactly as it would be on the next check.
    let mut signed: HashMap<PathBuf, bool> = HashMap::new();
    let mut late = walk::Walked::default();
    let mut clear = |p: &Path| -> bool {
        let mut ok = true;
        for dir in p.ancestors().skip(1).take_while(|d| d.starts_with(&new_root) && *d != new_root) {
            ok &= !*signed.entry(dir.to_path_buf()).or_insert_with(|| match walk::left(dir) {
                Some(state) => {
                    late.note(dir.to_path_buf(), state);
                    true
                }
                None => false,
            });
        }
        ok
    };
    let twins: HashSet<&Path> = all.iter().filter(|(_, is_old)| !is_old).flat_map(|(u, _)| u.paths.iter().map(|p| p.as_path())).filter(|p| clear(p)).collect();
    // The candidates that passed this last look. All of it is asked of one and the same file: its content was read
    // (its key is an old file's key), one of its paths lies under no sign, and at that path the disk still shows the
    // stamp the reading saw. Two files with the same content are two candidates: what is true of one says nothing
    // about the other.
    let passed: Vec<usize> = (0..all.len())
        .filter(|&i| {
            let (u, is_old) = all[i];
            !is_old && keys[i].is_some_and(|k| old_keys.contains(&k)) && u.paths.iter().any(|p| twins.contains(p.as_path()) && Stamp::under(&new_root, p) == Some(u.entry.stamp()))
        })
        .collect();
    // The last question, after the last look at any file: could the stamps be believed all the way? Not if the clock
    // fell behind at any point. And each stamp must have rested when the reading began, or lie safely ahead of the
    // clock even now. A twin that fails this is no twin; an old file that fails it is not counted as found.
    let end = clock.look();
    rep.clock_back = clock.went_back();
    let back = rep.clock_back;
    let sure = |u: &Unit| !back && clock::rests(&u.entry.stamp(), seen, end);
    // Only now are the candidates brought down to keys of content, and `sure` is asked of the very candidates that
    // passed the look: a key is a twin's key if one whole candidate passed everything.
    let in_new: HashSet<Key> = passed.iter().filter_map(|&i| keys[i]).collect();
    let in_new_sure: HashSet<Key> = passed.iter().filter(|&&i| sure(all[i].0)).filter_map(|&i| keys[i]).collect();
    // (a twin may be one of several files with the same content: one that rests is enough)
    let mut unsure = 0u64;
    for dir in late.unfinished {
        if !rep.new_unfinished.contains(&dir) {
            rep.new_unfinished.push(dir);
        }
    }
    for dir in late.active {
        if !rep.new_active.contains(&dir) {
            rep.new_active.push(dir);
        }
    }
    rep.new_problems.extend(late.problems);
    let mut missing: HashMap<Key, Missing> = HashMap::new();
    for (k, (u, is_old)) in keys.iter().zip(&all) {
        let (Some(k), true) = (k, *is_old) else { continue };
        let stamp = u.entry.stamp();
        let mut alive: Vec<&PathBuf> = Vec::new();
        for p in &u.paths {
            if now.get(p.as_path()) == Some(&stamp) {
                alive.push(p);
            } else {
                let kind = if p.symlink_metadata().is_ok() { ProblemKind::Changed } else { ProblemKind::Vanished };
                rep.not_checked.push(Problem { path: p.clone(), kind, detail: String::new() });
            }
        }
        if alive.is_empty() {
            continue;
        }
        // `k.2` is the proof that both contents were read whole. Without it there is no match, whatever the sample says.
        if k.2 && in_new_sure.contains(k) && sure(u) {
            rep.matched += alive.len() as u64;
        } else {
            unsure += if k.2 && in_new.contains(k) { alive.len() as u64 } else { 0 };
            let m = missing.entry(*k).or_insert_with(|| Missing { paths: Vec::new(), stamps: Vec::new(), size: k.0, hash: k.2.then_some(k.1) });
            for p in alive {
                m.paths.push(p.clone());
                m.stamps.push(stamp);
            }
        }
    }
    rep.only_old = missing.into_values().collect();
    for m in &mut rep.only_old {
        let mut both: Vec<(PathBuf, Stamp)> = m.paths.drain(..).zip(m.stamps.drain(..)).collect();
        both.sort_by(|a, b| a.0.cmp(&b.0));
        (m.paths, m.stamps) = both.into_iter().unzip();
    }
    rep.only_old.sort_by(|a, b| a.paths[0].cmp(&b.paths[0]));
    rep.not_checked.sort_by(|a, b| a.path.cmp(&b.path));
    rep.bytes_read = reader.bytes;
    rep.unsure = unsure;
    Ok(rep)
}

fn trouble(rep: &mut Report, u: &Unit, is_old: bool, kind: ProblemKind, detail: &str) {
    let list = if is_old { &mut rep.not_checked } else { &mut rep.new_problems };
    for p in &u.paths {
        list.push(Problem { path: p.clone(), kind, detail: detail.to_string() });
    }
}
