//! WI-18 acceptance, the app half: the trash undo journal lives in the state
//! directory, and under `--index` that is the index's directory, so a
//! scripted run never writes the real user's undo journal.

use std::path::Path;

use fotella_app::library_ui::LibraryController;
use fotella_ui::gallery::{LibrarySurface, TRASH_UNDO_JOURNAL};

/// Named under `desk` so the plan's gate filter selects it.
mod desk {
    use super::*;

    #[test]
    fn undo_journal_follows_index_override() {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("trash-journal-index-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let index = dir.join("library.sqlite");

        // The state directory `--index` gives is the index's directory.
        let state = fotella_core::state_dir(Some(&index)).unwrap();
        assert_eq!(state, dir);

        let controller = LibraryController::open(&index, dir.join("import-journal")).unwrap();
        // Before startup sets it, the state directory is the index's.
        assert_eq!(
            controller.trash_journal_path(),
            Some(dir.join(TRASH_UNDO_JOURNAL))
        );
        // Startup sets the directory the instance lock holds, which for
        // `--index` is the same directory.
        controller.set_state_dir(state.clone());
        assert_eq!(
            controller.trash_journal_path(),
            Some(state.join(TRASH_UNDO_JOURNAL))
        );
        controller.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
