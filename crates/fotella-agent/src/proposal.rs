use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
};

use fotella_ai_core::UserDisposition;
use serde::{Deserialize, Serialize};

use crate::{AgentError, ChangeProposal, ConfirmationRecord, ProposalStatus, ProposalView};

/// Confirmation collected by trusted application UI, outside the MCP surface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExplicitConfirmation {
    confirmed_by: String,
    confirmed_at_unix_ms: u64,
}

impl ExplicitConfirmation {
    pub fn new(
        confirmed_by: impl Into<String>,
        confirmed_at_unix_ms: u64,
    ) -> Result<Self, AgentError> {
        let confirmed_by = confirmed_by.into();
        if confirmed_by.trim().is_empty() {
            return Err(AgentError::InvalidConfirmation(
                "the confirming user identity is required".into(),
            ));
        }
        Ok(Self {
            confirmed_by,
            confirmed_at_unix_ms,
        })
    }

    fn into_record(self) -> ConfirmationRecord {
        ConfirmationRecord {
            confirmed_by: self.confirmed_by,
            confirmed_at_unix_ms: self.confirmed_at_unix_ms,
        }
    }
}

/// Host-owned mutation boundary. MCP tools never receive a sink reference.
pub trait ConfirmedChangeSink: Send + Sync {
    fn apply_confirmed(&self, proposal: &ChangeProposal) -> Result<(), String>;
}

const QUEUE_FORMAT_VERSION: u32 = 1;
static TEMP_FILE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone)]
pub struct ProposalQueue {
    inner: Arc<Mutex<QueueState>>,
    persistence_path: Option<Arc<PathBuf>>,
}

#[derive(Default, Serialize, Deserialize)]
struct QueueState {
    next_id: u64,
    proposals: BTreeMap<String, ChangeProposal>,
}

#[derive(Serialize, Deserialize)]
struct QueueFile {
    format_version: u32,
    next_id: u64,
    proposals: BTreeMap<String, ChangeProposal>,
}

impl Default for ProposalQueue {
    fn default() -> Self {
        Self {
            inner: Arc::new(Mutex::new(QueueState::default())),
            persistence_path: None,
        }
    }
}

impl ProposalQueue {
    /// Open a durable proposal queue, creating it on the first mutation.
    ///
    /// The file is versioned JSON. Mutations are written to a temporary file
    /// in the same directory, synced, and atomically renamed into place.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AgentError> {
        let path = path.as_ref().to_path_buf();
        let state = match fs::read(&path) {
            Ok(bytes) => {
                let file: QueueFile = serde_json::from_slice(&bytes).map_err(|source| {
                    AgentError::ProposalDecode {
                        path: path.clone(),
                        source,
                    }
                })?;
                if file.format_version != QUEUE_FORMAT_VERSION {
                    return Err(AgentError::UnsupportedProposalFormat(file.format_version));
                }
                QueueState {
                    next_id: file.next_id,
                    proposals: file.proposals,
                }
            }
            Err(source) if source.kind() == ErrorKind::NotFound => QueueState::default(),
            Err(source) => {
                return Err(AgentError::ProposalIo {
                    path: path.clone(),
                    source,
                });
            }
        };
        Ok(Self {
            inner: Arc::new(Mutex::new(state)),
            persistence_path: Some(Arc::new(path)),
        })
    }

    pub(crate) fn enqueue(&self, mut proposal: ChangeProposal) -> Result<ProposalView, AgentError> {
        let mut state = self
            .inner
            .lock()
            .map_err(|_| AgentError::ProposalLockPoisoned)?;
        let previous_next_id = state.next_id;
        loop {
            state.next_id = state.next_id.saturating_add(1);
            proposal.proposal_id = format!("proposal-{:016x}", state.next_id);
            if !state.proposals.contains_key(&proposal.proposal_id) {
                break;
            }
            if state.next_id == u64::MAX {
                return Err(AgentError::InvalidProposal(
                    "proposal identifier space is exhausted".into(),
                ));
            }
        }
        let view = ProposalView::from(&proposal);
        state
            .proposals
            .insert(proposal.proposal_id.clone(), proposal.clone());
        if let Err(error) = self.persist(&state) {
            state.proposals.remove(&proposal.proposal_id);
            state.next_id = previous_next_id;
            return Err(error);
        }
        Ok(view)
    }

    pub fn list(&self, include_resolved: bool) -> Result<Vec<ProposalView>, AgentError> {
        let state = self
            .inner
            .lock()
            .map_err(|_| AgentError::ProposalLockPoisoned)?;
        Ok(state
            .proposals
            .values()
            .filter(|proposal| {
                include_resolved
                    || ProposalStatus::from(&proposal.disposition) == ProposalStatus::PendingReview
            })
            .map(ProposalView::from)
            .collect())
    }

    pub(crate) fn confirm_and_apply(
        &self,
        proposal_id: &str,
        confirmation: ExplicitConfirmation,
        sink: &dyn ConfirmedChangeSink,
    ) -> Result<ProposalView, AgentError> {
        let mut state = self
            .inner
            .lock()
            .map_err(|_| AgentError::ProposalLockPoisoned)?;
        let view = {
            let proposal = state
                .proposals
                .get_mut(proposal_id)
                .ok_or_else(|| AgentError::ProposalNotFound(proposal_id.to_owned()))?;
            if proposal.disposition != UserDisposition::PendingReview {
                return Err(AgentError::ProposalNotPending(proposal_id.to_owned()));
            }

            // The sink receives a clone carrying the explicit confirmation.
            // Holding the queue lock prevents concurrent double application.
            let mut confirmed = proposal.clone();
            confirmed.disposition = UserDisposition::Accepted;
            confirmed.confirmation = Some(confirmation.into_record());
            sink.apply_confirmed(&confirmed)
                .map_err(AgentError::ApplyFailed)?;
            *proposal = confirmed;
            ProposalView::from(&*proposal)
        };
        self.persist(&state)?;
        Ok(view)
    }

    fn persist(&self, state: &QueueState) -> Result<(), AgentError> {
        let Some(path) = &self.persistence_path else {
            return Ok(());
        };
        let parent = path
            .parent()
            .filter(|value| !value.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|source| AgentError::ProposalIo {
            path: parent.to_path_buf(),
            source,
        })?;
        let file = QueueFile {
            format_version: QUEUE_FORMAT_VERSION,
            next_id: state.next_id,
            proposals: state.proposals.clone(),
        };
        let bytes =
            serde_json::to_vec_pretty(&file).map_err(|source| AgentError::ProposalDecode {
                path: path.as_ref().clone(),
                source,
            })?;
        let temporary = temporary_path(path);
        let result = write_and_replace(&temporary, path, parent, &bytes);
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    let sequence = TEMP_FILE_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    name.push(format!(".{}.{sequence}.tmp", std::process::id()));
    path.with_file_name(name)
}

