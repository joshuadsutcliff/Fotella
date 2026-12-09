//! The print modal, and the seam between the UI and the app's output worker.
//!
//! [`OutputSurface`] is the whole of what the UI may ask of output jobs. The
//! app implements it in `fotella-app/src/output_worker.rs`. The UI names user
//! intent and renders [`OutputJobView`]; snapshots, the journal and the spool
//! runner stay in the app.

use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use iced::widget::{
    button, column, container, opaque, progress_bar, row, scrollable, space, text, text_input,
};
use iced::{Element, Length};

use fotella_print::layout::{
    FitMode, MarginPt, Orientation, OutputProfile, PaperSize, PrintTemplate,
};

use crate::metrics::Metrics;
use crate::theme;

pub use fotella_core::output::{OutputJobId, OutputProgress};
pub use fotella_print::collage::CollageSpec;
pub use fotella_print::contact::ContactSheetSpec;
use fotella_print::contact::{DEFAULT_CONTACT_COLS, DEFAULT_CONTACT_ROWS};
pub use fotella_print::layout::TemplateSpec;
pub use fotella_print::OutputTarget;

/// What the job lays out.
#[derive(Clone, Debug, PartialEq)]
pub enum OutputContent {
    Print(TemplateSpec),
    /// A contact sheet: file-name captions and an optional title.
    ContactSheet(ContactSheetSpec),
    Collage(CollageSpec),
}

/// One user request. The app captures the source snapshots inside
/// [`OutputSurface::enqueue`], before it returns.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputRequest {
    /// In slot order.
    pub sources: Vec<PathBuf>,
    pub content: OutputContent,
    pub target: OutputTarget,
}

/// The result of print-spool discovery, as the modal needs it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpoolAvailability {
    Reachable {
        destinations: Vec<String>,
        default: Option<String>,
    },
    /// Every other discovery outcome. `state` is `PrintOutcome::key`. `reason`
    /// is shown beside the disabled spool action.
    NotReachable { state: String, reason: String },
}

/// A terminal outcome, shown as itself. These are never merged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputOutcome {
    /// `Durability::Confirmed`.
    Published {
        path: PathBuf,
        pages: usize,
    },
    /// The file exists, and the directory sync failed: `Durability::Unconfirmed`.
    Unconfirmed {
        path: PathBuf,
        pages: usize,
        reason: String,
    },
    /// The spooler acknowledged the job.
    Spooled {
        queue: String,
        job_id: String,
        nonce: String,
    },
    /// The submission's result is not known. Something may have printed.
    Unknown {
        queue: String,
        nonce: String,
        reason: String,
    },
    Cancelled,
    /// `token` is `OutputError::token`.
    Failed {
        token: String,
        message: String,
    },
}

/// One job, as a snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputJobView {
    pub id: OutputJobId,
    pub label: String,
    /// `OutputJobState::token`.
    pub state: &'static str,
    /// Present while rendering.
    pub progress: Option<OutputProgress>,
    /// Present when `state` is terminal.
    pub outcome: Option<OutputOutcome>,
    /// A cancel can still promise its result (contract section 6).
    pub cancellable: bool,
}

/// Proof that the user accepted the duplicate risk in the retry dialog. Only
/// the dialog's confirm handler may construct it. No other UI path does, and
/// the worker has no retry path of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DuplicateRiskAccepted;

/// Output jobs, owned by the application.
pub trait OutputSurface: Send + Sync {
    /// Run discovery again. Blocking and bounded. Call it off the UI thread.
    fn discover(&self) -> SpoolAvailability;
    /// Capture the source snapshots and queue the job. An error means nothing
    /// was queued.
    fn enqueue(&self, request: OutputRequest) -> Result<OutputJobId, String>;
    /// Ask the job to stop. The job's terminal outcome reports what happened.
    fn cancel(&self, id: OutputJobId);
    /// Every job of this session, and every job the journal restored as
    /// `unknown`, oldest first. Must not block.
    fn jobs(&self) -> Vec<OutputJobView>;
    /// A user action: look up the nonce of an `unknown` job. Only a positive
    /// match changes the outcome. Blocking and bounded.
    fn check_unknown(&self, id: OutputJobId) -> Result<(), String>;
    /// A user action: submit an `unknown` job again, with a new nonce and a
    /// new journal intent that names the job it retries.
    fn retry_unknown(
        &self,
        id: OutputJobId,
        accepted: DuplicateRiskAccepted,
    ) -> Result<OutputJobId, String>;
}

