//! File > E-mail: shrink the target photos into a fresh temp folder and open
//! the system mail client with them attached.
//!
//! Native mail client only. Google Mail is a cloud service and is deferred.

use std::path::PathBuf;
use std::sync::Arc;

use iced::Task;

use super::desk::{Desk, MailHandoff};
use super::{photos, Gallery, Message};
use crate::edit::EditStore;

/// JPEG quality of the mailed copies: Fotella's fixed export quality.
const EMAIL_QUALITY: u8 = fotella_export::JPEG_QUALITY_AUTOMATIC;

/// Prepare resized copies of `photos` and hand them to the mail client.
/// Returns how many files were attached and what the desk did. The mail
/// client open is the last step; nothing is attached on a render failure.
pub(super) fn email_job(
    store: &dyn EditStore,
    desk: &dyn Desk,
    photos: &[PathBuf],
    long_edge: Option<u32>,
) -> Result<(usize, Option<u32>, MailHandoff), String> {
    let files = store.prepare_email(photos, long_edge, EMAIL_QUALITY)?;
    let handoff = desk.email(&files)?;
    Ok((files.len(), long_edge, handoff))
}

impl Gallery {
    /// Run [`email_job`] on one worker thread.
    pub(super) fn email_start(&mut self, items: &[usize]) -> Task<Message> {
        if items.is_empty() {
            return Task::none();
        }
        let paths = self.paths_of(items);
        let long_edge = self.email_prefs.long_edge();
        self.say(format!("Preparing {} for e-mail", photos(paths.len())));
        let edits = self.config.edits.clone();
        let desk: Arc<dyn Desk> = self.desk.clone();
        let (tx, rx) = iced::futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let _ = tx.send(email_job(edits.as_ref(), desk.as_ref(), &paths, long_edge));
        });
        Task::perform(rx, |r| {
            Message::EmailDone(r.unwrap_or_else(|_| Err("e-mail thread died".into())))
        })
    }

    /// The job finished: the status line gives the count and the size.
    pub(super) fn email_done(&mut self, result: Result<(usize, Option<u32>, MailHandoff), String>) {
        let line = match result {
            Ok((n, edge, handoff)) => {
                let size = edge.map_or("original size".to_owned(), |e| format!("{e} px long edge"));
                match handoff {
                    MailHandoff::Composed => {
                        format!("E-mail: {} attached at {size}", photos(n))
                    }
                    MailHandoff::FolderOpened => format!(
                        "E-mail: {} prepared at {size}; opened the folder, drag them into a message \
                         (attaching from here is not built for Windows)",
                        photos(n)
                    ),
                }
            }
            Err(e) => format!("Could not e-mail: {e}"),
        };
        self.say(line);
    }

    /// Keep the E-mail choices in memory and, except in a scripted or smoke
    /// run, in the settings file now rather than only at exit.
    pub(super) fn remember_email_choices(&mut self, prefs: fotella_core::EmailPrefs) {
        self.email_prefs = prefs.clone();
        if self.config.smoke || !self.config.edit_script.is_empty() {
            return;
        }
        if let Some(path) = &self.config.prefs_path {
            if let Err(e) = crate::prefs::save_email_prefs(path, &prefs) {
                eprintln!(
                    "e-mail: could not remember the choices in {}: {e}",
                    path.display()
                );
            }
        }
    }
}
