//! `grainfold <folder>`: scan a folder in place, index it, show it.
//!
//! The walking skeleton. The folder is scanned through `grainfold-catalog`,
//! written to the rebuildable SQLite index, read back from the index, and
//! handed to the `grainfold-ui` gallery. Thumbnails come from the
//! `grainfold-thumb` packed cache. The index and the thumbnail cache live in
//! the user cache directory, never inside the photo folder. Edits are the
//! exception by design: they live in the folder's `.picasa.ini` (src/edits.rs).

mod edits;
#[cfg(test)]
mod fixtures;
mod thumbs;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use grainfold_catalog::{CatalogIndex, Scanner};
use grainfold_ui::edit::EditStep;
use grainfold_ui::gallery::{self, Entry};

use crate::edits::SidecarEdits;
use crate::thumbs::ThumbLoader;

const USAGE: &str = "usage: grainfold <folder> [--index <file.sqlite>] [--thumbs <dir>] [--workers <n>] [--smoke] \
     [--edit-script open=<n>,show,exposure=<stops>,undo,redo,export,metadata=keep|strip,mark=<n>,unmark=<n>,album]";
/// Must match the edge the gallery requests thumbnails at, or every request
/// bypasses the cache.
const THUMB_EDGE: u32 = gallery::THUMB_EDGE;

struct Args {
    folder: PathBuf,
    index: Option<PathBuf>,
    thumbs: Option<PathBuf>,
    workers: Option<usize>,
    smoke: bool,
    edit_script: Vec<EditStep>,
}

fn parse_args() -> Result<Args> {
    let mut folder = None;
    let mut index = None;
    let mut thumbs = None;
    let mut workers = None;
    let mut smoke = false;
    let mut edit_script = Vec::new();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--index" => index = Some(PathBuf::from(it.next().context(USAGE)?)),
            "--thumbs" => thumbs = Some(PathBuf::from(it.next().context(USAGE)?)),
            "--workers" => workers = Some(it.next().context(USAGE)?.parse().context("--workers")?),
            "--smoke" => smoke = true,
            "--edit-script" => {
                edit_script = EditStep::parse_script(&it.next().context(USAGE)?).map_err(anyhow::Error::msg)?
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            _ if a.starts_with("--") => bail!("unknown option {a}\n{USAGE}"),
            _ if folder.is_none() => folder = Some(PathBuf::from(a)),
            _ => bail!("{USAGE}"),
        }
    }
    Ok(Args { folder: folder.context(USAGE)?, index, thumbs, workers, smoke, edit_script })
}

fn main() -> Result<()> {
    let args = parse_args()?;
    let root = args
        .folder
        .canonicalize()
        .with_context(|| format!("cannot open {}", args.folder.display()))?;
    if !root.is_dir() {
        bail!("{} is not a folder", root.display());
    }
    let tag = format!("{:016x}", fnv1a(root.to_string_lossy().as_bytes()));
    let index_path = match args.index {
        Some(p) => p,
        None => cache_dir()?.join(format!("index-{tag}.sqlite")),
    };
    let thumbs_dir = match args.thumbs {
        Some(p) => p,
        None => cache_dir()?.join(format!("thumbs-{tag}")),
    };

    let entries = scan_and_index(&root, &index_path)?;
    let workers = args.workers.unwrap_or_else(default_workers);
    println!("decode workers: {workers}");

    let t = Instant::now();
    let loader = Arc::new(
        ThumbLoader::open(&thumbs_dir, THUMB_EDGE)
            .with_context(|| format!("cannot open thumbnail cache {}", thumbs_dir.display()))?,
    );
    println!(
        "thumbnail cache {} opened in {:.1} ms",
        thumbs_dir.display(),
        t.elapsed().as_secs_f64() * 1e3
    );

    gallery::run(gallery::Config {
        title: format!("grainfold: {} ({} photos)", root.display(), entries.len()),
        entries,
        loader: loader.clone(),
        edits: Arc::new(SidecarEdits),
        workers,
        smoke: args.smoke,
        edit_script: args.edit_script,
    })?;

    let s = loader.finish().context("cannot flush thumbnail cache")?;
    println!(
        "thumbnail cache: {} hits, {} misses, {} generated, {} failed, {} entries",
        s.hits, s.misses, s.generated, s.failed, s.entries
    );
    Ok(())
}

