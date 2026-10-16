use std::sync::{Arc, Mutex};

use arc_swap::ArcSwap;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{ContentDigest, ModelIdentity};

/// One immutable embedding index generation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct IndexGeneration<T> {
    pub generation: u64,
    pub model: ModelIdentity,
    pub weight_digest: ContentDigest,
    pub dimensions: usize,
    pub built_at_unix_ms: u64,
    pub entries: T,
}

/// Lock-free reader access with serialized, atomic generation replacement.
pub struct AtomicIndex<T> {
    current: ArcSwap<IndexGeneration<T>>,
    writer: Mutex<()>,
}

impl<T> AtomicIndex<T> {
    pub fn new(initial: IndexGeneration<T>) -> Self {
        Self {
            current: ArcSwap::from_pointee(initial),
            writer: Mutex::new(()),
        }
    }

    /// Loads one internally consistent generation and pins it for the caller.
    pub fn load(&self) -> Arc<IndexGeneration<T>> {
        self.current.load_full()
    }

    /// Replaces the visible generation in one atomic pointer operation.
    pub fn swap(
        &self,
        next: IndexGeneration<T>,
    ) -> Result<Arc<IndexGeneration<T>>, IndexSwapError> {
        let _writer = self
            .writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let current = self.current.load_full();
        if next.generation <= current.generation {
            return Err(IndexSwapError::NonIncreasingGeneration {
                current: current.generation,
                proposed: next.generation,
            });
        }
        Ok(self.current.swap(Arc::new(next)))
    }
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum IndexSwapError {
    #[error("index generation must increase: current {current}, proposed {proposed}")]
    NonIncreasingGeneration { current: u64, proposed: u64 },
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Barrier,
    };
    use std::thread;

    use super::*;

    fn generation(id: u64) -> IndexGeneration<Vec<u64>> {
        IndexGeneration {
            generation: id,
            model: ModelIdentity {
                provider: "local".into(),
                family: "embedding-test".into(),
                version: "1".into(),
            },
            weight_digest: ContentDigest::sha256(format!("digest-{id}")),
            dimensions: 4,
            built_at_unix_ms: id,
            entries: vec![id; 2_048],
        }
    }

    #[test]
    fn generation_swap_is_atomic_for_concurrent_readers() {
        const READERS: usize = 4;
        const SWAPS: u64 = 200;
        let index = Arc::new(AtomicIndex::new(generation(0)));
        let start = Arc::new(Barrier::new(READERS + 1));
        let finished = Arc::new(AtomicBool::new(false));

        let readers: Vec<_> = (0..READERS)
            .map(|_| {
                let index = Arc::clone(&index);
                let start = Arc::clone(&start);
                let finished = Arc::clone(&finished);
                thread::spawn(move || {
                    start.wait();
                    let mut reads = 0;
                    while !finished.load(Ordering::Acquire) || reads < 1_000 {
                        let snapshot = index.load();
                        assert!(
                            snapshot
                                .entries
                                .iter()
                                .all(|value| *value == snapshot.generation),
                            "reader observed a torn generation"
                        );
                        reads += 1;
                    }
                    reads
                })
            })
            .collect();

        start.wait();
        let pinned_old = index.load();
        for id in 1..=SWAPS {
            index.swap(generation(id)).unwrap();
        }
        finished.store(true, Ordering::Release);

        for reader in readers {
            assert!(reader.join().unwrap() >= 1_000);
        }
        assert_eq!(pinned_old.generation, 0);
        assert!(pinned_old.entries.iter().all(|value| *value == 0));
        assert_eq!(index.load().generation, SWAPS);
    }

    #[test]
    fn generation_numbers_must_increase() {
        let index = AtomicIndex::new(generation(5));
        assert_eq!(
            index.swap(generation(5)).unwrap_err(),
            IndexSwapError::NonIncreasingGeneration {
                current: 5,
                proposed: 5,
            }
        );
    }
}
