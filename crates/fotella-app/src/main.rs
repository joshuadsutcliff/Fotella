#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]
//! `fotella <folder>`: add a folder to the library, open the window, scan.
//! `fotella <photo>`: open the photo's folder the same way, with that photo
//! selected, and the chromeless viewer on it over the library.
//! `fotella` with no folder, as a desktop launch passes: open the library on
//! its persisted roots, or on the user's Pictures folder when it has none,
//! or on the home folder when there is no Pictures folder.
//!
//! `--version` prints the version and `--print-capabilities` the capability
//! report, and both exit without a window. `--log-file <file>` copies all
//! output to the file as well, for a Windows build that has no console.
//!
//! The window opens first on what the rebuildable SQLite index already holds.
//! A spawned scan through `fotella-catalog` then walks every persisted root, and
//! its committed rows reach the `fotella-ui` gallery as they are found.
//! Thumbnails come from the `fotella-thumb` packed cache. The index and the thumbnail cache live in
//! the user cache directory, never inside the photo folder. Two things are the
//! exception by design: edits live in the folder's `.fotella.ini` (src/edits.rs)
//! and a library root holds its `.fotella-root` marker.
//!
//! The gallery shows the photos grouped folder by folder (see [`library`]),
//! so `--edit-script`'s `open=<n>` and `mark=<n>` count in that order: the
//! newest folder's photos first. For a single folder that is file name order,
//! the same as the index's.
//!
//! `--album-check` runs without a window: it exports the whole album twice
//! into `fotella-exports/`, rescanning before and after each pass, and fails
//! if an export was ever indexed or exported again as a photo.
//!
//! The toolbar settings menu's two presentation toggles (button labels,
//! file-name captions) are saved to `presentation.ini` in the same cache
//! directory as the index and the thumbnails, or to `--prefs <file>`.
//!
//! The performance settings (decode threads, the thumbnail cache's memory
//! budget, the compute backend) are `fotella-core`'s, read from
//! `fotella_core::default_path()` or `--settings <file>`. A file that cannot
//! be read is reported, here and in the Performance panel, and the defaults
//! are used. `--workers` overrides the file's thread count for one run.

mod albums;
mod capabilities;
mod capture;
mod edits;
#[cfg(test)]
mod fixtures;
// The window reaches a part of these; the rest is the library test seam's.
#[allow(dead_code)]
mod import;
#[allow(dead_code)]
mod index_recovery;
mod instance;
#[allow(dead_code)]
mod library;
#[allow(dead_code)]
mod library_ui;
mod metadata;
mod moves;
mod output_worker;
mod picasa;
mod raw;
mod renderer_probe;
mod sidecar;
#[cfg(test)]
mod thumb_bench;
mod thumbs;

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::{bail, Context, Result};
use fotella_catalog::CatalogIndex;
use fotella_ui::edit::{export_album, EditStep, MetadataChoice};
use fotella_ui::gallery::{self, Entry, LibrarySurface};

use crate::edits::SidecarEdits;
use crate::thumbs::ThumbLoader;

const USAGE: &str = "usage: fotella [<folder>|<photo>] [--version|-V] [--print-capabilities] [--mcp-tools] [--log-file <file>] \
     [--update-helper --wait-pid <pid> --installer <file.msi> --minisig <file> --relaunch <exe>] \
     [--index <file.sqlite>] [--thumbs <dir>] [--workers <n>] [--smoke] \
     [--album-check] [--prefs <file>] [--settings <file.json>] [--window <W>x<H>] \
     [--edit-script open=<n>,show,exposure=<stops>,undo,redo,export,metadata=keep|strip,mark=<n>,unmark=<n>,album,\
     folder=<n>|all,search=<text>,caption=<text>,keywords=<a>;<b>,album-title=<text>,album-description=<text>,text=<text>,rotate=left|right,hold,clear,library,tab=basic|tuning|effects,edit,back,stay,\
     labels=on|off,captions=on|off,prefs,window=<W>x<H>|full,screenshot=<file.png>,\
     perf,perf=backend:auto|cpu|gpu,perf=budget:<MiB>|default,perf=workers:<n>|default,panel=open|close,\
     menu,menu=file|edit|view|folder|picture|create|tools|help|settings|none,wait=<ms>,\
     filllight=<0..1>,highlights=<-1..1>,shadows=<-1..1>,colortemperature=<-1..1>,sharpen=<0..2>,sepia=<0..1>,\
     saturation=<0..2>,tint=<rrggbb>:<0..1>,filteredbw=<rrggbb>:<0..1>,focalbw=<0..1>:<size>:<sharpness>:<cx>:<cy>,softfocus=<0..1>:<size>:<sharpness>:<cx>:<cy>,glow=<0..1>:<radius>,graduatedtint=<rrggbb>:<0..1>:<shade>:<feather>:<split>,filmgrain=<0..1>[:<seed>],neutral=<x>:<y>,reset=<op>,drag=<op>:<value>,\
     effect=sharpen|sepia|bw|warmify|filmgrain|tint|saturation|softfocus|glow|filteredbw|focalbw|graduatedtint|invert|posterize|vignette|pixelate|infrared|heatmap|duotone|lomo|holga|hdr|orton|sixties|crossprocess|border|polaroid|dropshadow|museummatte|cinemascope|pencilsketch|neon|comicbook|boost|soften|focalzoom]";
/// The presentation preferences' file name, beside the index and thumbnails.
/// Where the presentation preferences lived before they joined the settings
/// file, beside the index and thumbnails; read once to migrate them.
const LEGACY_PREFS_FILE: &str = "presentation.ini";
/// Must match the edge the gallery requests thumbnails at, or every request
/// bypasses the cache.
const THUMB_EDGE: u32 = gallery::THUMB_EDGE;

struct Args {
    /// `None` for a launch that names no folder or photo.
    folder: Option<PathBuf>,
    print_capabilities: bool,
    mcp_tools: bool,
    index: Option<PathBuf>,
    thumbs: Option<PathBuf>,
    workers: Option<usize>,
    smoke: bool,
    album_check: bool,
    edit_script: Vec<EditStep>,
    prefs: Option<PathBuf>,
    settings: Option<PathBuf>,
    window: Option<(f32, f32)>,
}

/// `1280x800` as logical width and height.
fn parse_size(s: &str) -> Result<(f32, f32)> {
    let (w, h) = s.split_once('x').context("--window wants <W>x<H>")?;
    let (w, h): (f32, f32) = (
        w.parse().context("--window width")?,
        h.parse().context("--window height")?,
    );
    if w < 320.0 || h < 240.0 {
        bail!("--window {s} is smaller than 320x240");
    }
    Ok((w, h))
}

fn parse_args() -> Result<Args> {
    let mut folder = None;
    let mut print_capabilities = false;
    let mut mcp_tools = false;
    let mut index = None;
    let mut thumbs = None;
    let mut workers = None;
    let mut smoke = false;
    let mut album_check = false;
    let mut edit_script = Vec::new();
    let mut prefs = None;
    let mut settings = None;
    let mut window = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--prefs" => prefs = Some(PathBuf::from(it.next().context(USAGE)?)),
            "--settings" => settings = Some(PathBuf::from(it.next().context(USAGE)?)),
            "--window" => window = Some(parse_size(&it.next().context(USAGE)?)?),
            "--index" => index = Some(PathBuf::from(it.next().context(USAGE)?)),
            "--thumbs" => thumbs = Some(PathBuf::from(it.next().context(USAGE)?)),
            "--workers" => workers = Some(it.next().context(USAGE)?.parse().context("--workers")?),
            "--smoke" => smoke = true,
            "--album-check" => album_check = true,
            "--edit-script" => {
                edit_script = EditStep::parse_script(&it.next().context(USAGE)?)
                    .map_err(anyhow::Error::msg)?
            }
            "--print-capabilities" => print_capabilities = true,
            "--mcp-tools" => mcp_tools = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                println!("fotella {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            // The process serial number older macOS launch services pass.
            _ if a.starts_with("-psn_") => {}
            _ if a.starts_with("--") => bail!("unknown option {a}\n{USAGE}"),
            _ if folder.is_none() => folder = Some(PathBuf::from(a)),
            _ => bail!("{USAGE}"),
        }
    }
    Ok(Args {
        folder,
        print_capabilities,
        mcp_tools,
        index,
        thumbs,
        workers,
        smoke,
        album_check,
        edit_script,
        prefs,
        settings,
        window,
    })
}