// ---------------------------------------------------------------------------
// Everything below is the UI's own: the seam above is frozen.
// ---------------------------------------------------------------------------

/// The papers the modals offer, in order.
pub const PAPERS: [PaperSize; 8] = [
    PaperSize::Letter,
    PaperSize::Legal,
    PaperSize::Tabloid,
    PaperSize::A4,
    PaperSize::A3,
    PaperSize::Photo4x6,
    PaperSize::Photo5x7,
    PaperSize::Photo8x10,
];

/// The DPI choices, all within `MAX_PRINT_DPI`.
pub const DPIS: [u32; 3] = [150, 300, 600];

/// The templates the print modal offers.
pub const TEMPLATES: [PrintTemplate; 4] = [
    PrintTemplate::Single,
    PrintTemplate::MultiUp { rows: 2, cols: 2 },
    PrintTemplate::MultiUp { rows: 3, cols: 3 },
    PrintTemplate::ContactSheet {
        rows: DEFAULT_CONTACT_ROWS,
        cols: DEFAULT_CONTACT_COLS,
        show_captions: true,
    },
];

/// The column choices of a contact sheet.
pub const CONTACT_COLS: [u8; 4] = [3, 4, 5, 6];
/// The row choices of a contact sheet.
pub const CONTACT_ROWS: [u8; 5] = [3, 4, 5, 6, 8];

/// The margin on every side of a print page, in points.
pub const PRINT_MARGIN_PT: f32 = 36.0;
/// The gap between slots, in points.
pub const PRINT_SPACING_PT: f32 = 6.0;

/// The template spec with the modal's defaults for everything the script
/// grammar does not name.
pub fn template_spec(
    template: PrintTemplate,
    paper: PaperSize,
    dpi: u32,
    input_count: usize,
) -> TemplateSpec {
    TemplateSpec {
        paper,
        orientation: Orientation::Portrait,
        margins: MarginPt {
            top: PRINT_MARGIN_PT,
            right: PRINT_MARGIN_PT,
            bottom: PRINT_MARGIN_PT,
            left: PRINT_MARGIN_PT,
        },
        dpi,
        spacing_pt: PRINT_SPACING_PT,
        background_rgba8: [255, 255, 255, 255],
        profile: OutputProfile::Srgb,
        template,
        fit: FitMode::Contain,
        input_count,
    }
}

/// Where the Save as PDF field starts: beside the first photo.
pub fn default_pdf_path(first: Option<&Path>) -> String {
    first
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new(""))
        .join("fotella-print.pdf")
        .display()
        .to_string()
}

/// One change to the print form.
#[derive(Clone, Debug, PartialEq)]
pub enum PrintField {
    Template(PrintTemplate),
    Paper(PaperSize),
    Orientation(Orientation),
    Dpi(u32),
    Profile(OutputProfile),
    Fit(FitMode),
    SavePath(String),
    Queue(String),
    /// The contact sheet's title; empty for none.
    Title(String),
    /// Columns of a contact sheet.
    ContactCols(u8),
    /// Rows of a contact sheet.
    ContactRows(u8),
}

/// What the print modal has chosen.
#[derive(Clone, Debug, PartialEq)]
pub struct PrintForm {
    pub template: PrintTemplate,
    pub paper: PaperSize,
    pub orientation: Orientation,
    pub dpi: u32,
    pub profile: OutputProfile,
    pub fit: FitMode,
    pub save_path: String,
    pub queue: Option<String>,
    /// The contact sheet's title; empty for none.
    pub title: String,
}

