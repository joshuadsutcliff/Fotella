//! Off-UI-thread image loading for the gallery.
//!
//! The UI never decodes. It hands item indices to a [`Pipeline`], whose worker
//! threads call a [`Loader`] and send results back over a channel the iced
//! runtime drains as messages. Requests form a stack, so the rows the user
//! scrolled to most recently are decoded first, and a worker skips any item
//! that has left the relevance window by the time it reaches it. That keeps a
//! fast scrollbar drag from queueing thousands of decodes nobody will see.
//!
//! The decode itself is behind [`Loader`] so `grainfold-app` can supply it,
//! and so it can move to `grainfold-thumb` without touching this crate.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

use iced::futures::channel::mpsc::UnboundedSender;

/// Decoded RGBA8 pixels.
#[derive(Debug, Clone)]
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Turns a file into pixels no larger than `max_edge` on either side.
/// Called from worker threads, never from the UI thread.
pub trait Loader: Send + Sync + 'static {
    fn load(&self, path: &Path, max_edge: u32) -> Result<Decoded, String>;

    /// What the status bar and the camera box show for `path`: its pixel
    /// size from the file header and its camera fields, without a decode.
    /// The default knows nothing.
    fn info(&self, _path: &Path) -> PhotoInfo {
        PhotoInfo::default()
    }
}

/// One photo's facts read from its file, for the status bar and the Edit
/// screen's camera box.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhotoInfo {
    /// Pixel size, if the header could be read.
    pub dimensions: Option<(u32, u32)>,
    /// Camera fields as (label, value), in display order. `None` when the
    /// file carries no EXIF block; empty when it has one with none of the
    /// fields shown.
    pub camera: Option<Vec<(String, String)>>,
}

/// A worker's answer for one requested item.
#[derive(Debug, Clone)]
pub enum Loaded {
    Done(usize, Result<Decoded, String>),
    /// The item left the relevance window before a worker reached it. The UI
    /// should forget the request so it can be made again later.
    Skipped(usize),
}

struct Queue {
    stack: Vec<usize>,
    window: Range<usize>,
    shutdown: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

/// A fixed pool of decode threads fed from a most-recent-first stack.
pub struct Pipeline {
    shared: Arc<Shared>,
}

impl Pipeline {
    pub fn new(
        paths: Arc<[PathBuf]>,
        loader: Arc<dyn Loader>,
        max_edge: u32,
        workers: usize,
        tx: UnboundedSender<Loaded>,
    ) -> Pipeline {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                stack: Vec::new(),
                window: 0..0,
                shutdown: false,
            }),
            wake: Condvar::new(),
        });
        for n in 0..workers.max(1) {
            let (shared, paths, loader, tx) =
                (shared.clone(), paths.clone(), loader.clone(), tx.clone());
            std::thread::Builder::new()
                .name(format!("gf-load-{n}"))
                .spawn(move || work(&shared, &paths, &*loader, max_edge, &tx))
                .expect("spawn loader thread");
        }
        Pipeline { shared }
    }

    /// Queue `items` ahead of everything already queued, first item first,
    /// and make `window` the range still worth decoding.
    pub fn request(&self, items: &[usize], window: Range<usize>) {
        let mut q = self.shared.queue.lock().unwrap();
        q.window = window;
        q.stack.extend(items.iter().rev());
        drop(q);
        self.shared.wake.notify_all();
    }

    /// Requests still waiting for a worker.
    pub fn queued(&self) -> usize {
        self.shared.queue.lock().unwrap().stack.len()
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        self.shared.queue.lock().unwrap().shutdown = true;
        self.shared.wake.notify_all();
    }
}

