use std::{
    fs,
    path::Path,
    sync::{Arc, Mutex},
    time::UNIX_EPOCH,
};

use grainfold_catalog::CatalogIndex;

use crate::{AgentError, AssetRecord};

/// Thread-safe, read-only view over the rebuildable catalog index.
///
/// `CatalogIndex` owns one SQLite connection. The mutex serializes its short
/// read queries and lets the MCP server be cloned by the async runtime without
/// exposing the connection itself.
#[derive(Clone)]
pub struct CatalogReadModel {
    index: Arc<Mutex<CatalogIndex>>,
}

impl CatalogReadModel {
    pub fn new(index: CatalogIndex) -> Self {
        Self {
            index: Arc::new(Mutex::new(index)),
        }
    }

    pub fn count(&self) -> Result<u64, AgentError> {
        self.index
            .lock()
            .map_err(|_| AgentError::CatalogLockPoisoned)?
            .count()
            .map_err(AgentError::Catalog)
    }

    pub fn all_assets(&self) -> Result<Vec<AssetRecord>, AgentError> {
        let paths = self
            .index
            .lock()
            .map_err(|_| AgentError::CatalogLockPoisoned)?
            .all_paths()
            .map_err(AgentError::Catalog)?;
        Ok(paths.into_iter().map(AssetRecord::from_path).collect())
    }

    pub fn asset(&self, asset_id: &str) -> Result<Option<AssetRecord>, AgentError> {
        Ok(self
            .all_assets()?
            .into_iter()
            .find(|asset| asset.asset_id == asset_id))
    }
}

impl AssetRecord {
    fn from_path(path: String) -> Self {
        let source = Path::new(&path);
        let extension = source
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let (size, modified_unix_ms) = match fs::metadata(source) {
            Ok(metadata) => {
                let modified = metadata
                    .modified()
                    .ok()
                    .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
                    .map(|value| value.as_millis().min(u64::MAX as u128) as u64);
                (Some(metadata.len()), modified)
            }
            Err(_) => (None, None),
        };
        let revision = asset_revision(size, modified_unix_ms);

        Self {
            asset_id: path.clone(),
            path,
            extension,
            size,
            modified_unix_ms,
            revision,
        }
    }
}

fn asset_revision(size: Option<u64>, modified_unix_ms: Option<u64>) -> u64 {
    // Fixed FNV-1a makes the opaque revision stable across processes. A missing
    // file still has revision zero, which lets an index entry remain readable
    // while preventing a caller from mistaking unavailable stat data for fresh.
    match (size, modified_unix_ms) {
        (Some(size), Some(modified)) => {
            let mut hash = 0xcbf2_9ce4_8422_2325_u64;
            for byte in size.to_le_bytes().into_iter().chain(modified.to_le_bytes()) {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            hash
        }
        _ => 0,
    }
}
