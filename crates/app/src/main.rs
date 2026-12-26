//! Last Copy: the window. All the thinking is in lastcopy-core; this file only passes questions and answers.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod logic;

use lastcopy_core::{check_shown, collect_items, pick as pick_items, CheckOptions, CollectOptions, Eta, Phase, Progress};
use logic::{answer, fail, gathered, pile, plain, shown, Fail, Row, Sheet};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

#[derive(Default)]
struct Desk {
    old: Option<PathBuf>,
    new: Option<PathBuf>,
    /// The folder the person picked for a collection. The collection itself is a new folder made inside it.
    dest: Option<PathBuf>,
    sheet: Sheet,
    busy: bool,
}

#[derive(Default)]
struct Shared {
    desk: Mutex<Desk>,
    /// Small pictures already made, and the one-at-a-time rule for making them: an old disk dislikes ten readers at once.
    thumbs: Mutex<std::collections::HashMap<usize, Arc<Vec<u8>>>>,
    thumb_turn: Mutex<()>,
    cancel: Arc<AtomicBool>,
}

#[derive(Serialize, Clone)]
struct Tick {
    phase: &'static str,
    files_done: u64,
    files_total: u64,
    bytes_done: u64,
    bytes_total: u64,
    /// Seconds left by the speed of the last half minute. Absent until there is something to measure.
    left: Option<f64>,
}

/// Sends progress to the window a few times a second, with the time left measured from the live speed.
fn ticker(app: AppHandle) -> impl FnMut(&Progress) {
    let (start, mut last, mut eta, mut phase) = (Instant::now(), None::<Instant>, Eta::new(), None::<Phase>);
    move |p: &Progress| {
        let turn = phase != Some(p.phase);
        let end = p.files_total > 0 && p.files_done == p.files_total;
        if !turn && !end && matches!(last, Some(t) if t.elapsed().as_millis() < 200) {
            return;
        }
        if turn {
            eta = Eta::new();
            phase = Some(p.phase);
        }
        last = Some(Instant::now());
        eta.update(start.elapsed().as_secs_f64(), p.bytes_done);
        let (name, timed) = match p.phase {
            Phase::Listing => ("listing", false),
            Phase::Sampling => ("sampling", false),
            Phase::Reading => ("reading", true),
            Phase::Confirming => ("confirming", false),
            Phase::Copying => ("copying", true),
            Phase::Waiting => ("waiting", false),
            Phase::Rereading => ("rereading", true),
        };
        let left = if timed { eta.remaining(p.bytes_total) } else { None };
        let _ = app.emit("progress", Tick { phase: name, files_done: p.files_done, files_total: p.files_total, bytes_done: p.bytes_done, bytes_total: p.bytes_total, left });
    }
}

/// Asks for a folder with the system's own dialog. The page never sees the file system: it gets the name back.
#[tauri::command]
async fn pick(app: AppHandle, shared: State<'_, Shared>, which: String) -> Result<Option<String>, Fail> {
    if shared.desk.lock().unwrap().busy {
        return Err(plain("busy"));
    }
    // (a trial build may have the folder for collected files given in a variable; a release build has only the dialog)
    #[cfg(feature = "trial")]
    if which == "dest" {
        if let Some(preset) = shared.desk.lock().unwrap().dest.clone() {
            return Ok(Some(shown(&preset)));
        }
    }
    let Some(path) = app.dialog().file().blocking_pick_folder().and_then(|f| f.into_path().ok()) else { return Ok(None) };
    let mut d = shared.desk.lock().unwrap();
    match which.as_str() {
        "old" => d.old = Some(path.clone()),
        "new" => d.new = Some(path.clone()),
        "dest" => d.dest = Some(path.clone()),
        _ => return Ok(None),
    }
    if which != "dest" {
        d.sheet = Sheet::default();
    }
    Ok(Some(shown(&path)))
}

/// The two places given on the command line, if any: `last-copy OLD NEW`. They only fill in the first screen.
#[tauri::command]
fn preset(shared: State<'_, Shared>) -> (Option<String>, Option<String>) {
    let d = shared.desk.lock().unwrap();
    (d.old.as_deref().map(shown), d.new.as_deref().map(shown))
}

/// Where the source lives. Opened only by the person's own click, in their browser: the app itself never goes online.
const REPO: &str = "https://github.com/lebedevpa/last-copy";

