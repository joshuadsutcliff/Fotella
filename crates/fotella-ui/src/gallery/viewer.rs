//! The single-file viewer: one photo, chromeless, launched on a file instead
//! of a folder. It reads the photo's folder listing to step through its sibling
//! stills, and nothing else: no library, no index, no metadata store, no
//! sidecar write. Escape closes the window. Opened over a library, as a launch
//! on a photo does, Escape returns to that library instead.

use std::path::{Path, PathBuf};
use std::sync::mpsc;

use iced::keyboard::{key::Named, Key};
use iced::widget::{column, container, image, text};
use iced::{ContentFit, Element, Length, Task};

use super::{file_name, to_thumb, Gallery, Message, FULL_EDGE};
use crate::loader::{Decoded, SlideLoader};
use crate::photo_grid::Thumb;
use crate::theme;

/// The stills in `file`'s folder, by file name, and where `file` is among
/// them. `file` is always listed, whatever its extension. A file that does
/// not exist is refused with the reason.
pub(super) fn siblings(file: &Path) -> Result<(Vec<PathBuf>, usize), String> {
    if !file.is_file() {
        return Err(format!(
            "Cannot open {}: there is no such file",
            file.display()
        ));
    }
    let folder = file.parent().unwrap_or(Path::new("."));
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .map(|dir| {
            dir.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .and_then(|e| e.to_str())
                            .is_some_and(fotella_image::ext::is_photo_extension)
                })
                .collect()
        })
        .unwrap_or_default();
    if !files.iter().any(|p| p == file) {
        files.push(file.to_path_buf());
    }
    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    let at = files.iter().position(|p| p == file).unwrap_or(0);
    Ok((files, at))
}

/// The viewer's state: its files, the one showing, and its load.
pub(super) struct Viewer {
    pub(super) files: Vec<PathBuf>,
    pub(super) at: usize,
    /// The photo showing, or why it cannot be shown.
    pub(super) image: Option<Result<Thumb, String>>,
    /// The load running, by position.
    loading: Option<usize>,
    /// Set once Escape asked the window to close.
    pub(super) closing: bool,
    results: mpsc::Receiver<(usize, Result<Decoded, String>)>,
    sender: mpsc::Sender<(usize, Result<Decoded, String>)>,
    loader: SlideLoader,
}

impl Viewer {
    pub(super) fn open(file: &Path, loader: SlideLoader) -> Viewer {
        let (sender, results) = mpsc::channel();
        let (files, at, image) = match siblings(file) {
            Ok((files, at)) => (files, at, None),
            Err(why) => (vec![file.to_path_buf()], 0, Some(Err(why))),
        };
        let mut v = Viewer {
            files,
            at,
            image,
            loading: None,
            closing: false,
            results,
            sender,
            loader,
        };
        if v.image.is_none() {
            v.load();
        }
        v
    }

    fn load(&mut self) {
        let (pos, path) = (self.at, self.files[self.at].clone());
        let (loader, sender) = (self.loader.clone(), self.sender.clone());
        self.loading = Some(pos);
        std::thread::spawn(move || {
            let _ = sender.send((pos, loader.load(&path, FULL_EDGE)));
        });
    }

    /// Take in a finished load; one for a photo stepped away from is dropped.
    pub(super) fn pump(&mut self) {
        while let Ok((pos, result)) = self.results.try_recv() {
            if self.loading == Some(pos) {
                self.loading = None;
            }
            if pos == self.at {
                let name = file_name(&self.files[pos]);
                self.image = Some(
                    result
                        .map(to_thumb)
                        .map_err(|e| super::decoder_notice::shown_error(&format!("Cannot show {name}: {e}"))),
                );
            }
        }
        if self.loading.is_none() && self.image.is_none() {
            self.load();
        }
    }

    /// Move to the next (or previous) sibling. The ends do not wrap.
    pub(super) fn step(&mut self, forward: bool) {
        let to = if forward {
            (self.at + 1).min(self.files.len() - 1)
        } else {
            self.at.saturating_sub(1)
        };
        if to != self.at {
            self.at = to;
            self.image = None;
            self.pump();
        }
    }

    pub(super) fn loading(&self) -> bool {
        self.loading.is_some()
    }
}

impl Gallery {
    pub(super) fn viewer_key(&mut self, key: &Key, quit: bool) -> Task<Message> {
        let Some(v) = self.viewer.as_mut() else {
            return Task::none();
        };
        match key {
            // Over a library, Escape returns to it with the photo showing
            // selected; the viewer alone closes the window.
            Key::Named(Named::Escape) if self.config.library.is_some() => {
                let showing = v.files[v.at].clone();
                self.viewer = None;
                self.initial_photo = Some(showing);
                self.select_initial_photo()
            }
            Key::Named(Named::Escape) => {
                v.closing = true;
                iced::exit()
            }
            _ if quit => {
                v.closing = true;
                iced::exit()
            }
            Key::Named(Named::ArrowLeft) => {
                v.step(false);
                Task::none()
            }
            Key::Named(Named::ArrowRight) => {
                v.step(true);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    pub(super) fn viewer_view<'a>(&'a self, v: &'a Viewer) -> Element<'a, Message> {
        let ink = theme::tokens().stage_text;
        let body: Element<'a, Message> = match &v.image {
            Some(Ok(t)) => image(t.handle.clone())
                .width(Length::Fill)
                .height(Length::Fill)
                .content_fit(ContentFit::Contain)
                .into(),
            Some(Err(why)) => container(text(why.clone()).color(ink))
                .center(Length::Fill)
                .into(),
            None => container(text("Loading").color(ink))
                .center(Length::Fill)
                .into(),
        };
        container(column![body])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::fill(theme::tokens().stage))
            .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn siblings_list_the_folders_stills_by_name() {
        let dir = std::env::temp_dir().join(format!("fotella-viewer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["b.png", "a.jpg", "notes.txt", "c.PNG"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let (files, at) = siblings(&dir.join("b.png")).unwrap();
        let names: Vec<_> = files.iter().map(|p| file_name(p)).collect();
        assert_eq!(names, ["a.jpg", "b.png", "c.PNG"]);
        assert_eq!(at, 1);
        assert!(siblings(&dir.join("gone.png"))
            .unwrap_err()
            .contains("no such file"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
