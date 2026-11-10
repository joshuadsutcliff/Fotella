//! WI-07 real-printer smoke driver. Ignored by default: it submits real jobs.
//!
//! `scripts/print-smoke.sh` and `scripts/print-smoke.ps1` run it with
//! `FOTELLA_SMOKE_PRINTER=<queue>` and then read the queue's own record of
//! each job. It prints a generated sample photo and a two-photo collage
//! through the production output worker, the same path the print modal uses,
//! and prints one `PRINT_SMOKE` line per job for the script to parse.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use fotella_app::output_worker::OutputWorker;
use fotella_core::MemoryGovernor;
use fotella_print::collage::CollageMode;
use fotella_print::layout::{PaperSize, PrintTemplate};
use fotella_ui::collage_view::collage_spec;
use fotella_ui::print_view::{
    spool_request, template_spec, OutputContent, OutputJobId, OutputJobView, OutputOutcome,
    OutputRequest, OutputSurface, OutputTarget,
};

const BUDGET: u64 = 1 << 30;
const WAIT: Duration = Duration::from_secs(30 * 60);

/// A sample photo: a smooth gradient with a coloured frame, so a print shows
/// at a glance that the whole page came out.
fn sample(dir: &Path, name: &str, tint: [u8; 3]) -> PathBuf {
    let path = dir.join(name);
    let (w, h) = (1800u32, 1200u32);
    image::RgbImage::from_fn(w, h, |x, y| {
        if x < 24 || y < 24 || x >= w - 24 || y >= h - 24 {
            return image::Rgb(tint);
        }
        let r = (x * 255 / w) as u8;
        let g = (y * 255 / h) as u8;
        image::Rgb([r, g, 255 - r / 2])
    })
    .save_with_format(&path, image::ImageFormat::Png)
    .unwrap();
    path
}

fn terminal(worker: &OutputWorker, id: OutputJobId) -> OutputJobView {
    let until = Instant::now() + WAIT;
    loop {
        if let Some(v) = worker.jobs().into_iter().find(|v| v.id == id) {
            if v.outcome.is_some() {
                return v;
            }
        }
        assert!(Instant::now() < until, "job {id:?} did not finish");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "submits real print jobs; run through scripts/print-smoke.sh or .ps1"]
fn print_smoke_sample_photo_and_collage() {
    // A blanket `--ignored` run without a queue skips, and prints nothing.
    let Ok(queue) = std::env::var("FOTELLA_SMOKE_PRINTER") else {
        println!("PRINT_SMOKE skipped: FOTELLA_SMOKE_PRINTER is not set");
        return;
    };
    let dir = std::env::temp_dir().join(format!("fotella-print-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let photos = vec![
        sample(&dir, "sample-a.png", [200, 30, 30]),
        sample(&dir, "sample-b.png", [30, 30, 200]),
    ];
    let journal = dir.join("library");
    let worker = OutputWorker::production(&journal, MemoryGovernor::new(BUDGET).unwrap());
    assert!(
        worker.journal_error().is_none(),
        "{:?}",
        worker.journal_error()
    );

    let photo = spool_request(
        template_spec(PrintTemplate::Single, PaperSize::Letter, 300, 1),
        &photos[..1],
        &queue,
    );
    let mut collage = spool_request(
        template_spec(PrintTemplate::Single, PaperSize::Letter, 300, 2),
        &photos,
        &queue,
    );
    collage.content = OutputContent::Collage(collage_spec(
        CollageMode::Grid { rows: 1, cols: 2 },
        PaperSize::Letter,
        300,
        2,
    ));
    let requests: [(&str, OutputRequest); 2] = [("photo", photo), ("collage", collage)];

    let mut failed = Vec::new();
    for (kind, request) in requests {
        assert!(matches!(request.target, OutputTarget::PrintSpool { .. }));
        let id = worker.enqueue(request).unwrap();
        let v = terminal(&worker, id);
        match &v.outcome {
            Some(OutputOutcome::Spooled {
                queue,
                job_id,
                nonce,
            }) => println!(
                "PRINT_SMOKE kind={kind} queue={queue} job={job_id} nonce={nonce} state={}",
                v.state
            ),
            other => {
                println!(
                    "PRINT_SMOKE kind={kind} queue={queue} job=none state={} outcome={other:?}",
                    v.state
                );
                failed.push(kind);
            }
        }
    }
    drop(worker);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(failed.is_empty(), "not spooled: {failed:?}");
}