/// (version, address of the source) for the line at the bottom of the first screen.
#[tauri::command]
fn about() -> (&'static str, &'static str) {
    (env!("CARGO_PKG_VERSION"), REPO)
}

#[tauri::command]
fn open_repo() {
    let tool = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let _ = std::process::Command::new(tool).arg(REPO).spawn();
}

/// What a trial build takes from the environment for the page: (LASTCOPY_AUTO, LASTCOPY_LANG, LASTCOPY_THEME).
#[cfg(feature = "trial")]
#[tauri::command]
fn trial() -> (Option<String>, Option<String>, Option<String>) {
    (std::env::var("LASTCOPY_AUTO").ok(), std::env::var("LASTCOPY_LANG").ok(), std::env::var("LASTCOPY_THEME").ok())
}

/// With LASTCOPY_TRACE set, the trial script's account of what the page shows goes to the terminal.
#[cfg(feature = "trial")]
#[tauri::command]
fn trace(line: String) {
    if std::env::var_os("LASTCOPY_TRACE").is_some() {
        eprintln!("page: {line}");
    }
}

#[tauri::command]
fn start_check(app: AppHandle, shared: State<'_, Shared>) -> Result<(), Fail> {
    let (old, new) = {
        let mut d = shared.desk.lock().unwrap();
        if d.busy {
            return Err(plain("busy"));
        }
        let (Some(old), Some(new)) = (d.old.clone(), d.new.clone()) else { return Err(plain("pick_both")) };
        d.busy = true;
        d.sheet = Sheet::default();
        (old, new)
    };
    shared.cancel.store(false, Ordering::SeqCst);
    let cancel = shared.cancel.clone();
    std::thread::spawn(move || {
        let start = Instant::now();
        // A check only reads. A stopped one leaves nothing behind and the next one starts from the beginning.
        let res = check_shown(&old, &new, &CheckOptions::default(), &cancel, &mut ticker(app.clone()));
        let shared = app.state::<Shared>();
        let mut d = shared.desk.lock().unwrap();
        d.busy = false;
        match res {
            Ok(r) => {
                let (made, lists, views) = pile(&r);
                let a = answer(&r, views, start.elapsed().as_secs_f64());
                d.sheet = Sheet { report: Some(Arc::new(r)), lists: Arc::new(lists), heaps: Arc::new(made), collected: None };
                shared.thumbs.lock().unwrap().clear();
                let _ = app.emit("checked", a);
            }
            Err(e) => {
                let _ = app.emit("failed", fail(e));
            }
        }
    });
    Ok(())
}

#[tauri::command]
fn cancel(shared: State<'_, Shared>) {
    shared.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn rows(shared: State<'_, Shared>, list: String, heap: Option<usize>, offset: usize, limit: usize) -> Vec<Row> {
    shared.desk.lock().unwrap().sheet.rows(&list, heap, offset, limit)
}

#[tauri::command]
fn chosen(shared: State<'_, Shared>, heaps: Vec<usize>) -> (u64, u64) {
    shared.desk.lock().unwrap().sheet.chosen(&heaps)
}

/// Copies the ticked heaps into a new folder that the core makes inside the folder the person picked.
#[tauri::command]
fn start_collect(app: AppHandle, shared: State<'_, Shared>, heaps: Vec<usize>) -> Result<(), Fail> {
    let (report, chosen, parent) = {
        let mut d = shared.desk.lock().unwrap();
        if d.busy {
            return Err(plain("busy"));
        }
        let (Some(r), Some(picked)) = (d.sheet.report.clone(), d.dest.clone()) else { return Err(plain("pick_both")) };
        let chosen = pick_items(&r, &d.sheet.heaps, &heaps);
        if chosen.is_empty() {
            return Err(plain("nothing_chosen"));
        }
        d.busy = true;
        (r, chosen, picked)
    };
    shared.cancel.store(false, Ordering::SeqCst);
    let cancel = shared.cancel.clone();
    std::thread::spawn(move || {
        let items: Vec<_> = chosen.iter().collect();
        let res = collect_items(&report, &items, &parent, &CollectOptions::default(), &cancel, &mut ticker(app.clone()));
        let shared = app.state::<Shared>();
        let mut d = shared.desk.lock().unwrap();
        d.busy = false;
        match res {
            Ok(c) => {
                let g = gathered(&c);
                d.sheet.collected = Some(Arc::new(c));
                let _ = app.emit("collected", g);
            }
            Err(e) => {
                let _ = app.emit("failed", fail(e));
            }
        }
    });
    Ok(())
}

/// Shows the folder with the collected files in the system's file manager.
#[tauri::command]
fn open_collected(shared: State<'_, Shared>) {
    let d = shared.desk.lock().unwrap();
    if let Some(c) = d.sheet.collected.as_ref() {
        #[cfg(windows)]
        let _ = std::process::Command::new("explorer.exe").arg(lastcopy_core::explorer_path(&c.folder)).spawn();
        #[cfg(unix)]
        {
            let tool = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
            let _ = std::process::Command::new(tool).arg(&c.folder).spawn();
        }
    }
}

/// A small JPEG of one of the missing photos. `None` when the file is not a picture we can read (HEIC, RAW, damaged).
fn small_picture(path: &Path) -> Option<Vec<u8>> {
    use image::ImageDecoder;
    if std::fs::metadata(path).ok()?.len() > 80 * 1024 * 1024 {
        return None;
    }
    let mut reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let mut dec = reader.into_decoder().ok()?;
    let turn = dec.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(dec).ok()?;
    img.apply_orientation(turn);
    let small = img.thumbnail(240, 240).to_rgb8();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 74).encode_image(&small).ok()?;
    Some(out)
}