impl PrintForm {
    pub fn new(first_source: Option<&Path>) -> PrintForm {
        PrintForm {
            template: PrintTemplate::Single,
            paper: PaperSize::Letter,
            orientation: Orientation::Portrait,
            dpi: 300,
            profile: OutputProfile::Srgb,
            fit: FitMode::Contain,
            save_path: default_pdf_path(first_source),
            queue: None,
            title: String::new(),
        }
    }

    pub fn set(&mut self, field: PrintField) {
        match field {
            PrintField::Template(t) => self.template = t,
            PrintField::Paper(p) => self.paper = p,
            PrintField::Orientation(o) => self.orientation = o,
            PrintField::Dpi(d) => self.dpi = d,
            PrintField::Profile(p) => self.profile = p,
            PrintField::Fit(f) => self.fit = f,
            PrintField::SavePath(p) => self.save_path = p,
            PrintField::Queue(q) => self.queue = Some(q),
            PrintField::Title(t) => self.title = t,
            PrintField::ContactCols(c) => {
                if let PrintTemplate::ContactSheet { cols, .. } = &mut self.template {
                    *cols = c.max(1);
                }
            }
            PrintField::ContactRows(r) => {
                if let PrintTemplate::ContactSheet { rows, .. } = &mut self.template {
                    *rows = r.max(1);
                }
            }
        }
    }

    pub fn spec(&self, input_count: usize) -> TemplateSpec {
        TemplateSpec {
            orientation: self.orientation,
            profile: self.profile,
            fit: self.fit,
            ..template_spec(self.template, self.paper, self.dpi, input_count)
        }
    }

    /// The Save as PDF request. An empty path is refused here, with a reason.
    pub fn pdf_request(&self, sources: &[PathBuf]) -> Result<OutputRequest, String> {
        let path = self.save_path.trim();
        if path.is_empty() {
            return Err("Type a file name to save the PDF as".into());
        }
        Ok(OutputRequest {
            sources: sources.to_vec(),
            content: self.content(sources.len()),
            target: OutputTarget::PdfFile { path: path.into() },
        })
    }

    /// What the job lays out: a contact sheet (file-name captions, the title)
    /// for the contact sheet template, else the plain print pages.
    pub fn content(&self, input_count: usize) -> OutputContent {
        let spec = self.spec(input_count);
        match spec.template {
            PrintTemplate::ContactSheet { rows, cols, .. } => {
                OutputContent::ContactSheet(ContactSheetSpec {
                    base: TemplateSpec {
                        template: PrintTemplate::ContactSheet {
                            rows,
                            cols,
                            show_captions: true,
                        },
                        ..spec
                    },
                    title: Some(self.title.trim().to_owned()).filter(|t| !t.is_empty()),
                })
            }
            _ => OutputContent::Print(spec),
        }
    }

    /// The Print request to `queue`, one copy.
    pub fn spool_request(&self, sources: &[PathBuf], queue: &str) -> OutputRequest {
        OutputRequest {
            sources: sources.to_vec(),
            content: self.content(sources.len()),
            target: spool_target(queue),
        }
    }
}

/// A spool request for `spec`, titled for the queue's job list.
pub fn spool_request(spec: TemplateSpec, sources: &[PathBuf], queue: &str) -> OutputRequest {
    OutputRequest {
        sources: sources.to_vec(),
        content: OutputContent::Print(spec),
        target: spool_target(queue),
    }
}

fn spool_target(queue: &str) -> OutputTarget {
    OutputTarget::PrintSpool {
        queue: queue.to_owned(),
        title: "Fotella print".into(),
        copies: NonZeroU32::MIN,
    }
}

/// What the modal knows of the spooler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpoolState {
    /// Discovery is running off the UI thread.
    Discovering,
    Found(SpoolAvailability),
}

/// The open print modal.
#[derive(Clone, Debug)]
pub struct PrintDialog {
    /// The selection when the modal opened, in order.
    pub sources: Vec<PathBuf>,
    pub form: PrintForm,
    pub spool: SpoolState,
    /// A refusal or enqueue error, shown in the modal.
    pub notice: String,
    /// Which discovery this modal waits for; a stale answer is dropped.
    pub serial: u64,
    /// An enqueue is capturing its sources off the UI thread.
    pub enqueuing: bool,
}

