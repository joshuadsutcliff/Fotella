//! Regression: the native pick dialogs are awaited, never block_on'd.
//! `block_on` inside iced's ThreadPool panics with `EnterError`, so Add
//! Folder, Add File, Picasa import and the root picker never opened.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use fotella_ui::gallery::{LibrarySnapshot, LibrarySurface, PickFuture, PickKind};
use iced::futures::executor::ThreadPool;

struct Stub;

impl LibrarySurface for Stub {
    fn pick_dialog(&self, kind: PickKind) -> Option<PickFuture> {
        Some(Box::pin(async move {
            // Yield once so the future really suspends on the executor.
            iced::futures::future::ready(()).await;
            (kind == PickKind::AddFolder).then(|| PathBuf::from("/picked"))
        }))
    }
    fn add_watched_folder(&self, folder: &Path) -> Result<(), String> {
        assert_eq!(folder, Path::new("/picked"));
        Ok(())
    }
    fn snapshot(&self) -> LibrarySnapshot {
        LibrarySnapshot::default()
    }
    fn start_scan(&self) -> Result<(), String> {
        Ok(())
    }
    fn reread(&self) {}
    fn pick_add_folder(&self) -> Result<(), String> {
        Ok(())
    }
    fn pick_add_file(&self) -> Result<(), String> {
        Ok(())
    }
    fn remove_root(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn pick_root(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn refresh_sources(&self) -> Result<(), String> {
        Ok(())
    }
    fn import_folder(&self, _: &Path, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn erase_shoot(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn a_pick_future_is_awaitable_inside_a_thread_pool() {
    let pool = ThreadPool::new().unwrap();
    let (tx, rx) = mpsc::channel();
    pool.spawn_ok(async move {
        let surface: Box<dyn LibrarySurface> = Box::new(Stub);
        let picked = surface.pick_dialog(PickKind::AddFolder).unwrap().await;
        let cancelled = surface.pick_dialog(PickKind::AddFile).unwrap().await;
        let applied = picked.as_deref().map(|p| surface.add_watched_folder(p));
        tx.send((picked, cancelled, applied)).unwrap();
    });
    let (picked, cancelled, applied) = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("the pool task panicked or hung");
    assert_eq!(picked, Some(PathBuf::from("/picked")));
    assert_eq!(cancelled, None);
    assert_eq!(applied, Some(Ok(())));
}

#[test]
fn library_ui_never_blocks_on_a_dialog() {
    let source = include_str!("../src/library_ui.rs");
    assert!(
        !source.contains("block_on("),
        "library_ui.rs must await dialogs; block_on panics inside an executor"
    );
}
