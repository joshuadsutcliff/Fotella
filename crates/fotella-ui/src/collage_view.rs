//! The collage workspace, fed from the photo tray.
//!
//! The pure parts (the form, the request it builds, the input limit) are
//! plain data so a headless test drives them; [`collage_workspace`] draws
//! them. The job itself runs behind [`crate::print_view::OutputSurface`].

use std::path::{Path, PathBuf};

use iced::widget::{button, column, container, row, scrollable, space, text, text_input};
use iced::{Alignment, Element, Length};

use fotella_print::collage::CollageMode;
use fotella_print::layout::{
    Orientation, OutputProfile, PaperSize, MAX_COLLAGE_INPUTS, MAX_SLOTS_PER_PAGE,
};

use crate::metrics::Metrics;
use crate::print_view::{
    choice_row, sheet, CollageSpec, OutputContent, OutputRequest, OutputTarget, DPIS, PAPERS,
};
use crate::theme;

/// The gap between cells, in points. Also the page margin: `CollageSpec` has
/// no margin of its own.
pub const COLLAGE_SPACING_PT: f32 = 6.0;
/// The spacing choices, in points.
pub const SPACINGS: [f32; 4] = [0.0, 3.0, 6.0, 12.0];

/// The four collage modes, by token.
pub const MODES: [&str; 4] = ["grid", "mosaic", "frame_mosaic", "contact_sheet"];

/// Human-readable label for a collage mode token.
pub fn mode_label(token: &str) -> &'static str {
    match token {
        "grid" => "Grid",
        "mosaic" => "Mosaic",
        "frame_mosaic" => "Frame Mosaic",
        "contact_sheet" => "Contact Sheet",
        _ => "Grid",
    }
}

/// Where the export field starts: beside the first photo.
pub fn default_collage_path(first: Option<&Path>) -> String {
    first
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new(""))
        .join("fotella-collage.pdf")
        .display()
        .to_string()
}

/// The mode the form's token and seed name, for `n` photos. The grid and the
/// contact sheet size themselves to `n`; the token alone (the script grammar)
/// takes `CollageMode::parse`'s defaults.
pub fn mode_for(token: &str, seed: u64, n: usize) -> CollageMode {
    let n = n.max(1);
    let base = CollageMode::parse(token).unwrap_or(CollageMode::Grid { rows: 2, cols: 2 });
    match base {
        CollageMode::Grid { .. } => {
            let cols = (n as f64).sqrt().ceil().clamp(1.0, 6.0) as usize;
            let rows = n.div_ceil(cols).clamp(1, MAX_SLOTS_PER_PAGE / cols);
            CollageMode::Grid {
                rows: rows as u8,
                cols: cols as u8,
            }
        }
        CollageMode::Mosaic { .. } => CollageMode::Mosaic { seed },
        CollageMode::FrameMosaic { .. } => CollageMode::FrameMosaic {
            center_index: n / 2,
            seed,
        },
        CollageMode::ContactSheet { .. } => CollageMode::ContactSheet {
            cols: 4,
            show_captions: true,
        },
    }
}

/// The spec for a collage over `n` photos with the workspace's defaults for
/// everything the script grammar does not name.
pub fn collage_spec(mode: CollageMode, paper: PaperSize, dpi: u32, n: usize) -> CollageSpec {
    CollageSpec {
        mode,
        paper,
        orientation: Orientation::Portrait,
        dpi,
        spacing_pt: COLLAGE_SPACING_PT,
        background_rgba8: [255, 255, 255, 255],
        profile: OutputProfile::Srgb,
        input_count: n,
    }
}

/// One change to the collage form.
#[derive(Clone, Debug, PartialEq)]
pub enum CollageField {
    Mode(&'static str),
    Paper(PaperSize),
    Dpi(u32),
    Spacing(f32),
    /// Draw another arrangement: the next seed.
    Shuffle,
    Path(String),
}

/// What the collage workspace has chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct CollageForm {
    pub mode: &'static str,
    pub paper: PaperSize,
    pub dpi: u32,
    pub spacing_pt: f32,
    pub seed: u64,
    pub path: String,
}