/// Write a scripted screenshot as a PNG. The gallery hands over RGBA.
fn save_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let img = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| format!("{} bytes is not a {width}x{height} RGBA image", rgba.len()))?;
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    img.save_with_format(path, image::ImageFormat::Png)
        .map_err(|e| e.to_string())
}

/// Take the instance lock for this launch's state scope, or end the process.
///
/// A second process in the scope writes `opened` (the file or folder the
/// launch names) to the first and exits 0. A lock the state directory cannot
/// hold refuses to start and exits 1, with nothing else opened.
fn take_instance_lock(index: Option<&Path>, opened: Option<&Path>) -> instance::InstanceGuard {
    let Some(dir) = fotella_core::state_dir(index) else {
        instance::refuse(
            "Fotella cannot start: it found no home directory to keep its state in. Give --index a \
             directory on a local disk.",
        );
        std::process::exit(1);
    };
    match instance::acquire(&dir, instance::LockProbe::from_env()) {
        Ok(instance::Acquire::Held(guard)) => {
            instance::checkpoint("lock-held");
            guard
        }
        Ok(instance::Acquire::Busy { owner_pid }) => {
            match instance::hand_off(&dir, opened, std::time::SystemTime::now()) {
                Ok(instance::HandOff::Written(_) | instance::HandOff::NothingToSend) => {
                    std::process::exit(0)
                }
                Ok(instance::HandOff::Stuck) => {
                    if instance::recover_stuck_owner(&dir, owner_pid) {
                        if let Ok(instance::Acquire::Held(guard)) =
                            instance::acquire(&dir, instance::LockProbe::from_env())
                        {
                            instance::checkpoint("lock-held");
                            return guard;
                        }
                    }
                    instance::refuse(&instance::stuck_message(owner_pid));
                    std::process::exit(1);
                }
                Err(error) => {
                    instance::refuse(&format!(
                        "Fotella is already running, and its request folder in {} cannot take \
                         this launch ({error}).",
                        dir.display()
                    ));
                    std::process::exit(1);
                }
            }
        }
        Ok(instance::Acquire::Unsupported) => {
            instance::refuse(&instance::unsupported_message(&dir));
            std::process::exit(1);
        }
        Err(error) => {
            instance::refuse(&instance::lock_failed_message(&dir, &error));
            std::process::exit(1);
        }
    }
}

/// What the Windows `--update-helper` mode asks for, decided before the
/// instance lock, the log relay or any window.
#[derive(Debug, PartialEq, Eq)]
enum HelperDispatch {
    NotHelper,
    /// `--update-helper` without its four values.
    Malformed,
    Run(fotella_update::apply::HelperArgs),
}

fn helper_dispatch(args: &[String]) -> HelperDispatch {
    if !args.iter().any(|a| a == "--update-helper") {
        return HelperDispatch::NotHelper;
    }
    match fotella_update::apply::parse_helper_args(args) {
        Some(helper) => HelperDispatch::Run(helper),
        None => HelperDispatch::Malformed,
    }
}

