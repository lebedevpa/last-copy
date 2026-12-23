//! A plain command for trying the core on real folders:  lastcopy OLD NEW [--collect NEW_FOLDER] [--list]
//! It reads both places and writes nothing unless --collect names a new folder.
use lastcopy_core::*;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

fn human(b: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let (mut v, mut i) = (b as f64, 0);
    while v >= 1000.0 && i < 4 {
        v /= 1000.0;
        i += 1;
    }
    format!("{v:.1} {}", units[i])
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pos: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let dest = args.iter().position(|a| a == "--collect").and_then(|i| args.get(i + 1)).map(PathBuf::from);
    let n = if dest.is_some() { 3 } else { 2 };
    if pos.len() != n {
        eprintln!("usage: lastcopy OLD NEW [--collect NEW_FOLDER] [--list]");
        std::process::exit(2);
    }
    let (start, cancel) = (Instant::now(), AtomicBool::new(false));
    let (mut eta, mut last) = (Eta::new(), Instant::now());
    let mut show = |p: &Progress| {
        if last.elapsed().as_millis() < 500 {
            return;
        }
        last = Instant::now();
        eta.update(start.elapsed().as_secs_f64(), p.bytes_done);
        let left = match (p.phase, eta.remaining(p.bytes_total)) {
            (Phase::Reading | Phase::Copying, Some(s)) => format!(", about {:.0} min left", (s / 60.0).ceil()),
            _ => String::new(),
        };
        eprint!("\r{:?}: {} of {} files, {} of {}{left}        ", p.phase, p.files_done, p.files_total, human(p.bytes_done), human(p.bytes_total));
    };
    let opts = CheckOptions::default();
    let r = match check(pos[0].as_ref(), pos[1].as_ref(), &opts, &cancel, &mut show) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("\n{e}");
            std::process::exit(1);
        }
    };
    eprintln!();
    println!("{} files exist only in the old place ({})", r.only_old.len(), human(r.only_old_bytes()));
    println!("{} matched, {} could not be checked", r.matched, r.not_checked.len());
    for (why, (n, b)) in &r.skipped {
        println!("skipped {why:?}: {n} files, {}", human(*b));
    }
    if !r.new_problems.is_empty() {
        println!("{} files or folders of the new place could not be read", r.new_problems.len());
    }
    println!("read {} in {:.1} s", human(r.bytes_read), start.elapsed().as_secs_f64());
    if args.iter().any(|a| a == "--list") {
        for m in &r.only_old {
            println!("only old\t{}\t{}", m.size, m.paths[0].display());
        }
        for p in &r.not_checked {
            println!("not checked\t{:?}\t{}", p.kind, p.path.display());
        }
    }
    if let Some(dest) = dest {
        match collect(&r, &dest, &CollectOptions::default(), &cancel, &mut show) {
            Ok(c) => {
                println!("\ncopied and read back {} files ({}), {} failed, {} changed; folder: {}{}", c.copied.len(), human(c.bytes), c.failed.len(), c.changed.len(), c.folder.display(), if c.finished { "" } else { " (NOT finished)" });
                for p in c.failed.iter().chain(&c.changed) {
                    println!("not copied\t{:?}\t{}\t{}", p.kind, p.path.display(), p.detail);
                }
            }
            Err(e) => {
                eprintln!("\n{e}");
                std::process::exit(1);
            }
        }
    }
}