impl PrintDialog {
    pub fn new(sources: Vec<PathBuf>, serial: u64) -> PrintDialog {
        let form = PrintForm::new(sources.first().map(PathBuf::as_path));
        PrintDialog {
            sources,
            form,
            spool: SpoolState::Discovering,
            notice: String::new(),
            serial,
            enqueuing: false,
        }
    }

    /// Adopt a discovery answer, choosing the default destination.
    pub fn found(&mut self, availability: SpoolAvailability) {
        if let SpoolAvailability::Reachable {
            destinations,
            default,
        } = &availability
        {
            let keep = self
                .form
                .queue
                .as_ref()
                .filter(|q| destinations.contains(q))
                .cloned();
            self.form.queue = keep
                .or_else(|| default.clone().filter(|d| destinations.contains(d)))
                .or_else(|| destinations.first().cloned());
        }
        self.spool = SpoolState::Found(availability);
    }

    pub fn actions(&self) -> PrintActions {
        if self.enqueuing {
            return PrintActions {
                save: false,
                print: false,
                print_reason: "Queueing this job".to_owned(),
            };
        }
        print_actions(self.sources.len(), &self.spool, self.form.queue.as_deref())
    }
}

/// Which of the modal's two actions are live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintActions {
    /// Save as PDF: live whenever something is selected, whatever discovery
    /// said.
    pub save: bool,
    pub print: bool,
    /// Why Print is off, shown beside it as text. Empty while it is on.
    pub print_reason: String,
}

pub fn print_actions(sources: usize, spool: &SpoolState, queue: Option<&str>) -> PrintActions {
    let save = sources > 0;
    let (print, reason) = match spool {
        _ if sources == 0 => (false, "Select photos first".to_owned()),
        SpoolState::Discovering => (false, "Looking for printers".to_owned()),
        SpoolState::Found(SpoolAvailability::NotReachable { reason, .. }) => {
            (false, reason.clone())
        }
        SpoolState::Found(SpoolAvailability::Reachable { destinations, .. }) => {
            if destinations.is_empty() {
                (false, "No print destinations were found".to_owned())
            } else if queue.is_some_and(|q| destinations.iter().any(|d| d == q)) {
                (true, String::new())
            } else {
                (false, "Choose a destination".to_owned())
            }
        }
    };
    PrintActions {
        save,
        print,
        print_reason: reason,
    }
}

// --- job status -------------------------------------------------------------

/// What a terminal outcome says, as itself. The six never share words.
pub fn outcome_text(o: &OutputOutcome) -> String {
    match o {
        OutputOutcome::Published { path, pages } => {
            format!("Published: {} ({pages} pages)", path.display())
        }
        OutputOutcome::Unconfirmed {
            path,
            pages,
            reason,
        } => format!(
            "Unconfirmed: the file exists but the folder write was not confirmed ({}, {pages} pages): {reason}",
            path.display()
        ),
        OutputOutcome::Spooled { queue, job_id, .. } => {
            format!("Sent to {queue} (job {job_id})")
        }
        OutputOutcome::Unknown { queue, reason, .. } => {
            format!("Unknown: this may or may not have printed ({queue}): {reason}")
        }
        OutputOutcome::Cancelled => "Cancelled".to_owned(),
        OutputOutcome::Failed { token, message } => format!("Failed [{token}]: {message}"),
    }
}

/// The state token, with progress while rendering.
pub fn state_text(v: &OutputJobView) -> String {
    match v.progress {
        Some(p) if v.outcome.is_none() => {
            format!("{}: {} of {}", v.state, p.completed_units, p.total_units)
        }
        _ => v.state.to_owned(),
    }
}

/// Progress as a fraction in 0..=1, while the job reports one.
pub fn progress_fraction(v: &OutputJobView) -> Option<f32> {
    let p = v.progress.filter(|p| p.total_units > 0)?;
    v.outcome
        .is_none()
        .then(|| (p.completed_units as f32 / p.total_units as f32).clamp(0.0, 1.0))
}