fn write_and_replace(
    temporary: &Path,
    destination: &Path,
    parent: &Path,
    bytes: &[u8],
) -> Result<(), AgentError> {
    let mut output = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(temporary)
        .map_err(|source| AgentError::ProposalIo {
            path: temporary.to_path_buf(),
            source,
        })?;
    output
        .write_all(bytes)
        .and_then(|()| output.write_all(b"\n"))
        .and_then(|()| output.sync_all())
        .map_err(|source| AgentError::ProposalIo {
            path: temporary.to_path_buf(),
            source,
        })?;
    #[cfg(not(windows))]
    let rename_result = fs::rename(temporary, destination);
    #[cfg(windows)]
    let rename_result = replace_write_through(temporary, destination, parent);
    rename_result.map_err(|source| AgentError::ProposalIo {
        path: destination.to_path_buf(),
        source,
    })?;
    sync_folder(parent).map_err(|source| AgentError::ProposalIo {
        path: parent.to_path_buf(),
        source,
    })?;
    Ok(())
}

#[cfg(windows)]
fn replace_write_through(source: &Path, destination: &Path, parent: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    fn wide_path(path: &Path) -> std::io::Result<Vec<u16>> {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(std::io::Error::new(
                ErrorKind::InvalidInput,
                "path contains NUL",
            ));
        }
        wide.push(0);
        Ok(wide)
    }
    fn name(path: &Path) -> std::io::Result<&std::ffi::OsStr> {
        path.file_name()
            .ok_or_else(|| std::io::Error::new(ErrorKind::InvalidInput, "path has no file name"))
    }
    let source_name = name(source)?;
    let destination_name = name(destination)?;
    // The parent exists and both files are children of it. On Windows,
    // canonicalize supplies extended-length syntax for the move paths.
    let parent = fs::canonicalize(parent)?;
    let source = wide_path(&parent.join(source_name))?;
    let destination = wide_path(&parent.join(destination_name))?;
    // Microsoft documents write-through as returning after the move reaches disk.
    // This does not establish survival across every storage or power failure.
    // SAFETY: Both paths are valid, NUL-terminated UTF-16 buffers for this call.
    let result = unsafe {
        MoveFileExW(
            source.as_ptr(),
            destination.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if result == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Sync the directory on Unix. Windows requests write-through in the move.
fn sync_folder(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        fs::File::open(dir)?.sync_all()
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
    }
}
