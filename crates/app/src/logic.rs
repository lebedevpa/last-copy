//! What the window shows, worked out from what the core found. No window, no threads, no files: plain functions,
//! so that they can be tested (and attacked) without starting the app.
use lastcopy_core::{heaps, shown as shown_path, Collected, Error, Heap, Problem, ProblemKind, Report, SkipReason};
use serde::Serialize;
use std::path::Path;

#[derive(Serialize, Clone)]
pub struct Fail {
    pub code: &'static str,
    pub needed: u64,
    pub available: u64,
    pub detail: String,
}

pub fn fail(e: Error) -> Fail {
    let (code, needed, available, detail) = match e {
        Error::NotAFolder(p) => ("not_a_folder", 0, 0, shown_path(&p)),
        Error::SamePlace => ("same_place", 0, 0, String::new()),
        Error::Cancelled => ("cancelled", 0, 0, String::new()),
        Error::DestInsideOld => ("dest_inside_old", 0, 0, String::new()),
        Error::NewInTrash => ("new_in_trash", 0, 0, String::new()),
        Error::DestUnfinished(p) => ("dest_unfinished", 0, 0, shown_path(&p)),
        Error::NoSpace { needed, available } => ("no_space", needed, available, String::new()),
        Error::Io(s) => ("io", 0, 0, s),
    };
    Fail { code, needed, available, detail }
}

pub fn plain(code: &'static str) -> Fail {
    Fail { code, needed: 0, available: 0, detail: String::new() }
}

#[derive(Serialize, Clone)]
pub struct Skipped {
    pub reason: &'static str,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Serialize, Clone)]
pub struct HeapView {
    pub id: usize,
    /// Last part of the folder's path, and what stands before it.
    pub name: String,
    pub parent: String,
    pub direct: bool,
    pub whole: bool,
    pub files: u64,
    pub bytes: u64,
    pub photos: u64,
}

/// 0 photo, 1 document, 2 anything else: the order inside a heap.
pub fn kind(path: &Path) -> u8 {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "jpg" | "jpeg" | "png" | "heic" | "heif" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "raw" | "cr2" | "cr3" | "nef" | "arw" | "dng" => 0,
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "rtf" | "txt" | "md" | "csv" | "pages" | "numbers" | "key" | "epub" => 1,
        _ => 2,
    }
}

pub fn pile(r: &Report) -> (Vec<Heap>, Vec<Vec<usize>>, Vec<HeapView>) {
    let (mut lists, mut views) = (Vec::new(), Vec::new());
    let made = heaps(r);
    for (id, h) in made.iter().cloned().enumerate() {
        let mut items = h.items;
        items.sort_by_cached_key(|&i| {
            let p = &r.only_old[i].paths[0];
            (kind(p), p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default())
        });
        views.push(HeapView {
            id,
            name: h.folder.file_name().map(|n| shown(Path::new(n))).unwrap_or_default(),
            parent: h.folder.parent().map(shown).unwrap_or_default(),
            direct: h.direct,
            whole: h.whole,
            files: items.len() as u64,
            bytes: h.bytes,
            photos: items.iter().filter(|&&i| kind(&r.only_old[i].paths[0]) == 0).count() as u64,
        });
        lists.push(items);
    }
    (made, lists, views)
}

#[derive(Serialize, Clone)]
pub struct Answer {
    pub heaps: Vec<HeapView>,
    pub only: u64,
    pub only_bytes: u64,
    pub matched: u64,
    pub not_checked: u64,
    pub new_problems: u64,
    /// Interrupted collections of ours lying in the new place. What is in them was not counted as found.
    pub new_unfinished: Vec<String>,
    /// Collections being written in the new place right now. Not counted either.
    pub new_active: Vec<String>,
    /// Signs that could not be read, "path: error". Their folders are among `new_unfinished`: doubt counts as a sign.
    pub new_unsure: Vec<String>,
    pub skipped: Vec<Skipped>,
    pub old_files: u64,
    pub seconds: f64,
    /// The clock of this computer fell behind during the check: nothing was counted as found.
    pub clock_back: bool,
    /// Files that had a twin and are listed as missing all the same: their times were too fresh to prove it.
    pub time_doubt: u64,
}