/// A user action a job row offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobAction {
    Cancel,
    CheckAgain,
    PrintAgain,
}

/// The actions a job row offers. Cancel only while the job says a cancel can
/// still promise its result; the two retry actions only for `Unknown`.
pub fn job_actions(v: &OutputJobView) -> Vec<JobAction> {
    let mut a = Vec::new();
    if v.cancellable {
        a.push(JobAction::Cancel);
    }
    if matches!(v.outcome, Some(OutputOutcome::Unknown { .. })) {
        a.push(JobAction::CheckAgain);
        a.push(JobAction::PrintAgain);
    }
    a
}

/// Whether the job still changes by itself.
pub fn job_active(v: &OutputJobView) -> bool {
    v.outcome.is_none()
}

/// The duplicate-risk question the retry dialog asks.
pub fn retry_question(v: Option<&OutputJobView>) -> String {
    let (queue, label) = match v {
        Some(OutputJobView {
            outcome: Some(OutputOutcome::Unknown { queue, .. }),
            label,
            ..
        }) => (queue.as_str(), label.as_str()),
        Some(v) => ("the printer", v.label.as_str()),
        None => ("the printer", "this job"),
    };
    format!(
        "Print again? \"{label}\" may already have printed on {queue}. \
         Printing again can produce a second copy."
    )
}

// --- widgets ----------------------------------------------------------------

/// A labelled row of choices; the chosen one draws pressed.
pub fn choice_row<'a, M: Clone + 'a>(
    m: &Metrics,
    label: &'a str,
    options: Vec<(String, bool, M)>,
) -> Element<'a, M> {
    let mut r = row![text(label).size(m.text.body).width(m.menu_list_w * 0.45)]
        .spacing(m.pad * 0.5)
        .align_y(iced::Alignment::Center);
    for (name, on, msg) in options {
        r = r.push(
            button(text(name).size(m.text.small))
                .padding([m.pad * 0.25, m.pad])
                .style(if on { theme::tool_on } else { theme::raised })
                .on_press(msg),
        );
    }
    r.into()
}