impl CollageForm {
    pub fn new(first_source: Option<&Path>) -> CollageForm {
        CollageForm {
            mode: "grid",
            paper: PaperSize::Letter,
            dpi: 300,
            spacing_pt: COLLAGE_SPACING_PT,
            seed: 1,
            path: default_collage_path(first_source),
        }
    }

    pub fn set(&mut self, f: CollageField) {
        match f {
            CollageField::Mode(m) => self.mode = m,
            CollageField::Paper(p) => self.paper = p,
            CollageField::Dpi(d) => self.dpi = d,
            CollageField::Spacing(s) => self.spacing_pt = s,
            CollageField::Shuffle => self.seed = self.seed.wrapping_add(1),
            CollageField::Path(p) => self.path = p,
        }
    }

    pub fn spec(&self, n: usize) -> CollageSpec {
        CollageSpec {
            spacing_pt: self.spacing_pt,
            ..collage_spec(mode_for(self.mode, self.seed, n), self.paper, self.dpi, n)
        }
    }
}

/// The export request for `sources`, or the visible refusal.
pub fn collage_request(
    spec: CollageSpec,
    sources: &[PathBuf],
    out: &str,
) -> Result<OutputRequest, String> {
    if sources.is_empty() {
        return Err("The photo tray is empty".into());
    }
    if sources.len() > MAX_COLLAGE_INPUTS {
        return Err(over_limit(sources.len()));
    }
    let out = out.trim();
    if out.is_empty() {
        return Err("Type a file name to export the collage to".into());
    }
    Ok(OutputRequest {
        sources: sources.to_vec(),
        content: OutputContent::Collage(spec),
        target: OutputTarget::PdfFile { path: out.into() },
    })
}

/// The refusal for too many inputs.
pub fn over_limit(n: usize) -> String {
    format!(
        "{n} photos is more than a collage takes ({MAX_COLLAGE_INPUTS} at most). \
         Take some out of the photo tray."
    )
}

/// The open collage workspace.
#[derive(Clone, Debug)]
pub struct CollageDialog {
    /// The tray when the workspace opened, in order.
    pub sources: Vec<PathBuf>,
    pub form: CollageForm,
    pub notice: String,
    /// An enqueue is capturing its sources off the UI thread.
    pub enqueuing: bool,
}

impl CollageDialog {
    pub fn new(sources: Vec<PathBuf>) -> CollageDialog {
        let form = CollageForm::new(sources.first().map(PathBuf::as_path));
        let notice = if sources.len() > MAX_COLLAGE_INPUTS {
            over_limit(sources.len())
        } else {
            String::new()
        };
        CollageDialog {
            sources,
            form,
            notice,
            enqueuing: false,
        }
    }

    /// The export is live with 1..=`MAX_COLLAGE_INPUTS` photos.
    pub fn can_export(&self) -> bool {
        !self.enqueuing && (1..=MAX_COLLAGE_INPUTS).contains(&self.sources.len())
    }

    pub fn request(&self) -> Result<OutputRequest, String> {
        collage_request(
            self.form.spec(self.sources.len()),
            &self.sources,
            &self.form.path,
        )
    }
}

/// The message constructors the workspace sends.
pub struct CollageMsgs<M> {
    pub field: fn(CollageField) -> M,
    pub choose_path: M,
    pub export: M,
    pub close: M,
}