pub fn answer(r: &Report, heaps: Vec<HeapView>, seconds: f64) -> Answer {
    let skipped = r
        .skipped
        .iter()
        .map(|(why, (files, bytes))| Skipped {
            reason: match why {
                SkipReason::System => "system",
                SkipReason::Cache => "cache",
                SkipReason::Trash => "trash",
                SkipReason::LinkInside => "link_inside",
                SkipReason::LinkOutside => "link_outside",
                SkipReason::Special => "special",
                SkipReason::Empty => "empty",
                SkipReason::Partial => "partial",
            },
            files: *files,
            bytes: *bytes,
        })
        .collect();
    Answer {
        heaps,
        only: r.only_old.len() as u64,
        only_bytes: r.only_old_bytes(),
        matched: r.matched,
        not_checked: r.not_checked.len() as u64,
        new_problems: r.new_problems.len() as u64,
        new_unfinished: r.new_unfinished.iter().map(|p| shown(p)).collect(),
        new_active: r.new_active.iter().map(|p| shown(p)).collect(),
        new_unsure: r.new_problems.iter().filter(|p| p.path.file_name().is_some_and(|n| n == lastcopy_core::MARK)).map(|p| format!("{}: {}", shown(&p.path), p.detail)).collect(),
        skipped,
        old_files: r.old_files,
        seconds,
        clock_back: r.clock_back,
        time_doubt: r.unsure,
    }
}

/// Names for the screen: bytes that are not text show as \xNN, so two different names never look the same.
pub fn shown(p: &Path) -> String {
    shown_path(p)
}

#[derive(Serialize)]
pub struct Row {
    pub name: String,
    pub folder: String,
    pub size: u64,
    /// How many places in the old folder hold this same content.
    pub copies: u64,
    pub reason: &'static str,
    /// Index of the file in the answer, for its small picture. Only for photos.
    pub picture: Option<usize>,
    pub kind: u8,
}

pub fn row(root: &Path, path: &Path, size: u64, copies: u64, reason: &'static str) -> Row {
    let rel = path.strip_prefix(root).unwrap_or(path);
    Row {
        name: rel.file_name().map(|n| shown(Path::new(n))).unwrap_or_default(),
        folder: rel.parent().map(shown).unwrap_or_default(),
        size,
        copies,
        reason,
        picture: None,
        kind: 2,
    }
}

pub fn why(k: ProblemKind) -> &'static str {
    match k {
        ProblemKind::NoAccess => "no_access",
        ProblemKind::ReadError => "read_error",
        ProblemKind::Vanished => "vanished",
        ProblemKind::Changed => "changed",
        ProblemKind::CloudOnly => "cloud_only",
        ProblemKind::FolderUnreadable => "folder_unreadable",
        ProblemKind::Appeared => "appeared",
    }
}


fn problems(root: &Path, list: &[Problem], offset: usize, limit: usize) -> Vec<Row> {
    list.iter().skip(offset).take(limit).map(|p| row(root, &p.path, 0, 1, why(p.kind))).collect()
}

/// The answer on the table: the report, its heaps as shown, and the last collection made from it.
#[derive(Default)]
pub struct Sheet {
    pub report: Option<std::sync::Arc<Report>>,
    /// The heaps of the answer; in each, photos first, then documents, then the rest.
    pub lists: std::sync::Arc<Vec<Vec<usize>>>,
    /// The same heaps as the core made them, for working out what the ticks mean.
    pub heaps: std::sync::Arc<Vec<Heap>>,
    pub collected: Option<std::sync::Arc<Collected>>,
}

