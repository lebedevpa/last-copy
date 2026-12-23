//! Turns the flat list of missing files into a handful of heaps a person can decide about: "take this folder or not".
use crate::Report;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// A folder with this share of its files missing is shown as one line: it simply did not move.
const WHOLE_NUM: u64 = 8;
const WHOLE_DEN: u64 = 10;
/// A folder with no more missing files than this is not split further.
const SMALL: usize = 12;
/// A folder that would fall apart into more pieces than this stays one heap.
const MANY: usize = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct Heap {
    /// Folder inside the old place. Empty for the old place itself.
    pub folder: PathBuf,
    /// Only the files lying right in `folder`, not in its subfolders.
    pub direct: bool,
    /// Nearly everything this folder holds is missing.
    pub whole: bool,
    /// Indexes into `Report::only_old`.
    pub items: Vec<usize>,
    pub bytes: u64,
}

#[derive(Default, Clone)]
struct Node {
    direct: Vec<usize>,
    /// Everything below, this folder included.
    items: usize,
    bytes: u64,
    missing_paths: u64,
    total: u64,
}

struct Tree<'a> {
    rep: &'a Report,
    nodes: BTreeMap<PathBuf, Node>,
    kids: BTreeMap<PathBuf, BTreeSet<PathBuf>>,
}

impl Tree<'_> {
    fn gather(&self, dir: &Path, into: &mut Vec<usize>) {
        if let Some(n) = self.nodes.get(dir) {
            into.extend(&n.direct);
        }
        for k in self.kids.get(dir).into_iter().flatten() {
            self.gather(k, into);
        }
    }

    fn one(&self, dir: &Path, direct: bool, whole: bool) -> Heap {
        let mut items = Vec::new();
        if direct {
            items.extend(&self.nodes[dir].direct);
        } else {
            self.gather(dir, &mut items);
        }
        items.sort_unstable();
        items.dedup();
        let bytes = items.iter().map(|&i| self.rep.only_old[i].size).sum();
        Heap { folder: dir.to_path_buf(), direct, whole, items, bytes }
    }

    fn decide(&self, dir: &Path, root: bool) -> Vec<Heap> {
        let Some(n) = self.nodes.get(dir) else { return Vec::new() };
        if n.items == 0 {
            return Vec::new();
        }
        if !root {
            // Everything missing sits deeper, in one subfolder: that subfolder is the one to name.
            let kids: Vec<&PathBuf> = self.kids.get(dir).into_iter().flatten().filter(|k| self.nodes.get(*k).is_some_and(|k| k.items > 0)).collect();
            if n.direct.is_empty() && kids.len() == 1 && n.missing_paths * WHOLE_DEN < n.total * WHOLE_NUM {
                return self.decide(kids[0], false);
            }
            if n.total > 0 && n.missing_paths * WHOLE_DEN >= n.total * WHOLE_NUM {
                return vec![self.one(dir, false, true)];
            }
            if n.items <= SMALL {
                return vec![self.one(dir, false, false)];
            }
        }
        if !root && n.direct.len() == n.items {
            return vec![self.one(dir, false, false)]; // nothing missing deeper: the folder is the heap
        }
        let mut parts = Vec::new();
        if !n.direct.is_empty() {
            parts.push(self.one(dir, true, false));
        }
        for k in self.kids.get(dir).into_iter().flatten() {
            parts.extend(self.decide(k, false));
        }
        if !root && parts.len() > MANY {
            return vec![self.one(dir, false, false)];
        }
        parts
    }
}

pub fn heaps(rep: &Report) -> Vec<Heap> {
    let mut t = Tree { rep, nodes: BTreeMap::new(), kids: BTreeMap::new() };
    let rel = |p: &Path| p.strip_prefix(&rep.old_root).unwrap_or(p).to_path_buf();
    let climb = |t: &mut Tree, dir: &Path, f: &dyn Fn(&mut Node)| {
        let mut cur = Some(dir);
        while let Some(d) = cur {
            f(t.nodes.entry(d.to_path_buf()).or_default());
            cur = d.parent();
            if let Some(p) = cur {
                t.kids.entry(p.to_path_buf()).or_default().insert(d.to_path_buf());
            }
        }
    };
    for (dir, count) in &rep.old_dirs {
        climb(&mut t, &rel(dir), &|n| n.total += count);
    }
    for (i, m) in rep.only_old.iter().enumerate() {
        // A file with copies in several folders belongs to each of them: whichever folder the person keeps,
        // the file comes along. Inside one folder (and everything above it) it still counts once.
        let homes: BTreeSet<PathBuf> = m.paths.iter().map(|p| rel(p.parent().unwrap_or(&rep.old_root))).collect();
        let mut above: BTreeSet<PathBuf> = BTreeSet::new();
        for home in &homes {
            t.nodes.entry(home.clone()).or_default().direct.push(i);
            climb(&mut t, home, &|_| {});
            let mut cur = Some(home.as_path());
            while let Some(d) = cur {
                above.insert(d.to_path_buf());
                cur = d.parent();
            }
        }
        for d in &above {
            let n = t.nodes.entry(d.clone()).or_default();
            n.items += 1;
            n.bytes += m.size;
        }
        for p in &m.paths {
            climb(&mut t, &rel(p.parent().unwrap_or(&rep.old_root)), &|n| n.missing_paths += 1);
        }
    }
    let mut out = t.decide(Path::new(""), true);
    out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.folder.cmp(&b.folder)));
    out
}

/// The files to collect for the ticked heaps: each once, and with the copy that lies in a ticked folder put first,
/// so that it lands in the collection under the folder the person chose to keep.
pub fn pick(rep: &Report, heaps: &[Heap], chosen: &[usize]) -> Vec<crate::Missing> {
    let picked: Vec<&Heap> = chosen.iter().filter_map(|&h| heaps.get(h)).collect();
    let mut ids: Vec<usize> = picked.iter().flat_map(|h| h.items.iter().copied()).collect();
    ids.sort_unstable();
    ids.dedup();
    let rel = |p: &Path| p.strip_prefix(&rep.old_root).unwrap_or(p).to_path_buf();
    ids.into_iter()
        .map(|i| {
            let m = &rep.only_old[i];
            let wanted = |p: &PathBuf| {
                let home = rel(p.parent().unwrap_or(&rep.old_root));
                picked.iter().any(|h| h.items.binary_search(&i).is_ok() && if h.direct { home == h.folder } else { home.starts_with(&h.folder) })
            };
            let mut both: Vec<(PathBuf, crate::Stamp)> = m.paths.iter().cloned().zip(m.stamps.iter().copied()).collect();
            both.sort_by_key(|(p, _)| !wanted(p)); // stable: ticked folders first, the rest in their old order
            let (paths, stamps) = both.into_iter().unzip();
            crate::Missing { paths, stamps, size: m.size, hash: m.hash }
        })
        .collect()
}