/// A modal sheet centred over a scrim.
pub fn sheet<'a, M: Clone + 'a>(m: &Metrics, body: Element<'a, M>, wide: f32) -> Element<'a, M> {
    let max_h = (m.window.height - m.menu_h * 2.0 - m.gutter * 2.0).max(320.0);
    opaque(
        container(
            container(body)
                .width(m.menu_list_w * wide)
                .max_height(max_h)
                .padding(m.gutter * 2.0)
                .style(theme::popup),
        )
        .center(Length::Fill)
        .style(|_| container::Style::default().background(theme::tokens().scrim)),
    )
}

/// The message constructors the print modal sends.
pub struct PrintMsgs<M> {
    pub field: fn(PrintField) -> M,
    pub choose_path: M,
    pub save: M,
    pub print: M,
    pub close: M,
}

fn on_off_style(on: bool) -> fn(&iced::Theme, button::Status) -> button::Style {
    if on {
        theme::raised
    } else {
        theme::tool
    }
}

/// The print modal.
pub fn print_modal<'a, M: Clone + 'a>(
    d: &'a PrintDialog,
    m: &Metrics,
    msgs: &PrintMsgs<M>,
) -> Element<'a, M> {
    let f = &d.form;
    let field = msgs.field;
    let actions = d.actions();
    let templates = TEMPLATES
        .iter()
        .map(|t| {
            let name = match t {
                PrintTemplate::Single => "Single".to_owned(),
                PrintTemplate::MultiUp { rows, cols } => format!("Multi-up {rows}x{cols}"),
                PrintTemplate::ContactSheet { rows, cols, .. } => {
                    format!("Contact sheet {rows}x{cols}")
                }
            };
            (
                name,
                f.template.token() == t.token(),
                field(PrintField::Template(*t)),
            )
        })
        .collect();
    let papers = PAPERS
        .iter()
        .map(|p| (p.token(), f.paper == *p, field(PrintField::Paper(*p))))
        .collect();
    let dpis = DPIS
        .iter()
        .map(|d| (d.to_string(), f.dpi == *d, field(PrintField::Dpi(*d))))
        .collect();
    let mut fields = column![
        choice_row(m, "Template", templates),
        choice_row(m, "Paper", papers),
        choice_row(
            m,
            "Orientation",
            vec![
                (
                    "Portrait".into(),
                    f.orientation == Orientation::Portrait,
                    field(PrintField::Orientation(Orientation::Portrait))
                ),
                (
                    "Landscape".into(),
                    f.orientation == Orientation::Landscape,
                    field(PrintField::Orientation(Orientation::Landscape))
                ),
            ]
        ),
        choice_row(m, "DPI", dpis),
        choice_row(
            m,
            "Profile",
            vec![
                (
                    "sRGB".into(),
                    f.profile == OutputProfile::Srgb,
                    field(PrintField::Profile(OutputProfile::Srgb))
                ),
                (
                    "Display P3".into(),
                    f.profile == OutputProfile::DisplayP3,
                    field(PrintField::Profile(OutputProfile::DisplayP3))
                ),
            ]
        ),
        choice_row(
            m,
            "Fit",
            vec![
                (
                    "Contain".into(),
                    f.fit == FitMode::Contain,
                    field(PrintField::Fit(FitMode::Contain))
                ),
                (
                    "Cover".into(),
                    f.fit == FitMode::Cover,
                    field(PrintField::Fit(FitMode::Cover))
                ),
            ]
        ),
    ]
    .spacing(m.pad);
    if let PrintTemplate::ContactSheet { rows, cols, .. } = f.template {
        fields = fields.push(choice_row(
            m,
            "Columns",
            CONTACT_COLS
                .iter()
                .map(|c| {
                    (
                        c.to_string(),
                        cols == *c,
                        field(PrintField::ContactCols(*c)),
                    )
                })
                .collect(),
        ));
        fields = fields.push(choice_row(
            m,
            "Rows",
            CONTACT_ROWS
                .iter()
                .map(|r| {
                    (
                        r.to_string(),
                        rows == *r,
                        field(PrintField::ContactRows(*r)),
                    )
                })
                .collect(),
        ));
        fields = fields.push(
            text_input("Title (optional)", &f.title)
                .size(m.text.body)
                .on_input(move |s| field(PrintField::Title(s))),
        );
    }
    fields = fields.push(
        row![
            text_input("File to save as", &f.save_path)
                .size(m.text.body)
                .width(Length::Fill)
                .on_input(move |s| field(PrintField::SavePath(s))),
            button(text("Choose...").size(m.text.small))
                .padding([m.pad * 0.25, m.pad])
                .style(theme::raised)
                .on_press(msgs.choose_path.clone()),
        ]
        .spacing(m.pad)
        .align_y(iced::Alignment::Center),
    );
    if let SpoolState::Found(SpoolAvailability::Reachable { destinations, .. }) = &d.spool {
        let opts = destinations
            .iter()
            .map(|q| {
                (
                    q.clone(),
                    f.queue.as_deref() == Some(q.as_str()),
                    field(PrintField::Queue(q.clone())),
                )
            })
            .collect();
        fields = fields.push(choice_row(m, "Print to", opts));
    }
    if !actions.print {
        fields = fields.push(
            text(format!("Print is off: {}", actions.print_reason))
                .size(m.text.small)
                .color(theme::tokens().warn),
        );
    }
    if !d.notice.is_empty() {
        fields = fields.push(
            text(d.notice.clone())
                .size(m.text.small)
                .color(theme::tokens().warn),
        );
    }
    let save_btn = button(text("Save as PDF").size(m.text.body))
        .padding([m.pad * 0.5, m.pad * 2.0])
        .style(if actions.print {
            theme::raised
        } else {
            theme::share
        })
        .on_press_maybe(actions.save.then(|| msgs.save.clone()));
    let print_btn = button(text("Print").size(m.text.body))
        .padding([m.pad * 0.5, m.pad * 2.0])
        .style(if actions.print {
            theme::share
        } else {
            on_off_style(actions.print)
        })
        .on_press_maybe(actions.print.then(|| msgs.print.clone()));
    let footer = row![
        space().width(Length::Fill),
        button(text("Cancel").size(m.text.body))
            .padding([m.pad * 0.5, m.pad * 2.0])
            .style(theme::raised)
            .on_press(msgs.close.clone()),
        save_btn,
        print_btn,
    ]
    .spacing(m.pad)
    .align_y(iced::Alignment::Center);
    let count = if d.sources.len() == 1 {
        "1 photo".to_owned()
    } else {
        format!("{} photos", d.sources.len())
    };
    let body = column![
        text(format!("Print {count}")).size(m.text.title + 4.0),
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
        footer,
    ]
    .spacing(m.pad);
    sheet(m, body.into(), 2.4)
}

