//! P6A-I0c: `decode_source_file_admitted` draws from the permit and takes no
//! job guard.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use fotella_core::cancel::{AdmissionMode, AdmissionRequest};
use fotella_core::{CancelToken, MemoryGovernor, MemoryKind};
use fotella_image::source::{decode_source_file_admitted, decode_source_file_governed};
use fotella_image::ImageError;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct Temp(PathBuf);

impl Temp {
    fn png(name: &str) -> Temp {
        // One directory per Temp: a shared directory is removed by whichever
        // test drops first, while another is between create_dir_all and save.
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "fotella-admitted-decode-{}-{id}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        let mut img = image::RgbaImage::new(64, 48);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgba([(x * 4) as u8, (y * 5) as u8, 90, 255]);
        }
        img.save(&path).unwrap();
        Temp(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_dir(self.0.parent().unwrap());
    }
}

fn request(peak_bytes: u64, mode: AdmissionMode) -> AdmissionRequest {
    AdmissionRequest { peak_bytes, mode }
}

#[test]
fn admission_decode_draws_from_the_permit_and_not_twice_from_the_parent() {
    let file = Temp::png("draw.png");
    let governor = MemoryGovernor::new(8 << 20).unwrap();
    let permit = governor
        .admit(request(1 << 20, AdmissionMode::Shared), &CancelToken::new())
        .unwrap();
    let source = decode_source_file_admitted(&file.0, &permit).unwrap();
    // The decode's lease is in the reservation; the parent still shows
    // exactly the one reserved lease.
    assert_eq!(governor.snapshot().active_bytes, 1 << 20);
    assert_eq!(governor.active_bytes_for(MemoryKind::Decode), 0);
    let held = permit.governor().snapshot().active_bytes;
    assert!(held > 0 && held <= 1 << 20, "{held}");
    assert_eq!(source.leased_bytes(), held);
    drop(permit);
    // The raster outlives the permit and stays accounted on the parent.
    assert_eq!(governor.snapshot().active_bytes, held);
    drop(source);
    assert_eq!(governor.snapshot().active_bytes, 0);
    assert!(governor.snapshot().is_settled());
}

#[test]
fn admission_decode_past_the_reservation_is_a_memory_refusal() {
    let file = Temp::png("small.png");
    let governor = MemoryGovernor::new(8 << 20).unwrap();
    let permit = governor
        .admit(request(1024, AdmissionMode::Shared), &CancelToken::new())
        .unwrap();
    let refused = decode_source_file_admitted(&file.0, &permit);
    assert!(
        matches!(refused, Err(ImageError::Memory { .. })),
        "{refused:?}"
    );
    // No silent draw on the parent's free bytes.
    assert_eq!(governor.snapshot().active_bytes, 1024);
}

/// With an exclusive job running and another queued, an admitted decode on
/// another thread still finishes: it takes no job guard. The governed decode
/// on the same footing waits for the gate.
#[test]
fn admission_decode_takes_no_job_guard() {
    let file = Temp::png("gate.png");
    let governor = MemoryGovernor::new(8 << 20).unwrap();
    let cancel = CancelToken::new();
    let shared = governor
        .admit(request(1 << 20, AdmissionMode::Shared), &cancel)
        .unwrap();
    let exclusive = governor
        .admit(request(1 << 20, AdmissionMode::Exclusive), &cancel)
        .unwrap();
    // An exclusive waiter is queued behind the running exclusive job.
    let queued = {
        let governor = governor.clone();
        std::thread::spawn(move || {
            drop(
                governor
                    .admit(
                        request(1 << 20, AdmissionMode::Exclusive),
                        &CancelToken::new(),
                    )
                    .unwrap(),
            )
        })
    };
    let end = std::time::Instant::now() + Duration::from_secs(3);
    while !governor.exclusive_waiting() {
        assert!(std::time::Instant::now() < end);
        std::thread::sleep(Duration::from_millis(2));
    }

    let (tx, rx) = mpsc::channel();
    let path = file.0.clone();
    std::thread::spawn(move || {
        let outcome = decode_source_file_admitted(&path, &shared).map(|_| ());
        let _ = tx.send(outcome);
    });
    let outcome = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the admitted decode must not wait for the gate");
    assert!(outcome.is_ok(), "{outcome:?}");

    // The governed decode, on its own thread, waits for the gate.
    let (tx, rx) = mpsc::channel();
    let path = file.0.clone();
    let governed_governor = governor.clone();
    std::thread::spawn(move || {
        let outcome = decode_source_file_governed(&path, &governed_governor).map(|_| ());
        let _ = tx.send(outcome);
    });
    assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());
    drop(exclusive);
    queued.join().unwrap();
    let outcome = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("the governed decode runs once the gate frees");
    assert!(outcome.is_ok(), "{outcome:?}");
}