fn work(
    shared: &Shared,
    paths: &[PathBuf],
    loader: &dyn Loader,
    max_edge: u32,
    tx: &UnboundedSender<Loaded>,
) {
    loop {
        let (index, relevant) = {
            let mut q = shared.queue.lock().unwrap();
            loop {
                if q.shutdown {
                    return;
                }
                if let Some(i) = q.stack.pop() {
                    break (i, q.window.contains(&i));
                }
                q = shared.wake.wait(q).unwrap();
            }
        };
        let msg = if relevant {
            Loaded::Done(index, loader.load(&paths[index], max_edge))
        } else {
            Loaded::Skipped(index)
        };
        if tx.unbounded_send(msg).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::futures::channel::mpsc;
    use iced::futures::StreamExt;
    use std::collections::BTreeSet;

    struct Fake;
    impl Loader for Fake {
        fn load(&self, path: &Path, max_edge: u32) -> Result<Decoded, String> {
            if path.to_str() == Some("bad") {
                return Err("corrupt".into());
            }
            Ok(Decoded {
                width: max_edge,
                height: 1,
                rgba: vec![0; max_edge as usize * 4],
            })
        }
    }

    fn paths(n: usize) -> Arc<[PathBuf]> {
        (0..n)
            .map(|i| {
                PathBuf::from(if i == 3 {
                    "bad".into()
                } else {
                    format!("p{i}")
                })
            })
            .collect()
    }

    fn collect(rx: &mut mpsc::UnboundedReceiver<Loaded>, n: usize) -> Vec<Loaded> {
        iced::futures::executor::block_on(async { rx.take(n).collect::<Vec<_>>().await })
    }

    #[test]
    fn every_request_gets_exactly_one_answer_and_errors_are_reported() {
        let (tx, mut rx) = mpsc::unbounded();
        let p = Pipeline::new(paths(20), Arc::new(Fake), 8, 4, tx);
        let items: Vec<usize> = (0..20).collect();
        p.request(&items, 0..20);
        let got = collect(&mut rx, 20);
        let mut seen = BTreeSet::new();
        let mut errors = 0;
        for l in got {
            match l {
                Loaded::Done(i, r) => {
                    assert!(seen.insert(i), "item {i} answered twice");
                    match r {
                        Ok(d) => assert_eq!(d.width, 8),
                        Err(_) => {
                            assert_eq!(i, 3);
                            errors += 1;
                        }
                    }
                }
                Loaded::Skipped(i) => panic!("item {i} skipped inside the window"),
            }
        }
        assert_eq!(seen.len(), 20);
        assert_eq!(errors, 1);
    }

    #[test]
    fn items_outside_the_window_are_skipped_not_decoded() {
        let (tx, mut rx) = mpsc::unbounded();
        // Queue before any worker exists so the window change is seen first.
        let p = Pipeline::new(paths(10), Arc::new(Fake), 8, 1, tx);
        {
            let mut q = p.shared.queue.lock().unwrap();
            q.stack.extend([0, 1, 2, 7, 8]);
            q.window = 7..10;
        }
        p.shared.wake.notify_all();
        let mut done = BTreeSet::new();
        let mut skipped = BTreeSet::new();
        for l in collect(&mut rx, 5) {
            match l {
                Loaded::Done(i, _) => done.insert(i),
                Loaded::Skipped(i) => skipped.insert(i),
            };
        }
        assert_eq!(done, BTreeSet::from([7, 8]));
        assert_eq!(skipped, BTreeSet::from([0, 1, 2]));
    }

    #[test]
    fn newest_request_is_served_first() {
        let (tx, mut rx) = mpsc::unbounded();
        let p = Pipeline::new(paths(10), Arc::new(Fake), 8, 1, tx);
        {
            let mut q = p.shared.queue.lock().unwrap();
            q.window = 0..10;
            // An older request for 0..3, then a newer one for 5, 6.
            q.stack.extend([2, 1, 0]);
            q.stack.extend([6, 5]);
        }
        p.shared.wake.notify_all();
        let order: Vec<usize> = collect(&mut rx, 5)
            .into_iter()
            .map(|l| match l {
                Loaded::Done(i, _) | Loaded::Skipped(i) => i,
            })
            .collect();
        assert_eq!(order, vec![5, 6, 0, 1, 2]);
    }
}