/// The message constructors the jobs panel sends.
pub struct JobMsgs<M> {
    pub cancel: fn(OutputJobId) -> M,
    pub check: fn(OutputJobId) -> M,
    pub print_again: fn(OutputJobId) -> M,
    pub close: M,
}

/// The jobs panel: every job, its state, progress, outcome and actions.
pub fn jobs_panel<'a, M: Clone + 'a>(
    jobs: &'a [OutputJobView],
    checking: &[OutputJobId],
    notice: &'a str,
    m: &Metrics,
    msgs: &JobMsgs<M>,
) -> Element<'a, M> {
    let mut list = column![text("Output jobs").size(m.text.title + 4.0)].spacing(m.pad);
    if jobs.is_empty() {
        list = list.push(text("No output jobs yet.").size(m.text.body));
    }
    for v in jobs {
        let mut item = column![text(format!("{}  [{}]", v.label, state_text(v))).size(m.text.body)]
            .spacing(m.pad * 0.25);
        if let Some(f) = progress_fraction(v) {
            item = item.push(progress_bar(0.0..=1.0, f).girth(m.pad));
        }
        if let Some(o) = &v.outcome {
            item = item.push(text(outcome_text(o)).size(m.text.small));
        }
        let mut acts = row![].spacing(m.pad);
        for a in job_actions(v) {
            let (label, msg, on) = match a {
                JobAction::Cancel => ("Cancel", (msgs.cancel)(v.id), true),
                JobAction::CheckAgain => {
                    let busy = checking.contains(&v.id);
                    (
                        if busy { "Checking..." } else { "Check again" },
                        (msgs.check)(v.id),
                        !busy,
                    )
                }
                JobAction::PrintAgain => ("Print again...", (msgs.print_again)(v.id), true),
            };
            acts = acts.push(
                button(text(label).size(m.text.small))
                    .padding([m.pad * 0.25, m.pad])
                    .style(theme::raised)
                    .on_press_maybe(on.then_some(msg)),
            );
        }
        item = item.push(acts);
        list = list.push(item);
    }
    if !notice.is_empty() {
        list = list.push(text(notice).size(m.text.small).color(theme::tokens().warn));
    }
    list = list.push(
        button(text("Close").size(m.text.body))
            .padding([m.pad * 0.5, m.pad * 2.0])
            .style(theme::raised)
            .on_press(msgs.close.clone()),
    );
    sheet(m, scrollable(list).into(), 2.4)
}