/// Run the helper: 0 on success, 1 on failure, 2 off Windows.
fn run_update_helper(helper: &fotella_update::apply::HelperArgs) -> i32 {
    #[cfg(windows)]
    {
        use fotella_update::apply::{helper_failure_message, helper_log, helper_log_path};
        // The helper has no console and no stderr: the log file and the
        // error dialog are the only ways a failure reaches anyone.
        let log = helper_log_path();
        helper_log(&log, &format!("update helper started: {helper:?}"));
        match fotella_update::apply::run_helper(helper, &log) {
            Ok(()) => {
                helper_log(&log, "update helper finished");
                0
            }
            Err(error) => {
                helper_log(&log, &format!("update helper failed: {error}"));
                eprintln!("fotella: update helper: {error}");
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("Fotella update failed")
                    .set_description(helper_failure_message(&error, &log))
                    .set_buttons(rfd::MessageButtons::Ok)
                    .show();
                1
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = helper;
        eprintln!("fotella: --update-helper runs on Windows only");
        2
    }
}

fn main() -> Result<()> {
    // The update helper first, ahead of the log relay, the instance lock and
    // any window: it only waits for the old app, installs and relaunches.
    let raw: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    match helper_dispatch(&raw) {
        HelperDispatch::NotHelper => {}
        HelperDispatch::Malformed => {
            let message =
                "fotella: --update-helper needs --wait-pid, --installer, --minisig and --relaunch";
            eprintln!("{message}");
            // A windowless helper has no stderr: log it and show it too.
            #[cfg(windows)]
            {
                use fotella_update::apply::{helper_failure_message, helper_log, helper_log_path};
                use fotella_update::UpdateError;
                let log = helper_log_path();
                helper_log(&log, message);
                rfd::MessageDialog::new()
                    .set_level(rfd::MessageLevel::Error)
                    .set_title("Fotella update failed")
                    .set_description(helper_failure_message(
                        &UpdateError::Install(message.into()),
                        &log,
                    ))
                    .set_buttons(rfd::MessageButtons::Ok)
                    .show();
            }
            std::process::exit(1);
        }
        HelperDispatch::Run(helper) => std::process::exit(run_update_helper(&helper)),
    }
    // Before anything prints: with `--log-file` this process only relays a
    // second run of itself, so that run's every line reaches the file.
    let mut argv: Vec<OsString> = std::env::args_os().skip(1).collect();
    if let Some(at) = argv.iter().position(|a| a == "--log-file") {
        let log = argv.get(at + 1).map(PathBuf::from).context(USAGE)?;
        argv.drain(at..at + 2);
        let code = run_logged(&log, &argv)?;
        std::process::exit(code);
    }
    // Ahead of the panic log, so `--version` and `--help` print only
    // themselves and exit.
    let args = parse_args()?;
    if args.mcp_tools {
        let idx = CatalogIndex::open_in_memory()?;
        let server = fotella_agent::AgentServer::new(idx);
        for tool in server.mcp_tools() {
            println!("{}: {}", tool.name, tool.description.unwrap_or_default());
        }
        return Ok(());
    }
    // First after that, so a panic anywhere after this, including one on the
    // event path that aborts instead of unwinding, leaves its message on disk.
    match fotella_core::panic_log::install(fotella_core::panic_log::APP) {
        Some(p) => println!("panic log: {}", p.display()),
        None => println!("panic log: none (no home directory); panics go to stderr only"),
    }
    // Options > File Types and Detect duplicates while importing, before the
    // library opens, so the first scan and the watcher already follow them. A
    // scripted or smoke run keeps the defaults, as its session does.
    if !args.smoke && args.edit_script.is_empty() {
        let saved = args
            .prefs
            .clone()
            .or_else(|| args.settings.clone())
            .unwrap_or_else(fotella_core::default_path);
        let (types, import) = fotella_ui::prefs::load_file_type_prefs(&saved);
        fotella_core::set_active_file_types(types);
        fotella_core::set_detect_duplicates_active(import.detect_duplicates);
    }
    // The folder the launch names, and the photo when it names one: a photo
    // opens its folder with that photo selected.
    let (named, selected) = match &args.folder {
        Some(folder) => {
            let path = folder
                .canonicalize()
                .with_context(|| format!("cannot open {}", folder.display()))?;
            if path.is_file() {
                let parent = path
                    .parent()
                    .map(Path::to_path_buf)
                    .with_context(|| format!("{} has no folder", path.display()))?;
                (Some(parent), Some(path))
            } else {
                (Some(path), None)
            }
        }
        None => (None, None),
    };
    if let Some(root) = named.as_ref().filter(|r| !r.is_dir()) {
        bail!("{} is not a folder", root.display());
    }
    if args.album_check {
        let root = named.context("--album-check needs a <folder>")?;
        let tag = format!("{:016x}", fnv1a(root.to_string_lossy().as_bytes()));
        // The check owns a library of its own, so it walks only this folder.
        let index_path = match args.index {
            Some(p) => p,
            None => {
                let dir = cache_dir()?.join(format!("album-check-{tag}"));
                std::fs::create_dir_all(&dir)
                    .with_context(|| format!("cannot create {}", dir.display()))?;
                dir.join("index.sqlite")
            }
        };
        return run_album_check(&root, &index_path);
    }
    // WI-40: the instance lock comes first, before the renderer probe, the
    // index, any recovery and any journal. A second process in this scope
    // hands its argument over and exits here; an unsupported lock refuses to
    // start. `--print-capabilities` opens no library and takes no lock.
    let instance_guard = if args.print_capabilities {
        None
    } else {
        Some(take_instance_lock(
            args.index.as_deref(),
            selected.as_deref().or(named.as_deref()),
        ))
    };
    // The window path only, before any thread starts (set_var). Under
    // --log-file the relay never gets here; the child that opens the window does.
    if !args.print_capabilities {
        let decision = renderer_probe::probe();
        println!("renderer probe: {decision:?}");
    }
    // One library by default. The set of roots lives beside the database, so a
    // database per opened folder would share one roots file and index every
    // root into each of them.
    // The index stays in the cache directory. The album book and the roots
    // file go to the settings directory. Under an explicit `--index` they stay
    // beside the index, so a scripted run never touches the user's real ones.
    let settings_dir = if args.index.is_none() && !args.print_capabilities {
        fotella_core::default_path().parent().map(Path::to_path_buf)
    } else {
        None
    };
    let index_path = match args.index {
        Some(p) => p,
        None => cache_dir()?.join("library.sqlite"),
    };
    if let Some(dir) = &settings_dir {
        library::set_settings_scope(dir.clone());
    }
    // WI-09: the move journal is state, so it lives in the state directory
    // the instance lock holds. Under `--index` that is the index directory,
    // the path an earlier build used. With no lock (`--print-capabilities`)
    // no move runs, and the path beside the index is only a placeholder.
    let move_journal = match &instance_guard {
        Some(guard) => moves::journal_path(guard.state_dir()),
        None => moves::legacy_journal_path(&index_path),
    };

    // Open the persisted library without walking it: the window opens on what
    // the index already holds, its first tick spawns the bounded scan, and
    // committed rows reach the grid as they are found. A library that cannot
    // be read, or a folder it refuses, is shown in the window rather than
    // stopping it from opening. `--print-capabilities` opens no window, so it
    // reads and writes no library.
    // The index is checked once, before the library opens: a damaged one is
    // moved aside and rebuilt, a newer one waits for the user's choice, and
    // either way the window opens and says so.
    let library = if args.print_capabilities {
        None
    } else {
        instance::checkpoint("index-open");
        let startup =
            index_recovery::open_or_rebuild_index(&index_path, std::time::SystemTime::now());
        if startup != index_recovery::IndexStartup::Healthy {
            eprintln!("library index: {startup:?}");
        }
        // The one-time move of the album book and the roots file, under the
        // instance lock and after the index check, before anything reads them.
        let mut state_notices = match &settings_dir {
            Some(dir) => relocate_state_files(&index_path, dir),
            None => Vec::new(),
        };
        // Moves a crash interrupted are finished next, before the library
        // opens, so its first scan never sees a half-moved tree. An unusable
        // index (newer, or not rebuilt) skips this and leaves the journal.
        instance::checkpoint("move-recovery");
        let mut move_notices = match startup {
            index_recovery::IndexStartup::NewerSchema { .. }
            | index_recovery::IndexStartup::RebuildFailed { .. } => Vec::new(),
            _ => {
                moves::recover_pending_moves(
                    &index_path,
                    &move_journal,
                    matches!(startup, index_recovery::IndexStartup::Rebuilt { .. }),
                )
                .notices
            }
        };
        for notice in &move_notices {
            eprintln!("move recovery: {notice}");
        }
        state_notices.append(&mut move_notices);
        let move_notices = state_notices;
        let controller = library_ui::LibraryController::open_after_startup(
            &index_path,
            index_path.with_file_name("import-journal"),
            &startup,
        );
        controller.add_startup_notices(move_notices);
        instance::checkpoint("library-open");
        // The first process serves the requests second processes leave.
        if let Some(guard) = &instance_guard {
            let dir = guard.state_dir().to_path_buf();
            // The Picasa-import log and the trash undo journal are state.
            controller.set_state_dir(dir.clone());
            controller.set_open_request_source(Arc::new(move || instance::take_requests(&dir)));
        }
        Some(Arc::new(controller))
    };
    // Test seam (see `instance`): stop with the lock held and the library
    // open, before the thumbnail cache, the output journal and the window.
    if instance::stop_after_startup() {
        if let Some(library) = &library {
            library.shutdown();
        }
        return Ok(());
    }
    let persisted: Vec<PathBuf> = library
        .as_ref()
        .map(|l| l.snapshot().roots.into_iter().map(|r| r.path).collect())
        .unwrap_or_default();
    // The folder to add: the named one, or with none named and no persisted
    // roots, the Pictures folder. The home folder fallback is opened but not
    // added, so a first launch never scans the whole home folder.
    // `--print-capabilities` opens no library, so it resolves no folder: it
    // names the named folder, if any, only to tag its thumbnail cache.
    // While the first-run setup is pending the silent Pictures default is not
    // added. Persisted roots still load and scan. A scripted run (smoke, edit
    // script, a photo argument) never waits on the setup window.
    let setup_pending = !args.print_capabilities
        && !args.smoke
        && args.edit_script.is_empty()
        && selected.is_none()
        && fotella_ui::gallery::setup_due(
            args.settings
                .clone()
                .unwrap_or_else(fotella_core::default_path)
                .as_path(),
        );
    let (root, add) = match named {
        named if args.print_capabilities => (named.unwrap_or_default(), false),
        named => {
            if named.is_none() && !persisted.is_empty() {
                println!("launch: {} persisted library roots", persisted.len());
            }
            let dir_note = |dir: &Path| {
                println!(
                    "launch: no persisted library roots, opening {}",
                    dir.display()
                );
            };
            library_ui::launch_folder(named, &persisted, setup_pending, || {
                let (dir, pictures) = match default_folder() {
                    Ok(found) => found,
                    // The setup window needs no folder to open on.
                    Err(_) if setup_pending => (PathBuf::new(), false),
                    Err(error) => return Err(error.to_string()),
                };
                dir_note(&dir);
                Ok((dir, pictures))
            })
            .map_err(anyhow::Error::msg)?
        }
    };
    if let (Some(library), true) = (&library, add) {
        if let Err(reason) = library.add_root_path(&root) {
            eprintln!("library: cannot add {}: {reason}", root.display());
        }
    }
    if let Some(photo) = &selected {
        println!(
            "launch: folder={} selected={}",
            root.display(),
            photo.file_name().unwrap_or_default().to_string_lossy()
        );
    }
    let tag = format!("{:016x}", fnv1a(root.to_string_lossy().as_bytes()));
    let thumbs_dir = match args.thumbs {
        Some(p) => p,
        None => cache_dir()?.join(format!("thumbs-{tag}")),
    };
    let initial = library.as_ref().map(|l| l.snapshot()).unwrap_or_default();
    let entries = initial.entries.as_ref().clone();
    let folders = initial.folders.as_ref().clone();

    // WI-17: Picasa courtesy seeding is on. The store reads `.picasa.ini`,
    // then `Picasa.ini`, beside each folder and seeds absent fields once.
    // It never writes either file.
    // A parked library (an index that is newer or could not be rebuilt) gets
    // no metadata store, so this never opens a refused index. After an
    // in-window Rebuild the store stays off until the next launch.
    let meta_store: Arc<dyn fotella_ui::metadata::MetadataStore> =
        match library.as_ref().filter(|l| l.is_open()) {
            None => Arc::new(fotella_ui::metadata::NoMetadata),
            Some(_) => match CatalogIndex::open(&index_path) {
                // The album titles live beside the index database, in one file.
                Ok(meta_index) => Arc::new(
                    metadata::SidecarMetadata::production(meta_index)
                        .with_album_book(library::album_book_path(&index_path))
                        .with_move_journal(move_journal.clone()),
                ),
                Err(error) => {
                    eprintln!(
                        "cannot open index {} for metadata: {error}; metadata is off",
                        index_path.display()
                    );
                    Arc::new(fotella_ui::metadata::NoMetadata)
                }
            },
        };
    let settings_path = args.settings.unwrap_or_else(fotella_core::default_path);
    let settings_path_for_prefs = settings_path.clone();
    let (settings, settings_error) = read_settings(&settings_path);
    match &settings_error {
        None => println!("performance settings: {}", settings_path.display()),
        Some(e) => eprintln!("performance settings: {e}; using the defaults"),
    }
    let workers = args.workers.unwrap_or(settings.worker_threads);
    let from = if args.workers.is_some() {
        "--workers"
    } else {
        "settings"
    };
    println!("decode workers: {workers} (from {from})");
    let backend = settings.backend_selection();
    println!(
        "compute backend: requested {:?}, thumbnails on {:?}{}",
        backend.requested,
        backend.active,
        backend
            .fallback_reason
            .map_or(String::new(), |r| format!(" ({r})"))
    );
    // The display lookup table's device. It is armed only for a managed
    // display, which needs a recorded compositor observation. Until then
    // the device is open and the table refuses with the fallback's reason.
    // WI-19: no render node runs on this device in 1.0. The open stays at
    // startup, not lazy, because the display runtime takes the device when
    // the window's surface arrives, before any Settings panel is shown.
    let display_gpu = match settings.backend {
        fotella_core::ComputeBackend::Cpu => {
            Err("the app started with the CPU backend, so it opened no GPU device".to_string())
        }
        _ => fotella_gpu::GpuContext::new().map(Arc::new),
    };
    match &display_gpu {
        Ok(g) => println!("GPU device: {}", g.adapter()),
        Err(e) => println!("GPU device: none ({e})"),
    }

    // One settings file for both halves of the toolbar settings menu.
    let prefs_path = args.prefs.unwrap_or(settings_path_for_prefs);
    if !args.print_capabilities {
        migrate_presentation(&prefs_path);
    }

    let t = Instant::now();
    // The application's one memory governor: the thumbnail cache, decode,
    // render and export all lease from it, and no other governor is made.
    let memory_governor = settings
        .memory_governor()
        .map_err(|error| anyhow::anyhow!(error))?;
    // RAW photos decode once each in the isolated worker, under the same
    // governor, and that one decode feeds the thumbnail, preview and export.
    // WI-34: startup asks the worker for its version. A missing or
    // different worker turns RAW support off with the reason: the library
    // shows a persistent notice and every RAW row says why. The app still
    // starts. An app-only developer build (`cargo build -p fotella-app`)
    // has no worker. scripts/build-app.sh builds and places it.
    let worker = raw::worker_path();
    let raw_off = match raw::handshake(&worker, raw::HANDSHAKE_TIMEOUT) {
        Ok(()) => {
            println!("RAW worker: {}", worker.display());
            None
        }
        Err(why) => {
            eprintln!("warning: {}: {why}", raw::RAW_UNAVAILABLE);
            Some(why)
        }
    };
    let raw_sources =
        Arc::new(raw::RawSources::new(worker, memory_governor.clone()).with_unavailable(raw_off));
    let loader = Arc::new(
        ThumbLoader::open_with_governor(&thumbs_dir, THUMB_EDGE, memory_governor.clone())
            .with_context(|| format!("cannot open thumbnail cache {}", thumbs_dir.display()))?
            .with_raw(raw_sources.clone()),
    );
    // The capability report, aggregated in src/capabilities.rs from the open
    // cache, the RAW supervisor and the same profile source handed to the
    // UI; core alone cannot reach those lanes. Only run probe_all when
    // --print-capabilities is requested so normal launch never creates an extra
    // wgpu::Instance or calls Win32 OpenPrinterW on the pre-window path.
    let display_source: Arc<dyn fotella_image::display::DisplayProfileSource> =
        Arc::from(fotella_image::display::platform_source());
    if args.print_capabilities {
        let capabilities = capabilities::probe_all(
            &loader,
            &raw_sources,
            display_source.as_ref(),
            &std::env::temp_dir(),
        );
        for line in capabilities.ci_lines() {
            println!("{line}");
        }
        return Ok(());
    }
    // Under pressure a plan's first step evicts the resident thumbnails and
    // the kept RAW decodes.
    let relief: Arc<dyn fotella_core::PressureRelief> = loader.clone();
    memory_governor.register_relief(&relief);
    let raw_relief: Arc<dyn fotella_core::PressureRelief> = raw_sources.clone();
    memory_governor.register_relief(&raw_relief);
    println!(
        "thumbnail cache {} opened in {:.1} ms, share {} MiB of the {} MiB pixel budget",
        thumbs_dir.display(),
        t.elapsed().as_secs_f64() * 1e3,
        settings.memory_budget_mb / fotella_core::THUMBNAIL_SHARE_DIVISOR,
        settings.memory_budget_mb
    );

    let edits = Arc::new(
        SidecarEdits::with_governor(memory_governor.clone()).with_raw(raw_sources.clone()),
    );
    // Beside library.sqlite. The journal is app-owned and no catalog step.
    let output = library.as_ref().map(|_| {
        instance::checkpoint("journal-open");
        Arc::new(output_worker::OutputWorker::production(
            index_path.parent().unwrap_or(Path::new(".")),
            memory_governor.clone(),
        )) as Arc<dyn fotella_ui::print_view::OutputSurface>
    });
    arm_exit_summary(edits.clone(), loader.clone());
    gallery::run(gallery::Config {
        // The gallery appends the live library count to this.
        title: format!("fotella: {}", root.display()),
        entries,
        folders,
        loader: loader.clone(),
        edits: edits.clone(),
        workers,
        metadata: meta_store.clone(),
        library: library.clone().map(|l| l as Arc<dyn LibrarySurface>),
        smoke: args.smoke,
        root: Some(root.clone()),
        edit_script: args.edit_script,
        prefs_path: Some(prefs_path),
        performance: gallery::Performance {
            settings,
            path: Some(settings_path),
            load_error: settings_error,
        },
        window: args.window,
        snapshot: Some(save_png),
        output,
        // A photo argument opens its folder in the library with that photo
        // selected, and the chromeless viewer on it over the library. A
        // scripted run opens no viewer and starts its script on the photo.
        viewer: selected,
        // The managed display path leases its frames from the same governor
        // and finds the monitor profile through the platform adapter. It is
        // managed only for a surface a retained compositor measurement
        // covers; the shipped table is empty, so this reports a fallback.
        display: Some(fotella_ui::display::DisplayConfig {
            governor: memory_governor.clone(),
            source: display_source,
            gpu: display_gpu,
        }),
    })?;
    if let Some(library) = &library {
        library.shutdown();
    }
    match take_exit_summary() {
        Some(summary) => summary(),
        None => Ok(()),
    }
}

/// The exit summary: the sidecar parse count and the thumbnail cache's
/// counters, after its last flush. It runs once, on whichever comes first:
/// `gallery::run` returning, or the process exiting from inside the event
/// loop, as the macOS application menu's Quit (Cmd+Q) does, which never
/// returns to `main`.
type ExitSummary = Box<dyn FnOnce() -> Result<()> + Send>;
static EXIT_SUMMARY: Mutex<Option<ExitSummary>> = Mutex::new(None);

fn take_exit_summary() -> Option<ExitSummary> {
    EXIT_SUMMARY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
}

unsafe extern "C" {
    /// The C library's exit hook registration, on every supported platform.
    fn atexit(callback: extern "C" fn()) -> std::os::raw::c_int;
}

extern "C" fn print_exit_summary() {
    if let Some(summary) = take_exit_summary() {
        if let Err(e) = summary() {
            let _ = writeln!(std::io::stderr(), "{e:#}");
        }
    }
}

/// Arm the exit summary for `edits` and `loader`.
fn arm_exit_summary(edits: Arc<SidecarEdits>, loader: Arc<ThumbLoader>) {
    *EXIT_SUMMARY.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(move || {
        // `writeln!`, not `println!`: a closed stdout must not panic inside
        // the exit hook.
        let mut out = std::io::stdout();
        let _ = writeln!(out, "sidecar parses: {}", edits.parses());
        let s = loader.finish().context("cannot flush thumbnail cache")?;
        let _ = writeln!(
            out,
            "thumbnail cache: {} hits, {} misses, {} generated, {} failed, {} entries",
            s.hits, s.misses, s.generated, s.failed, s.entries
        );
        let _ = writeln!(
            out,
            "thumbnail cache usage: budget {} bytes, {} bytes on disk, {} bytes in memory, {} \
             evicted",
            s.status
                .budget_bytes
                .map_or("none".into(), |b| b.to_string()),
            s.status.live_bytes,
            s.status.resident_bytes,
            s.status.evictions
        );
        let _ = out.flush();
        Ok(())
    }));
    // SAFETY: `print_exit_summary` is a plain `extern "C" fn()` that takes no
    // arguments and does not panic: its writes ignore errors and its failure
    // is a value.
    let refused = unsafe { atexit(print_exit_summary) } != 0;
    if refused {
        eprintln!("exit summary: the exit hook was refused; it prints only on a normal return");
    }
}

/// `--log-file <log>`: run this binary again with `args`, which no longer
/// hold the flag, and copy each line of its stdout and stderr to `log` and to
/// this process's own streams. A Windows GUI build has no console, so the
/// file is its record. Returns the second run's exit code.
fn run_logged(log: &Path, args: &[OsString]) -> Result<i32> {
    let file = std::fs::File::create(log)
        .with_context(|| format!("cannot create log file {}", log.display()))?;
    let file = Arc::new(Mutex::new(file));
    let exe = std::env::current_exe().context("cannot find this executable to relaunch")?;
    let mut command = Command::new(&exe);
    command
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // No console window flashes for the second run on Windows.
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("cannot relaunch {}", exe.display()))?;
    let out = child.stdout.take().context("no stdout pipe")?;
    let err = child.stderr.take().context("no stderr pipe")?;
    let to_out = tee(out, file.clone(), std::io::stdout);
    let to_err = tee(err, file, std::io::stderr);
    let status = child.wait().context("cannot wait for the relaunched run")?;
    let _ = to_out.join();
    let _ = to_err.join();
    Ok(status.code().unwrap_or(1))
}

