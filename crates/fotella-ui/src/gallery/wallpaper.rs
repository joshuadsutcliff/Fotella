//! Create > Set as Desktop: render the photo with its edits to a stable file
//! under the app's data folder, hand that file to the system as the desktop
//! picture, then delete the previous one.
//!
//! macOS and Linux (GNOME) only; Windows says why it is off.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use iced::Task;

use super::desk::{Desk, NO_WALLPAPER_REASON};
use super::{file_name, Gallery, Message};
use crate::edit::{prepare_desktop_in, EditStore};

/// The prefix of the rendered desktop pictures in the desktop folder.
const PREFIX: &str = "fotella-desktop-";

/// Render `photo` into `dir`, set it as the desktop picture, and only then
/// remove every earlier `fotella-desktop-*.jpg` there, so the system never
/// points at a file that is gone. A failure removes the new picture and keeps
/// the old one.
pub(super) fn desktop_job(
    store: &dyn EditStore,
    desk: &dyn Desk,
    photo: &Path,
    dir: &Path,
) -> Result<PathBuf, String> {
    let file = prepare_desktop_in(store, dir, photo)?;
    if let Err(e) = desk.set_wallpaper(&file) {
        let _ = std::fs::remove_file(&file);
        return Err(e);
    }
    if let Ok(read) = std::fs::read_dir(dir) {
        for entry in read.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if path != file && name.starts_with(PREFIX) && name.ends_with(".jpg") {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    Ok(file)
}

impl Gallery {
    /// The folder the desktop picture lives in: beside the settings file when
    /// there is one, else the machine's state directory, else the system temp
    /// directory.
    fn desktop_dir(&self) -> PathBuf {
        let base = self
            .config
            .prefs_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| fotella_core::state_dir(None))
            .unwrap_or_else(std::env::temp_dir);
        base.join("desktop")
    }

    /// The photo Set as Desktop uses: the open photo, else the one selected.
    fn desktop_photo(&self) -> Option<usize> {
        if self.lightbox.is_none() && self.selected_set().len() >= 2 {
            return None;
        }
        self.current().filter(|&i| !self.trashed[i])
    }

    /// Whether the Create menu entry is offered, and why not.
    pub(super) fn desktop_offer(&self) -> (Option<Message>, &'static str) {
        if !self.desk.can_set_wallpaper() {
            return (None, NO_WALLPAPER_REASON);
        }
        match self.desktop_photo() {
            Some(i) => (Some(Message::SetDesktop(i)), ""),
            None => (None, "Select one photo first"),
        }
    }

    /// Run [`desktop_job`] on one worker thread.
    pub(super) fn desktop_start(&mut self, item: usize) -> Task<Message> {
        if !self.desk.can_set_wallpaper() {
            self.say(NO_WALLPAPER_REASON.into());
            return Task::none();
        }
        self.menu = None;
        let photo = self.config.entries[item].path.clone();
        self.say(format!("Setting {} as the desktop", file_name(&photo)));
        let dir = self.desktop_dir();
        let edits = self.config.edits.clone();
        let desk: Arc<dyn Desk> = self.desk.clone();
        let (tx, rx) = iced::futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(desktop_job(edits.as_ref(), desk.as_ref(), &photo, &dir));
        });
        Task::perform(rx, |r| {
            Message::SetDesktopDone(r.unwrap_or_else(|_| Err("desktop thread died".into())))
        })
    }

    pub(super) fn desktop_done(&mut self, result: Result<PathBuf, String>) {
        let line = match result {
            Ok(file) => format!("Desktop set to {}", file_name(&file)),
            Err(e) => format!("Could not set the desktop: {e}"),
        };
        self.say(line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{ExportRequest, ExportedFile};
    use crate::gallery::desk::tests::{scratch, FakeDesk};
    use fotella_edit::EditStack;

    /// A store whose export writes `render of <photo name>` as the file, so a
    /// test can tell which photo was rendered.
    struct Render;

    impl EditStore for Render {
        fn load(&self, _: &Path) -> Result<EditStack, String> {
            Ok(EditStack::new())
        }
        fn save(&self, _: &Path, _: &EditStack) -> Result<(), String> {
            Ok(())
        }
        fn export(
            &self,
            _: &Path,
            _: &EditStack,
            _: crate::edit::MetadataChoice,
        ) -> Result<PathBuf, String> {
            Err("not used".into())
        }
        fn export_to_folder(
            &self,
            photo: &Path,
            _: Option<&EditStack>,
            _: crate::edit::MetadataChoice,
            request: &ExportRequest,
        ) -> Result<ExportedFile, String> {
            let folder = request.location.join(&request.options.folder_name);
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            let path = folder.join(format!("{}-001.jpg", request.options.folder_name));
            std::fs::write(&path, format!("render of {}", file_name(photo)))
                .map_err(|e| e.to_string())?;
            Ok(ExportedFile::confirmed(path))
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut n: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        n.sort();
        n
    }

    /// E16: the job renders to `fotella-desktop-<ts>.jpg`, gives that exact
    /// path to the desk, and removes the previous desktop file only after the
    /// desk accepted the new one. Unrelated files stay. A refusing desk
    /// leaves the previous picture and no new one.
    #[test]
    fn the_desktop_job_renders_hands_over_the_path_and_replaces_the_previous_file() {
        let dir = scratch("wallpaper-job").join("desktop");
        let desk = FakeDesk::default();
        let a = desktop_job(&Render, &desk, Path::new("/photos/a.jpg"), &dir).unwrap();
        assert_eq!(a.parent(), Some(dir.as_path()));
        let name = file_name(&a);
        assert!(
            name.starts_with("fotella-desktop-") && name.ends_with(".jpg"),
            "{name}"
        );
        assert_eq!(std::fs::read(&a).unwrap(), b"render of a.jpg");
        assert_eq!(
            names(&dir),
            std::slice::from_ref(&name),
            "no work folder is left behind"
        );
        assert_eq!(
            std::mem::take(&mut *desk.calls.lock().unwrap()),
            vec![format!("wallpaper {}", a.display())],
            "the desk got the exact rendered path"
        );

        std::fs::write(dir.join("keep.jpg"), b"mine").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(3));
        let b = desktop_job(&Render, &desk, Path::new("/photos/b.jpg"), &dir).unwrap();
        assert_ne!(a, b);
        assert!(!a.exists(), "the previous desktop file is removed");
        assert_eq!(std::fs::read(&b).unwrap(), b"render of b.jpg");
        assert_eq!(
            std::mem::take(&mut *desk.calls.lock().unwrap()),
            vec![format!("wallpaper {}", b.display())]
        );
        assert_eq!(
            names(&dir),
            [file_name(&b), "keep.jpg".to_string()],
            "other files stay"
        );

        std::thread::sleep(std::time::Duration::from_millis(3));
        struct Refuse;
        impl Desk for Refuse {
            fn reveal(&self, _: &[PathBuf]) -> Result<(), String> {
                Ok(())
            }
            fn open(&self, _: &[PathBuf]) -> Result<(), String> {
                Ok(())
            }
            fn email(&self, _: &[PathBuf]) -> Result<super::super::desk::MailHandoff, String> {
                Err("n/a".into())
            }
            fn set_wallpaper(&self, _: &Path) -> Result<(), String> {
                Err("Automation permission was refused".into())
            }
            fn can_trash(&self) -> bool {
                false
            }
            fn trash(&self, _: &Path) -> Result<PathBuf, String> {
                Err("n/a".into())
            }
        }
        let err = desktop_job(&Render, &Refuse, Path::new("/photos/c.jpg"), &dir).unwrap_err();
        assert_eq!(err, "Automation permission was refused");
        assert_eq!(
            names(&dir),
            [file_name(&b), "keep.jpg".to_string()],
            "the old picture stays"
        );
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }
}