/// The retry dialog: states the duplicate risk, and only its confirm button
/// sends `confirm`.
pub fn retry_dialog<'a, M: Clone + 'a>(
    question: String,
    m: &Metrics,
    confirm: M,
    cancel: M,
) -> Element<'a, M> {
    sheet(
        m,
        column![
            text(question).size(m.text.body),
            row![
                button(text("Print again").size(m.text.body))
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .style(theme::raised)
                    .on_press(confirm),
                button(text("Cancel").size(m.text.body))
                    .padding([m.pad * 0.5, m.pad * 2.0])
                    .style(theme::raised)
                    .on_press(cancel),
            ]
            .spacing(m.pad),
        ]
        .spacing(m.pad * 2.0)
        .into(),
        1.5,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(
        state: &'static str,
        outcome: Option<OutputOutcome>,
        cancellable: bool,
    ) -> OutputJobView {
        OutputJobView {
            id: OutputJobId(1),
            label: "job".into(),
            state,
            progress: None,
            outcome,
            cancellable,
        }
    }

    #[test]
    fn outcomes_say_six_different_things() {
        let all = [
            OutputOutcome::Published {
                path: "/x.pdf".into(),
                pages: 2,
            },
            OutputOutcome::Unconfirmed {
                path: "/x.pdf".into(),
                pages: 2,
                reason: "sync failed".into(),
            },
            OutputOutcome::Spooled {
                queue: "q".into(),
                job_id: "q-7".into(),
                nonce: "n".into(),
            },
            OutputOutcome::Unknown {
                queue: "q".into(),
                nonce: "n".into(),
                reason: "lookup failed".into(),
            },
            OutputOutcome::Cancelled,
            OutputOutcome::Failed {
                token: "io".into(),
                message: "disk full".into(),
            },
        ];
        let texts: Vec<String> = all.iter().map(outcome_text).collect();
        assert!(texts[0].starts_with("Published"));
        assert!(texts[1]
            .starts_with("Unconfirmed: the file exists but the folder write was not confirmed"));
        assert!(texts[1].contains("sync failed"));
        assert!(texts[2].starts_with("Sent to q"));
        assert!(texts[3].starts_with("Unknown: this may or may not have printed"));
        assert!(texts[3].contains("lookup failed"));
        assert_eq!(texts[4], "Cancelled");
        assert!(texts[5].starts_with("Failed [io]") && texts[5].contains("disk full"));
        for (i, a) in texts.iter().enumerate() {
            for b in &texts[i + 1..] {
                assert_ne!(a.split([':', ' ']).next(), b.split([':', ' ']).next());
            }
        }
    }

    #[test]
    fn only_unknown_jobs_offer_the_two_retry_actions() {
        let unknown = view(
            "unknown",
            Some(OutputOutcome::Unknown {
                queue: "q".into(),
                nonce: "n".into(),
                reason: "r".into(),
            }),
            false,
        );
        assert_eq!(
            job_actions(&unknown),
            [JobAction::CheckAgain, JobAction::PrintAgain]
        );
        let failed = view(
            "failed",
            Some(OutputOutcome::Failed {
                token: "io".into(),
                message: "m".into(),
            }),
            false,
        );
        assert!(job_actions(&failed).is_empty());
        assert_eq!(
            job_actions(&view("rendering", None, true)),
            [JobAction::Cancel]
        );
        assert!(job_actions(&view("publishing", None, false)).is_empty());
    }

    #[test]
    fn progress_shows_while_a_job_runs_and_not_after() {
        let mut v = view("rendering", None, true);
        v.progress = Some(OutputProgress {
            completed_units: 3,
            total_units: 12,
        });
        assert_eq!(state_text(&v), "rendering: 3 of 12");
        assert_eq!(progress_fraction(&v), Some(0.25));
        v.outcome = Some(OutputOutcome::Cancelled);
        assert_eq!(progress_fraction(&v), None);
    }

    #[test]
    fn print_is_gated_by_discovery_and_save_is_not() {
        let reach = |d: &[&str]| {
            SpoolState::Found(SpoolAvailability::Reachable {
                destinations: d.iter().map(|s| s.to_string()).collect(),
                default: None,
            })
        };
        let a = print_actions(2, &reach(&["q"]), Some("q"));
        assert!(a.save && a.print && a.print_reason.is_empty());
        let a = print_actions(2, &reach(&["q"]), None);
        assert!(a.save && !a.print);
        let a = print_actions(2, &reach(&[]), None);
        assert!(a.save && !a.print && !a.print_reason.is_empty());
        let a = print_actions(
            2,
            &SpoolState::Found(SpoolAvailability::NotReachable {
                state: "no_queue".into(),
                reason: "no queue answers".into(),
            }),
            None,
        );
        assert!(a.save && !a.print && a.print_reason == "no queue answers");
        let a = print_actions(2, &SpoolState::Discovering, None);
        assert!(a.save && !a.print);
        assert!(!print_actions(0, &reach(&["q"]), Some("q")).save);
    }
}