impl Sheet {
    /// A page of one of the lists behind the answer: "heap" (with its number), "not_checked", "new_problems", "failed".
    pub fn rows(&self, list: &str, heap: Option<usize>, offset: usize, limit: usize) -> Vec<Row> {
        let Some(r) = self.report.as_ref() else { return Vec::new() };
        let limit = limit.min(500);
        match list {
            "heap" => self
                .lists
                .get(heap.unwrap_or(usize::MAX))
                .into_iter()
                .flatten()
                .skip(offset)
                .take(limit)
                .map(|&i| {
                    let m = &r.only_old[i];
                    let k = kind(&m.paths[0]);
                    Row { picture: (k == 0).then_some(i), kind: k, ..row(&r.old_root, &m.paths[0], m.size, m.paths.len() as u64, "") }
                })
                .collect(),
            "not_checked" => problems(&r.old_root, &r.not_checked, offset, limit),
            "new_problems" => problems(&r.new_root, &r.new_problems, offset, limit),
            // not copied, for whatever reason: could not be read or written, or no longer the file that was checked
            "failed" => self
                .collected
                .as_ref()
                .map(|c| c.failed.iter().chain(&c.changed).skip(offset).take(limit).map(|p| row(&r.old_root, &p.path, 0, 1, why(p.kind))).collect())
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// What the ticked heaps add up to: (files, bytes). A file that lies in two ticked folders is counted once.
    pub fn chosen(&self, ticked: &[usize]) -> (u64, u64) {
        let Some(r) = self.report.as_ref() else { return (0, 0) };
        let mut ids: Vec<usize> = ticked.iter().filter_map(|&h| self.lists.get(h)).flatten().copied().collect();
        ids.sort_unstable();
        ids.dedup();
        (ids.len() as u64, ids.iter().map(|&i| r.only_old[i].size).sum())
    }
}

/// What the window says after a collection. Every number comes from the last look the core took at the folder.
#[derive(Serialize, Clone)]
pub struct Gathered {
    /// Copies that are in the folder, were read again to the end under their real names and proven.
    pub copied: u64,
    /// Copies that were written and named, but that Stop left without the last reading: not counted in `copied`.
    pub unproven: u64,
    pub failed: u64,
    /// Not copied because the file is not, or did not stay, what the check saw.
    pub changed: u64,
    pub bytes: u64,
    pub folder: String,
    /// The folder has its real name and no longer says "not finished". If not, what is in it is for the person to
    /// look at: the window never suggests removing it.
    pub finished: bool,
    pub stopped: bool,
    /// The folder was moved or renamed during the work: `folder` is only where it used to be, nothing is counted.
    pub moved: bool,
    /// The disk did not confirm the write of the folder: nothing is counted.
    pub not_flushed: bool,
    /// The picked folder, or one above it, became an unfinished collection while we wrote: its path. Nothing is counted.
    pub sign_above: Option<String>,
    /// A copy was changed or went away while the collection was being finished: it is not counted.
    pub late: bool,
    /// The disk failed at the end and the folder could not be marked "not finished" again: it looks finished and is not.
    pub sign_lost: bool,
    /// The clock of this computer fell behind during the collection: nothing is counted.
    pub clock_back: bool,
    /// The folder carries its real name (no "not finished" in it), whether the collection is confirmed or not.
    pub named: bool,
}

pub fn gathered(c: &Collected) -> Gathered {
    Gathered { copied: c.copied.len() as u64, unproven: c.unproven.len() as u64, failed: c.failed.len() as u64, changed: c.changed.len() as u64, bytes: c.bytes, folder: shown(&c.folder), finished: c.finished, stopped: c.stopped, moved: c.moved, not_flushed: c.not_flushed, sign_above: c.sign_above.as_deref().map(shown), late: c.late, sign_lost: c.sign_lost, clock_back: c.clock_back, named: !shown(&c.folder).ends_with(lastcopy_core::UNFINISHED) }
}
