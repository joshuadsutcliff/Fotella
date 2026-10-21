//! `fotella-raw-worker`: decodes one RAW file with rawler in its own process.
//!
//! Usage: `fotella-raw-worker decode <src> <out> <max_samples>`. On success the
//! frame is written to `<out>` and the exit status is 0. A decode or contract
//! error prints one line to stderr and exits 2, as does bad usage. Any other
//! status (a panic is 101, an abort is a signal) is a crash from the parent's
//! point of view.
//!
//! The `probe` subcommands let tests prove containment against the real worker
//! executable. They are inert unless `FOTELLA_RAW_WORKER_PROBES=1` is set.

use std::io::{BufWriter, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use fotella_image::raw::wire::write_frame;
use fotella_image::raw::{RawDecoder, RawlerDecoder};

fn fail(message: impl std::fmt::Display) -> ExitCode {
    eprintln!("{message}");
    ExitCode::from(2)
}

fn decode(src: &str, out: &str) -> ExitCode {
    let frame = match RawlerDecoder.decode(Path::new(src)) {
        Ok(f) => f,
        Err(e) => return fail(e),
    };
    let written = std::fs::File::create(out).and_then(|file| {
        let mut w = BufWriter::new(file);
        write_frame(&mut w, &frame)?;
        w.flush()
    });
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(format!("writing {out}: {e}")),
    }
}

fn probe(args: &[String]) -> ExitCode {
    if std::env::var("FOTELLA_RAW_WORKER_PROBES").as_deref() != Ok("1") {
        return fail("probes are disabled");
    }
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["panic"] => panic!("intentional containment probe"),
        ["hang"] => loop {
            std::thread::sleep(Duration::from_millis(100));
        },
        ["allocate", mib] => {
            let Ok(mib) = mib.parse::<usize>() else {
                return fail("allocate needs a size in MiB");
            };
            let mut v = vec![0u8; mib << 20];
            // Touch one byte per page so the pages become resident.
            for i in (0..v.len()).step_by(4096) {
                v[i] = 1;
            }
            let v = std::hint::black_box(v);
            std::thread::sleep(Duration::from_secs(30));
            std::hint::black_box(&v);
            ExitCode::SUCCESS
        }
        ["abort"] => std::process::abort(),
        _ => fail("unknown probe"),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("decode") if args.len() == 4 => {
            // max_samples is validated for shape; the parent enforces it when
            // reading the frame back.
            if args[3].parse::<u64>().is_err() {
                return fail("max_samples must be an integer");
            }
            decode(&args[1], &args[2])
        }
        Some("probe") => probe(&args[1..]),
        _ => fail("usage: fotella-raw-worker decode <src> <out> <max_samples>"),
    }
}