/// Copy `from` line by line to `file` and to the stream `console` returns,
/// on a thread of its own. A console write that fails is dropped: a GUI
/// build may have no console at all.
fn tee<R, W>(
    from: R,
    file: Arc<Mutex<std::fs::File>>,
    console: fn() -> W,
) -> std::thread::JoinHandle<()>
where
    R: Read + Send + 'static,
    W: Write + 'static,
{
    std::thread::spawn(move || {
        let mut from = BufReader::new(from);
        let mut line = Vec::new();
        while matches!(from.read_until(b'\n', &mut line), Ok(n) if n > 0) {
            if let Ok(mut f) = file.lock() {
                let _ = f.write_all(&line);
                let _ = f.flush();
            }
            let _ = console().write_all(&line);
            line.clear();
        }
    })
}

/// The folder a launch that names none opens when the library has no roots:
/// the user's Pictures folder, `true`, or the home folder when there is no
/// Pictures folder, `false`. Pictures is `%USERPROFILE%\Pictures` on Windows,
/// `$XDG_PICTURES_DIR` or `~/Pictures` on Linux and `~/Pictures` on macOS.
fn default_folder() -> Result<(PathBuf, bool)> {
    let home = if cfg!(windows) {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    } else {
        std::env::var_os("HOME")
    }
    .filter(|h| !h.is_empty())
    .map(PathBuf::from)
    .context("no home folder to open; pass a <folder>")?;
    let xdg = if cfg!(all(unix, not(target_os = "macos"))) {
        std::env::var_os("XDG_PICTURES_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    } else {
        None
    };
    let pictures = xdg.unwrap_or_else(|| home.join("Pictures"));
    let (dir, is_pictures) = if pictures.is_dir() {
        (pictures, true)
    } else {
        (home, false)
    };
    let dir = dir
        .canonicalize()
        .with_context(|| format!("cannot open {}", dir.display()))?;
    Ok((dir, is_pictures))
}

/// The performance settings at `path`, and why they could not be read if
/// they could not. A missing file is the first run, not an error.
fn read_settings(path: &Path) -> (fotella_core::PerformanceSettings, Option<String>) {
    // The one settings file: its performance half, flat or unified.
    match fotella_core::Settings::try_load(path) {
        Ok(s) => (s.performance, None),
        Err(fotella_core::SettingsLoadError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            (fotella_core::load(path), None)
        }
        Err(e) => (
            fotella_core::load(path),
            Some(format!("{} ({e})", path.display())),
        ),
    }
}

/// Add `root` to the library at `index_path`, run one bounded pass and list the
/// photos back out of the index, skipping rows whose file has since
/// disappeared. The count is the photos the walk found.
fn scan_and_count(root: &Path, index_path: &Path) -> Result<(u64, Vec<Entry>)> {
    let t = Instant::now();
    let mut library = library::AppLibrary::open(index_path)?;
    library.add_root(root)?;
    let report = library.scan(fotella_catalog::ScanOptions::library_default(), |_| {})?;
    let photos: u64 = report
        .roots
        .iter()
        .filter_map(|root| match &root.result {
            fotella_catalog::RootScanResult::Scanned { end, .. } => Some(end.photos),
            _ => None,
        })
        .sum();
    let scan_ms = t.elapsed().as_secs_f64() * 1e3;

    let t = Instant::now();
    let index = CatalogIndex::open(index_path)
        .with_context(|| format!("cannot open index {}", index_path.display()))?;
    let paths = index.all_paths()?;
    let index_ms = t.elapsed().as_secs_f64() * 1e3;

    let entries = entries_from_index(root, &paths);
    println!(
        "scanned {photos} photos in {scan_ms:.1} ms; index {} rows, {} shown, read in {index_ms:.1} ms ({})",
        paths.len(),
        entries.len(),
        index_path.display()
    );
    Ok((photos, entries))
}

/// [`scan_and_count`] for a caller that only wants the photos.
#[cfg(test)]
fn scan_and_index(root: &Path, index_path: &Path) -> Result<Vec<Entry>> {
    Ok(scan_and_count(root, index_path)?.1)
}

#[cfg(test)]
use library_ui::library_ordered;

/// [`library_ordered`] with no capture order: each folder in file name order.
#[cfg(test)]
fn library(root: &Path, entries: Vec<Entry>) -> (Vec<Entry>, Vec<gallery::Folder>) {
    library_ordered(root, entries, &[])
}

/// What one pass of the album check saw and wrote.
struct AlbumPass {
    /// Photos the scanner found in the folder.
    scanned: usize,
    /// Rows in the catalog index after this pass's scan.
    indexed: u64,
    /// The photos listed back from the index, which the export ran over.
    photos: Vec<PathBuf>,
    written: Vec<PathBuf>,
    failed: Vec<String>,
}

/// Scan, index and export the whole album `passes` times, keeping every
/// photo's metadata, then scan and index once more, so there are `passes + 1`
/// reports and the last writes nothing. Each pass's export runs over a fresh
/// scan, the way a user reopening the folder would.
fn album_check(root: &Path, index_path: &Path, passes: usize) -> Result<Vec<AlbumPass>> {
    let mut reports = Vec::new();
    // One store for every pass, so its sidecar cache sees every write. The
    // check opens no thumbnail cache, so this governor is the process's one.
    let governor = fotella_core::PerformanceSettings::default()
        .memory_governor()
        .map_err(|error| anyhow::anyhow!(error))?;
    let raw_sources = Arc::new(raw::RawSources::new(raw::worker_path(), governor.clone()));
    let edits = SidecarEdits::with_governor(governor).with_raw(raw_sources);
    for pass in 0..=passes {
        let (scanned, entries) = scan_and_count(root, index_path)?;
        let scanned = scanned as usize;
        let photos: Vec<PathBuf> = entries.into_iter().map(|e| e.path).collect();
        let indexed = CatalogIndex::open(index_path)?.count()?;
        let (mut written, mut failed) = (Vec::new(), Vec::new());
        if pass < passes {
            let plan: Vec<_> = photos
                .iter()
                .map(|p| (p.clone(), MetadataChoice::Keep))
                .collect();
            for r in export_album(&edits, &plan) {
                match r.outcome {
                    Ok(out) => written.push(out),
                    Err(e) => failed.push(format!("{}: {e}", r.photo.display())),
                }
            }
        }
        reports.push(AlbumPass {
            scanned,
            indexed,
            photos,
            written,
            failed,
        });
    }
    Ok(reports)
}

/// Why the album check failed, or `None` if every pass saw the same photos
/// and wrote one export per photo, none of them an export of an export.
fn album_check_failure(reports: &[AlbumPass]) -> Option<String> {
    let first = reports.first()?;
    for (n, r) in reports.iter().enumerate().map(|(i, r)| (i + 1, r)) {
        if (r.scanned, r.indexed) != (first.scanned, first.indexed) {
            return Some(format!(
                "pass {n} scanned {} and indexed {}, pass 1 scanned {} and indexed {}",
                r.scanned, r.indexed, first.scanned, first.indexed
            ));
        }
        if r.photos != first.photos {
            return Some(format!(
                "pass {n} exported a different set of photos than pass 1"
            ));
        }
        if !r.failed.is_empty() {
            return Some(format!("pass {n} failed: {}", r.failed.join("; ")));
        }
        if let Some(bad) = r
            .written
            .iter()
            .find(|w| w.to_string_lossy().contains("-fotella-fotella"))
        {
            return Some(format!("pass {n} exported an export: {}", bad.display()));
        }
        if n < reports.len() && r.written.len() != r.photos.len() {
            return Some(format!(
                "pass {n} wrote {} files for {} photos",
                r.written.len(),
                r.photos.len()
            ));
        }
    }
    None
}

/// `--album-check`: two album exports with a rescan around each, no window.
fn run_album_check(root: &Path, index_path: &Path) -> Result<()> {
    let reports = album_check(root, index_path, 2)?;
    for (n, r) in reports.iter().enumerate().map(|(i, r)| (i + 1, r)) {
        println!(
            "ALBUMCHECK pass={n} scanned={} indexed={} exported={} failed={}",
            r.scanned,
            r.indexed,
            r.written.len(),
            r.failed.len()
        );
        for w in &r.written {
            println!("ALBUMCHECK pass={n} wrote {}", w.display());
        }
    }
    match album_check_failure(&reports) {
        None => {
            println!(
                "ALBUMCHECK ok: {} photos, unchanged across {} scans",
                reports[0].scanned,
                reports.len()
            );
            Ok(())
        }
        Some(why) => bail!("ALBUMCHECK failed: {why}"),
    }
}

/// Index rows under `root` whose file still exists, captioned by file name.
fn entries_from_index(root: &Path, paths: &[String]) -> Vec<Entry> {
    paths
        .iter()
        .map(PathBuf::from)
        .filter(|p| p.starts_with(root) && p.is_file())
        .map(|path| {
            let caption = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            Entry { path, caption }
        })
        .collect()
}

/// The user cache directory. The library's index and one thumbnail cache per
/// opened folder go here. Both are rebuildable, so a name collision or a lost
/// file only costs a rescan. The album book and the set of roots do not live
/// here: they are in the settings directory (`fotella_core::default_path()`),
/// and a launch without `--index` moves any copy it finds here once. On
/// Windows the cache is `%LOCALAPPDATA%\fotella`, because a desktop session
/// there has no `HOME`.
fn cache_dir() -> Result<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            if cfg!(windows) {
                std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
            } else {
                None
            }
        })
        .or_else(|| {
            std::env::var_os("HOME").map(|h| {
                let h = PathBuf::from(h);
                if cfg!(target_os = "macos") {
                    h.join("Library/Caches")
                } else {
                    h.join(".cache")
                }
            })
        })
        .context("no LOCALAPPDATA, HOME or XDG_CACHE_HOME to place the cache in; pass --index and --thumbs")?;
    let dir = cache.join("fotella");
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