/// Answers `thumb://localhost/<number>`: only files of the current answer can be asked for, and only as a small picture.
fn thumb(app: &AppHandle, uri: &str) -> Option<Arc<Vec<u8>>> {
    let i: usize = uri.rsplit('/').next()?.parse().ok()?;
    let shared = app.state::<Shared>();
    if let Some(hit) = shared.thumbs.lock().unwrap().get(&i) {
        return Some(hit.clone());
    }
    let path = shared.desk.lock().unwrap().sheet.report.as_ref()?.only_old.get(i)?.paths[0].clone();
    let _turn = shared.thumb_turn.lock().unwrap();
    let made = Arc::new(small_picture(&path)?);
    let mut cache = shared.thumbs.lock().unwrap();
    if cache.len() >= 600 {
        cache.clear();
    }
    cache.insert(i, made.clone());
    Some(made)
}

fn main() {
    let shared = Shared::default();
    {
        let mut d = shared.desk.lock().unwrap();
        let mut args = std::env::args_os().skip(1).filter(|a| !a.to_string_lossy().starts_with('-'));
        d.old = args.next().map(PathBuf::from);
        d.new = args.next().map(PathBuf::from);
        #[cfg(feature = "trial")]
        {
            d.old = std::env::var_os("LASTCOPY_OLD").map(PathBuf::from).or(d.old.take());
            d.new = std::env::var_os("LASTCOPY_NEW").map(PathBuf::from).or(d.new.take());
            d.dest = std::env::var_os("LASTCOPY_DEST").map(PathBuf::from);
        }
    }
    let builder = tauri::Builder::default();
    // A trial build walks the window by a script of its own, put in after the page has loaded. A release build has
    // neither the script nor the two commands it talks to.
    #[cfg(feature = "trial")]
    let builder = builder.on_page_load(|webview, payload| {
        if payload.event() == tauri::webview::PageLoadEvent::Finished {
            let _ = webview.eval(include_str!("../trial/trial.js"));
        }
    });
    #[cfg(feature = "trial")]
    let builder = builder.invoke_handler(tauri::generate_handler![pick, preset, trial, trace, about, open_repo, chosen, start_check, cancel, rows, start_collect, open_collected]);
    #[cfg(not(feature = "trial"))]
    let builder = builder.invoke_handler(tauri::generate_handler![pick, preset, about, open_repo, chosen, start_check, cancel, rows, start_collect, open_collected]);
    builder
        .plugin(tauri_plugin_dialog::init())
        .manage(shared)
        .register_asynchronous_uri_scheme_protocol("thumb", |ctx, request, responder| {
            let (app, uri) = (ctx.app_handle().clone(), request.uri().to_string());
            std::thread::spawn(move || {
                let res = match thumb(&app, &uri) {
                    Some(bytes) => tauri::http::Response::builder().status(200).header("Content-Type", "image/jpeg").header("Cache-Control", "no-store").body(bytes.to_vec()),
                    None => tauri::http::Response::builder().status(404).body(Vec::new()),
                };
                responder.respond(res.unwrap());
            });
        })
        .run(tauri::generate_context!())
        .expect("Last Copy could not start");
}