/// Scan `root`, upsert into the index at `index_path`, and list the photos
/// back out of the index, skipping rows whose file has since disappeared.
fn scan_and_index(root: &Path, index_path: &Path) -> Result<Vec<Entry>> {
    let t = Instant::now();
    let photos = Scanner::with_defaults().scan(root)?;
    let scan_ms = t.elapsed().as_secs_f64() * 1e3;

    let t = Instant::now();
    let mut index = CatalogIndex::open(index_path)
        .with_context(|| format!("cannot open index {}", index_path.display()))?;
    index.upsert_all(&photos)?;
    let paths = index.all_paths()?;
    let index_ms = t.elapsed().as_secs_f64() * 1e3;

    let entries = entries_from_index(root, &paths);
    println!(
        "scanned {} photos in {scan_ms:.1} ms; index {} rows, {} shown, written and read in {index_ms:.1} ms ({})",
        photos.len(),
        paths.len(),
        entries.len(),
        index_path.display()
    );
    Ok(entries)
}

/// Index rows under `root` whose file still exists, captioned by file name.
fn entries_from_index(root: &Path, paths: &[String]) -> Vec<Entry> {
    paths
        .iter()
        .map(PathBuf::from)
        .filter(|p| p.starts_with(root) && p.is_file())
        .map(|path| {
            let caption = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            Entry { path, caption }
        })
        .collect()
}

/// The user cache directory. One index and one thumbnail cache per library
/// root go here; both are rebuildable, so a name collision or a lost file only
/// costs a rescan.
fn cache_dir() -> Result<PathBuf> {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| {
                let h = PathBuf::from(h);
                if cfg!(target_os = "macos") { h.join("Library/Caches") } else { h.join(".cache") }
            })
        })
        .context("no HOME or XDG_CACHE_HOME to place the cache in; pass --index and --thumbs")?;
    let dir = cache.join("grainfold");
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    Ok(dir)
}

/// FNV-1a, so the index file name for a folder is stable across builds.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// Leave one core for the UI and the GPU driver.
fn default_workers() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get().saturating_sub(1).max(1))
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
        image::RgbaImage::from_pixel(w, h, image::Rgba([200, 100, 50, 255])).save(path).unwrap();
    }

    #[test]
    fn scan_index_and_list_round_trip() {
        let root = tempdir("roundtrip");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::create_dir_all(root.join(".picasaoriginals")).unwrap();
        write_png(&root.join("a.png"), 4, 4);
        write_png(&root.join("sub/b.png"), 4, 4);
        write_png(&root.join(".picasaoriginals/old.png"), 4, 4);
        std::fs::write(root.join("notes.txt"), "x").unwrap();
        let index = root.join("index.sqlite");

        let first = scan_and_index(&root, &index).unwrap();
        let names: Vec<_> = first.iter().map(|e| e.caption.as_str()).collect();
        assert_eq!(names, ["a.png", "b.png"], "index.sqlite and excluded dirs are not photos");

        // A rescan does not duplicate, and a deleted file drops out of the list
        // even though the catalog index keeps its stale row.
        std::fs::remove_file(root.join("a.png")).unwrap();
        let second = scan_and_index(&root, &index).unwrap();
        assert_eq!(second.len(), 1);
        assert_eq!(CatalogIndex::open(&index).unwrap().count().unwrap(), 2);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn index_path_is_stable_per_folder() {
        assert_eq!(fnv1a(b"/photos"), fnv1a(b"/photos"));
        assert_ne!(fnv1a(b"/photos"), fnv1a(b"/photos2"));
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
    }
}