/// Move the album book and the roots file from beside the index (the cache
/// directory) to `settings_dir`, once. The caller holds the instance lock.
/// The returned lines are library notices: one for each pair of files that
/// differed, and one for each file that could not move. A failed move leaves
/// the old file where it is, and the next launch tries again.
fn relocate_state_files(index_path: &Path, settings_dir: &Path) -> Vec<String> {
    let mut seam = |_: fotella_core::MigrationStep| Ok(());
    relocate_state_files_with(index_path, settings_dir, &mut seam)
}

fn relocate_state_files_with(
    index_path: &Path,
    settings_dir: &Path,
    seam: &mut dyn FnMut(fotella_core::MigrationStep) -> std::io::Result<()>,
) -> Vec<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut notices = Vec::new();
    for name in [library::ALBUM_BOOK_NAME, fotella_catalog::LIBRARY_FILE_NAME] {
        let old = index_path.with_file_name(name);
        let new = settings_dir.join(name);
        if old == new {
            continue;
        }
        match fotella_core::migrate_state_file(&old, &new, now, seam) {
            Ok(fotella_core::Migration::NothingToMove) => {}
            Ok(fotella_core::Migration::Moved | fotella_core::Migration::AlreadyThere) => {
                println!("state moved: {} -> {}", old.display(), new.display());
                if name == library::ALBUM_BOOK_NAME {
                    // The lock file holds no data and moves with the book as a
                    // pair: the first locked write makes a new one at the new
                    // path. No peer holds the old one, because we hold the
                    // instance lock.
                    let _ = std::fs::remove_file(old.with_file_name(format!("{name}.lock")));
                }
            }
            Ok(fotella_core::Migration::Diverged { cache_copy }) => {
                if name == library::ALBUM_BOOK_NAME {
                    let _ = std::fs::remove_file(old.with_file_name(format!("{name}.lock")));
                }
                notices.push(format!(
                    "Two copies of {name} differed. Fotella kept {} and set the older cache copy \
                     aside as {}.",
                    new.display(),
                    cache_copy.display()
                ));
            }
            Err(error) => {
                eprintln!(
                    "state move: cannot move {} to {}: {error}",
                    old.display(),
                    new.display()
                );
            }
        }
    }
    notices
}

