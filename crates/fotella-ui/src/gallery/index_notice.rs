//! The library index notice: a persistent banner above the window when the
//! index was rebuilt or could not be, and the Rebuild or Quit choice when the
//! index was written by a newer Fotella. The application decides which one
//! applies and puts it in [`super::LibrarySnapshot::index_notice`]; this file
//! only draws it.

use std::path::PathBuf;

use iced::widget::{button, column, container, opaque, row, stack, text, Column};
use iced::{Element, Length};

use super::{Gallery, Message};
use crate::theme;

/// What the window says about the library index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexNotice {
    /// The index was damaged and rebuilt; the old file is kept at `kept`.
    Rebuilt { kept: PathBuf },
    /// The index was written by a newer Fotella. The library is parked until
    /// the user chooses Rebuild or Quit.
    NewerSchema,
    /// The index could not be opened or rebuilt; the library is empty.
    Failed { reason: String },
}

impl IndexNotice {
    /// The notice's sentence, as the window shows it.
    pub fn message(&self) -> String {
        match self {
            IndexNotice::Rebuilt { kept } => format!(
                "The library index was damaged and has been rebuilt; the old file is kept at {}",
                kept.display()
            ),
            IndexNotice::NewerSchema => "This library was written by a newer Fotella. Rebuild \
                 with this version (the newer file is kept) or quit."
                .to_owned(),
            IndexNotice::Failed { reason } => {
                format!("The library index could not be opened or rebuilt, so the library is empty: {reason}")
            }
        }
    }
}

impl Gallery {
    /// [`Gallery::view`] with the library's index notice, if any, over it.
    pub(super) fn view_with_index_notice(&self) -> Element<'_, Message> {
        let snapshot = self.library_snapshot.as_ref();
        let notice = snapshot.and_then(|s| s.index_notice.clone());
        // The loader's persistent notices (WI-34, RAW support unavailable)
        // come first, then the library's own startup lines.
        let mut startup: Vec<String> = self.config.loader.notices();
        startup.extend(
            self.decoder_notices
                .iter()
                .map(|&k| super::decoder_notice::message(k).to_owned()),
        );
        startup.extend(
            snapshot
                .map(|s| s.startup_notices.clone())
                .unwrap_or_default(),
        );
        let Some(notice) = notice else {
            if startup.is_empty() {
                return self.view();
            }
            return self.view_with_banners(startup);
        };
        let m = self.m();
        let line = text(notice.message()).size(m.text.body);
        match notice {
            IndexNotice::NewerSchema => {
                let choice = container(
                    column![
                        line,
                        row![
                            button(text("Rebuild").size(m.text.body))
                                .style(theme::raised)
                                .padding([m.pad * 0.5, m.pad * 2.0])
                                .on_press(Message::LibraryRebuildIndex),
                            button(text("Quit").size(m.text.body))
                                .style(theme::raised)
                                .padding([m.pad * 0.5, m.pad * 2.0])
                                .on_press(Message::Exit),
                        ]
                        .spacing(m.pad * 2.0),
                    ]
                    .spacing(m.pad * 2.0),
                )
                .padding(m.gutter * 2.0)
                .style(theme::popup);
                let scrim = container(choice)
                    .center(Length::Fill)
                    .style(|_| container::Style::default().background(theme::tokens().scrim));
                let base = if startup.is_empty() {
                    self.view()
                } else {
                    self.view_with_banners(startup)
                };
                stack![base, opaque(scrim)]
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            }
            other => {
                let mut lines = vec![other.message()];
                lines.extend(startup);
                self.view_with_banners(lines)
            }
        }
    }

    /// [`Gallery::view`] under one persistent banner per line.
    fn view_with_banners(&self, lines: Vec<String>) -> Element<'_, Message> {
        let m = self.m();
        let mut col = Column::new();
        for line in lines {
            col = col.push(
                container(text(line).size(m.text.body))
                    .width(Length::Fill)
                    .padding(m.pad)
                    .style(theme::popup),
            );
        }
        col.push(self.view()).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_sentences_name_the_kept_file_and_the_choice() {
        let kept = PathBuf::from("/tmp/library.sqlite.quarantine-7");
        let rebuilt = IndexNotice::Rebuilt { kept: kept.clone() }.message();
        assert_eq!(
            rebuilt,
            format!(
                "The library index was damaged and has been rebuilt; the old file is kept at {}",
                kept.display()
            )
        );
        assert_eq!(
            IndexNotice::NewerSchema.message(),
            "This library was written by a newer Fotella. Rebuild with this version (the newer \
             file is kept) or quit."
        );
        assert!(IndexNotice::Failed {
            reason: "disk full".into()
        }
        .message()
        .ends_with("disk full"));
    }
}