/// The collage workspace.
pub fn collage_workspace<'a, M: Clone + 'a>(
    d: &'a CollageDialog,
    m: &Metrics,
    msgs: &CollageMsgs<M>,
) -> Element<'a, M> {
    let f = &d.form;
    let field = msgs.field;
    let modes = MODES
        .iter()
        .map(|t| {
            (
                mode_label(t).to_owned(),
                f.mode == *t,
                field(CollageField::Mode(t)),
            )
        })
        .collect();
    let papers = PAPERS
        .iter()
        .map(|p| (p.token(), f.paper == *p, field(CollageField::Paper(*p))))
        .collect();
    let dpis = DPIS
        .iter()
        .map(|x| (x.to_string(), f.dpi == *x, field(CollageField::Dpi(*x))))
        .collect();
    let spacings = SPACINGS
        .iter()
        .map(|s| {
            (
                format!("{s} pt"),
                f.spacing_pt == *s,
                field(CollageField::Spacing(*s)),
            )
        })
        .collect();
    let mut fields = column![
        choice_row(m, "Mode", modes),
        choice_row(m, "Paper", papers),
        choice_row(m, "DPI", dpis),
        choice_row(m, "Spacing", spacings),
    ]
    .spacing(m.pad);
    if matches!(f.mode, "mosaic" | "frame_mosaic") {
        fields = fields.push(
            button(text("Shuffle").size(m.text.small))
                .padding([m.pad * 0.25, m.pad])
                .style(theme::raised)
                .on_press(field(CollageField::Shuffle)),
        );
    }
    fields = fields.push(
        row![
            text_input("File to export to", &f.path)
                .size(m.text.body)
                .width(Length::Fill)
                .on_input(move |s| field(CollageField::Path(s))),
            button(text("Choose...").size(m.text.small))
                .padding([m.pad * 0.25, m.pad])
                .style(theme::raised)
                .on_press(msgs.choose_path.clone()),
        ]
        .spacing(m.pad)
        .align_y(Alignment::Center),
    );
    if !d.notice.is_empty() {
        fields = fields.push(
            text(d.notice.clone())
                .size(m.text.small)
                .color(theme::tokens().warn),
        );
    }
    let count = if d.sources.len() == 1 {
        "1 photo".to_owned()
    } else {
        format!("{} photos", d.sources.len())
    };
    let body = column![
        text(format!("Picture collage from {count}")).size(m.text.title + 4.0),
        scrollable(
            container(fields)
                .padding(iced::Padding {
                    top: 0.0,
                    right: m.gutter,
                    bottom: 0.0,
                    left: 0.0,
                })
                .width(Length::Fill),
        )
        .width(Length::Fill),
        row![
            space().width(Length::Fill),
            button(text("Cancel").size(m.text.body))
                .padding([m.pad * 0.5, m.pad * 2.0])
                .style(theme::raised)
                .on_press(msgs.close.clone()),
            button(text("Export").size(m.text.body))
                .padding([m.pad * 0.5, m.pad * 2.0])
                .style(theme::share)
                .on_press_maybe(d.can_export().then(|| msgs.export.clone())),
        ]
        .spacing(m.pad)
        .align_y(Alignment::Center),
    ]
    .spacing(m.pad);
    sheet(m, body.into(), 2.4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_and_contact_sheet_size_themselves_to_the_photos() {
        for n in [1usize, 2, 5, 17, 36, 64] {
            let spec = collage_spec(mode_for("grid", 1, n), PaperSize::Letter, 300, n);
            assert!(
                fotella_print::collage::layout_collage(&spec).is_ok(),
                "grid over {n}"
            );
            let spec = collage_spec(mode_for("contact_sheet", 1, n), PaperSize::Letter, 300, n);
            assert!(fotella_print::collage::layout_collage(&spec).is_ok());
        }
        for t in ["mosaic", "frame_mosaic"] {
            let spec = collage_spec(mode_for(t, 9, 7), PaperSize::A4, 150, 7);
            assert!(fotella_print::collage::layout_collage(&spec).is_ok(), "{t}");
        }
    }

    #[test]
    fn over_the_input_limit_is_a_visible_refusal() {
        let many: Vec<PathBuf> = (0..=MAX_COLLAGE_INPUTS)
            .map(|i| format!("{i}.png").into())
            .collect();
        let d = CollageDialog::new(many);
        assert!(!d.can_export());
        assert!(d.notice.contains("65 photos") && d.notice.contains("64"));
        assert!(d.request().is_err());
        let ok = CollageDialog::new(
            (0..MAX_COLLAGE_INPUTS)
                .map(|i| format!("{i}.png").into())
                .collect(),
        );
        assert!(ok.can_export() && ok.notice.is_empty() && ok.request().is_ok());
        assert!(!CollageDialog::new(Vec::new()).can_export());
    }
}