/// Carry button-label and caption choices saved before the settings were
/// unified into `prefs`. They lived in `presentation.ini` in the cache
/// directory, and before the rename in the `grainfold` one beside it. A
/// failure is reported and the app opens with what it has.
fn migrate_presentation(prefs: &Path) {
    let Ok(cache) = cache_dir() else { return };
    migrate_presentation_from(&cache, prefs);
}

/// [`migrate_presentation`] against a given cache directory, so a test can
/// point it at a temporary one instead of the user's.
fn migrate_presentation_from(cache: &Path, prefs: &Path) {
    let legacy = [cache.join(LEGACY_PREFS_FILE)].into_iter().chain(
        cache
            .parent()
            .map(|c| c.join("grainfold").join(LEGACY_PREFS_FILE)),
    );
    for ini in legacy {
        match fotella_ui::prefs::Presentation::migrate_legacy(&ini, prefs) {
            Ok(Some(_)) => {
                println!(
                    "presentation preferences: {} -> {}",
                    ini.display(),
                    prefs.display()
                );
                return;
            }
            Ok(None) => {}
            Err(e) => eprintln!(
                "presentation preferences: cannot migrate {}: {e}",
                ini.display()
            ),
        }
    }
}

/// FNV-1a, so the index file name for a folder is stable across builds.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gf-app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d.canonicalize().unwrap()
    }

    fn write_png(path: &Path, w: u32, h: u32) {
        image::RgbaImage::from_pixel(w, h, image::Rgba([200, 100, 50, 255]))
            .save(path)
            .unwrap();
    }

    #[test]
    fn scan_index_and_list_round_trip() {
        let root = tempdir("roundtrip");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join("#cache")).unwrap();
        write_png(&root.join("a.png"), 4, 4);
        write_png(&root.join("sub/b.png"), 4, 4);
        write_png(&root.join("#cache/old.png"), 4, 4);
        std::fs::write(root.join("notes.txt"), "x").unwrap();
        let index = root.join("index.sqlite");

        let first = scan_and_index(&root, &index).unwrap();
        let names: Vec<_> = first.iter().map(|e| e.caption.as_str()).collect();
        assert_eq!(
            names,
            ["a.png", "b.png"],
            "index.sqlite and excluded dirs are not photos"
        );

        // A rescan does not duplicate, and a deleted file drops out of the list
        // and, because the library's complete pass prunes, out of the index
        // (contract section 17.4).
        std::fs::remove_file(root.join("a.png")).unwrap();
        let second = scan_and_index(&root, &index).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(CatalogIndex::open(&index).unwrap().count().unwrap(), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Every file under `dir`, at any depth, sorted by path. `read_dir` order
    /// differs between file systems, so callers get a stable order.
    fn files(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                out.extend(files(&p))
            } else {
                out.push(p)
            }
        }
        out.sort();
        out
    }

    /// The acceptance test for exports landing in the album's scanned folder.
    /// Set `FOTELLA_CAMERA_JPEG` to a real camera JPEG to run it on that;
    /// otherwise it runs on the synthetic EXIF and XMP fixture.
    #[test]
    fn two_album_exports_add_no_photos_and_never_export_an_export() {
        use fotella_export::{EXPORT_DIR_NAME, EXPORT_MARKER_NAME};
        let root = tempdir("album-twice");
        let beach = match std::env::var_os("FOTELLA_CAMERA_JPEG") {
            Some(src) => {
                println!("camera JPEG: {}", PathBuf::from(&src).display());
                std::fs::copy(&src, root.join("beach.jpg")).unwrap();
                root.join("beach.jpg")
            }
            None => {
                println!(
                    "camera JPEG: none, FOTELLA_CAMERA_JPEG unset; using the synthetic fixture"
                );
                fixtures::write_photo(&root, "beach.jpg").unwrap()
            }
        };
        // A nested album gets its own export directory, pruned the same way.
        std::fs::create_dir_all(root.join("sub")).unwrap();
        fixtures::write_photo(&root.join("sub"), "b.png").unwrap();
        // In a directory of its own: the set of roots lives beside the database.
        let index_dir = tempdir("album-twice-index");
        let index = index_dir.join("index.sqlite");

        let reports = album_check(&root, &index, 2).unwrap();
        for (n, r) in reports.iter().enumerate() {
            println!(
                "pass {} scanned={} indexed={} wrote={:?}",
                n + 1,
                r.scanned,
                r.indexed,
                r.written
            );
        }
        assert_eq!(album_check_failure(&reports), None);

        // Rescanned three times, counted three times, the same two photos.
        let counts: Vec<_> = reports.iter().map(|r| (r.scanned, r.indexed)).collect();
        assert_eq!(counts, [(2, 2); 3], "an export was indexed as a photo");
        let originals = vec![beach.clone(), root.join("sub/b.png")];
        for r in &reports {
            let mut photos = r.photos.clone();
            photos.sort();
            assert_eq!(photos, originals, "the export saw only the originals");
        }

        // Pass 1 writes the plain name, pass 2 numbers past it, both in the
        // marked export directory inside each photo's own folder.
        let exports = root.join(EXPORT_DIR_NAME);
        let mut written: Vec<_> = reports.iter().flat_map(|r| r.written.clone()).collect();
        written.sort();
        assert_eq!(
            written,
            [
                exports.join("beach-fotella-2.jpg"),
                exports.join("beach-fotella.jpg"),
                root.join("sub")
                    .join(EXPORT_DIR_NAME)
                    .join("b-fotella-2.png"),
                root.join("sub").join(EXPORT_DIR_NAME).join("b-fotella.png"),
            ]
        );
        assert!(exports.join(EXPORT_MARKER_NAME).is_file());

        // On disk: two originals, four exports, two export markers and the root
        // marker (contract section 8). Nothing else beside the originals,
        // nothing exported twice.
        // WI-08: the sidecar lock file persists by design; leave it out.
        let all: Vec<PathBuf> = files(&root)
            .into_iter()
            .filter(|f| {
                !f.file_name()
                    .is_some_and(|n| n == ".fotella.ini.lock" || n == "fotella-albums.ini.lock")
            })
            .collect();
        assert!(
            all.iter()
                .all(|f| !f.to_string_lossy().contains("-fotella-fotella")),
            "{all:?}"
        );
        let marker = root.join(fotella_catalog::ROOT_MARKER_NAME);
        let beside: Vec<_> = all.iter().filter(|f| f.parent() == Some(&root)).collect();
        assert_eq!(
            beside,
            [&marker, &beach],
            "only the root marker was written beside the original"
        );
        assert_eq!(all.len(), 2 + 4 + 2 + 1, "{all:?}");
        std::fs::remove_dir_all(&root).unwrap();
        std::fs::remove_dir_all(&index_dir).unwrap();
    }

    #[test]
    fn library_groups_folders_newest_first() {
        let root = tempdir("library");
        for d in ["old", "new"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        // In path order the root's photos sit either side of the folders'.
        for f in ["a.png", "new/c.png", "new/d.png", "old/e.png", "z.png"] {
            write_png(&root.join(f), 2, 2);
        }
        let at = |secs| std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        for (f, t) in [
            ("a.png", 2_000),
            ("z.png", 1_000),
            ("new/c.png", 3_000),
            ("new/d.png", 5_000),
            ("old/e.png", 500),
        ] {
            std::fs::File::options()
                .write(true)
                .open(root.join(f))
                .unwrap()
                .set_modified(at(t))
                .unwrap();
        }
        let index = root.join("index.sqlite");
        let (entries, folders) = library(&root, scan_and_index(&root, &index).unwrap());
        let names: Vec<_> = entries.iter().map(|e| e.caption.as_str()).collect();
        assert_eq!(names, ["c.png", "d.png", "a.png", "z.png", "e.png"]);
        let got: Vec<_> = folders
            .iter()
            .map(|f| (f.name.as_str(), f.range.clone(), f.date))
            .collect();
        let root_name = root.file_name().unwrap().to_str().unwrap();
        assert_eq!(
            got,
            [
                ("new", 0..2, Some(at(5_000))),
                (root_name, 2..4, Some(at(2_000))),
                ("old", 4..5, Some(at(500)))
            ]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn photos_within_a_folder_follow_the_capture_order() {
        let root = tempdir("capture-order");
        // File name order is a, b, c, d; capture order is c, a, b, then d,
        // which is dated by mtime but sorts by its (latest) date.
        for (f, taken) in [
            ("a.jpg", &b"2020:01:01 00:00:00"[..]),
            ("b.jpg", b"2021:01:01 00:00:00"),
            ("c.jpg", b"2019:01:01 00:00:00"),
        ] {
            crate::fixtures::write_photo_taken(&root, f, taken).unwrap();
        }
        write_png(&root.join("d.png"), 2, 2);
        let index = root.join("index.sqlite");
        let scanned = scan_and_index(&root, &index).unwrap();
        let store = metadata::SidecarMetadata::new(CatalogIndex::open(&index).unwrap(), None);
        let paths: Vec<PathBuf> = scanned.iter().map(|e| e.path.clone()).collect();
        assert_eq!(store.project_all(&paths).unwrap().projected, 4);
        let order = store.capture_order().unwrap();
        let (entries, folders) = library_ordered(&root, scanned, &order);
        let names: Vec<_> = entries.iter().map(|e| e.caption.as_str()).collect();
        assert_eq!(names, ["c.jpg", "a.jpg", "b.jpg", "d.png"]);
        assert_eq!(folders.len(), 1);
        // With no order the folder falls back to file name order.
        let (entries, _) = library_ordered(&root, scan_and_index(&root, &index).unwrap(), &[]);
        let names: Vec<_> = entries.iter().map(|e| e.caption.as_str()).collect();
        assert_eq!(names, ["a.jpg", "b.jpg", "c.jpg", "d.png"]);
        // Close the index first: Windows refuses to delete an open file.
        drop(store);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_bad_settings_file_is_reported_and_a_missing_one_is_not() {
        let dir = tempdir("settings");
        let path = dir.join("performance.json");
        let (s, e) = read_settings(&path);
        assert_eq!(
            (s, e),
            (fotella_core::PerformanceSettings::default(), None),
            "first run"
        );

        std::fs::write(&path, b"{ not json").unwrap();
        let (s, e) = read_settings(&path);
        assert_eq!(
            s,
            fotella_core::PerformanceSettings::default(),
            "the app still runs on the defaults"
        );
        assert!(e.as_deref().is_some_and(|e| e.contains("JSON")), "{e:?}");

        let mine = fotella_core::PerformanceSettings {
            backend: fotella_core::ComputeBackend::Gpu,
            memory_budget_mb: 16,
            worker_threads: 2,
        };
        mine.save(&path).unwrap();
        assert_eq!(read_settings(&path), (mine, None));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Presentation preferences saved before the rename sit in the pre-rename
    /// cache directory beside the current one. They must still be found and
    /// carried into the settings file, and the old file set aside.
    #[test]
    fn pre_rename_presentation_preferences_are_found_and_migrated() {
        let dir = tempdir("pre-rename-prefs");
        // Only the pre-rename file exists, so nothing else can satisfy the
        // migration: the current cache directory holds no preferences.
        let cache = dir.join("fotella");
        std::fs::create_dir_all(&cache).unwrap();
        let old = dir.join("grainfold").join(LEGACY_PREFS_FILE);
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "button_labels=on\nfilename_captions=on\n").unwrap();
        let prefs = dir.join("settings.json");

        migrate_presentation_from(&cache, &prefs);

        assert!(
            fotella_core::Settings::has_presentation(&prefs),
            "the pre-rename preferences are carried into the settings file"
        );
        let p = fotella_ui::prefs::Presentation::load(&prefs);
        assert!(
            p.labels && p.caption_mode == fotella_core::CaptionMode::Filename,
            "the saved choices survive: {p:?}"
        );
        assert!(!old.exists(), "the pre-rename file is set aside");
        assert!(
            old.with_extension("ini.migrated").is_file(),
            "and kept beside it as migrated"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn update_helper_is_dispatched_before_anything_else() {
        let args = |s: &[&str]| s.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        assert_eq!(
            helper_dispatch(&args(&["--version"])),
            HelperDispatch::NotHelper
        );
        assert_eq!(helper_dispatch(&args(&[])), HelperDispatch::NotHelper);
        assert_eq!(
            helper_dispatch(&args(&["--update-helper", "--wait-pid", "7"])),
            HelperDispatch::Malformed
        );
        let full = args(&[
            "--update-helper",
            "--wait-pid",
            "7",
            "--installer",
            "a.msi",
            "--minisig",
            "a.msi.minisig",
            "--relaunch",
            "fotella.exe",
        ]);
        match helper_dispatch(&full) {
            HelperDispatch::Run(h) => {
                assert_eq!(h.wait_pid, 7);
                assert_eq!(h.installer, PathBuf::from("a.msi"));
                assert_eq!(h.relaunch, PathBuf::from("fotella.exe"));
            }
            other => panic!("expected Run, got {other:?}"),
        }
        #[cfg(not(windows))]
        if let HelperDispatch::Run(h) = helper_dispatch(&full) {
            assert_eq!(run_update_helper(&h), 2, "off Windows the helper refuses");
        }
    }

    #[test]
    fn index_path_is_stable_per_folder() {
        assert_eq!(fnv1a(b"/photos"), fnv1a(b"/photos"));
        assert_ne!(fnv1a(b"/photos"), fnv1a(b"/photos2"));
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
    }
}
