#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]
//! `fotella-raw-worker`: decodes one RAW file with rawler in its own process.
//!
//! Usage: `fotella-raw-worker decode <src> <out> <max_samples>`. On success the
//! frame is written to `<out>` and the exit status is 0. A decode or contract
//! error prints one line to stderr and exits 2, as does bad usage. Any other
//! status (a panic is 101, an abort is a signal) is a crash from the parent's
//! point of view.
//!
//! `fotella-raw-worker version` prints [`fotella_image::RAW_WORKER_HANDSHAKE`]
//! and exits 0. The app asks for it at startup.
//!
//! The `probe` subcommands let tests prove containment against the real worker
//! executable and measure rawler's pixel-free metadata path. They are inert
//! unless `FOTELLA_RAW_WORKER_PROBES=1` is set.

use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use fotella_image::raw::rawler_adapter::{decode_source, probe_source};
use fotella_image::raw::wire::write_frame;
use fotella_image::raw::{RawDecoder, RawlerDecoder};
use rawler::rawimage::{RawImageData, RawPhotometricInterpretation};
use rawler::rawsource::RawSource;

#[path = "../peak_rss.rs"]
mod peak_rss;

#[cfg(target_os = "macos")]
fn peak_footprint_bytes() -> Result<u64, String> {
    // Darwin's rusage_info_v4 contains a UUID followed by 35 u64 fields;
    // field 28 is ri_lifetime_max_phys_footprint (sys/resource.h).
    #[repr(C)]
    struct Info {
        uuid: [u8; 16],
        fields: [u64; 35],
    }
    #[link(name = "proc")]
    extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut Info) -> i32;
    }
    let mut info = Info {
        uuid: [0; 16],
        fields: [0; 35],
    };
    // SAFETY: the buffer matches Darwin's rusage_info_v4 and remains writable.
    if unsafe { proc_pid_rusage(std::process::id() as i32, 4, &mut info) } != 0 {
        return Err(format!(
            "proc_pid_rusage: {}",
            std::io::Error::last_os_error()
        ));
    }
    if info.fields[28] == 0 {
        return Err("empty peak physical footprint".into());
    }
    Ok(info.fields[28])
}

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

fn decode_managed(src: &str, out: &str, max_samples: u64) -> ExitCode {
    let path = Path::new(src);
    let source = match catch_unwind(AssertUnwindSafe(|| RawSource::new(path))) {
        Ok(Ok(source)) => source,
        Ok(Err(error)) => return fail(format!("opening {src}: {error}")),
        Err(_) => return fail("rawler panicked opening source"),
    };
    let probe = match catch_unwind(AssertUnwindSafe(|| probe_source(&source, path))) {
        Ok(Ok(probe)) => probe,
        Ok(Err(error)) => return fail(error),
        Err(_) => return fail("rawler panicked probing source"),
    };
    if probe.sample_count > max_samples {
        return fail(format!(
            "probe sample count {} exceeds limit {max_samples}",
            probe.sample_count
        ));
    }
    println!("{}", probe.wire_line());
    if let Err(error) = std::io::stdout().flush() {
        return fail(format!("writing probe record: {error}"));
    }

    let mut authorization = String::new();
    let mut input = BufReader::new(std::io::stdin().take(32));
    if let Err(error) = input.read_line(&mut authorization) {
        return fail(format!("reading decode authorization: {error}"));
    }
    if authorization.trim_end() != "AUTHORIZE" {
        return fail("decode was not authorized");
    }

    let frame = match decode_source(&source, path) {
        Ok(frame) => frame,
        Err(error) => return fail(error),
    };
    let same_shape = frame.width == probe.width
        && frame.height == probe.height
        && frame.channels == probe.channels
        && frame.pixels.len() as u64 == probe.sample_count;
    if !same_shape {
        return fail("full decode shape differs from authorized probe");
    }
    let written = std::fs::File::create(out).and_then(|file| {
        let mut writer = BufWriter::new(file);
        write_frame(&mut writer, &frame)?;
        writer.flush()
    });
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(format!("writing {out}: {error}")),
    }
}

fn json_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn decode_dummy_probe(src: &str) -> ExitCode {
    let path = Path::new(src);
    let result = catch_unwind(AssertUnwindSafe(|| {
        let source = RawSource::new(path).map_err(|error| format!("opening {src}: {error}"))?;
        let decoder = rawler::get_decoder(&source).map_err(|error| error.to_string())?;
        let decoder_identity = format!("{:?}", decoder.format_hint());
        let image = rawler::decode_dummy(&source).map_err(|error| error.to_string())?;
        let layout = match image.photometric {
            RawPhotometricInterpretation::Cfa(_) => "Cfa",
            RawPhotometricInterpretation::LinearRaw => "LinearRaw",
            RawPhotometricInterpretation::BlackIsZero => "BlackIsZero",
        };
        let storage_kind = match image.data {
            RawImageData::Integer(_) => "U16",
            RawImageData::Float(_) => "F32",
        };
        Ok::<_, String>(format!(
            concat!(
                "{{\"width\":{},\"height\":{},\"channels\":{},",
                "\"photometric_layout\":{},\"declared_bits\":{},",
                "\"storage_kind\":{},\"decoder_identity\":{}}}"
            ),
            image.width,
            image.height,
            image.cpp,
            json_string(layout),
            image.bps,
            json_string(storage_kind),
            json_string(&decoder_identity)
        ))
    }));
    match result {
        Ok(Ok(record)) => {
            println!("{record}");
            ExitCode::SUCCESS
        }
        Ok(Err(error)) => fail(error),
        Err(_) => fail("rawler panicked"),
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
        ["rss"] => ExitCode::SUCCESS,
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
        ["decode-dummy", src] => decode_dummy_probe(src),
        ["abort"] => std::process::abort(),
        _ => fail("unknown probe"),
    }
}

fn main() -> ExitCode {
    // The parent discards the worker's stderr on most crash exits, so a
    // panic's message goes to the worker's own log file too. A contained
    // rawler panic is logged as well; `std::process::abort` is not a panic
    // and leaves no record.
    let _ = fotella_core::panic_log::install("fotella-raw-worker");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let status = match args.first().map(String::as_str) {
        Some("decode") if args.len() == 4 => {
            // max_samples is validated for shape; the parent enforces it when
            // reading the frame back.
            if args[3].parse::<u64>().is_err() {
                return fail("max_samples must be an integer");
            }
            decode(&args[1], &args[2])
        }
        Some("decode-managed") if args.len() == 4 => {
            let Ok(max_samples) = args[3].parse::<u64>() else {
                return fail("max_samples must be an integer");
            };
            decode_managed(&args[1], &args[2], max_samples)
        }
        Some("probe") => probe(&args[1..]),
        // WI-34: the app's startup handshake.
        Some("version") if args.len() == 1 => {
            println!("{}", fotella_image::RAW_WORKER_HANDSHAKE);
            ExitCode::SUCCESS
        }
        _ => fail(
            "usage: fotella-raw-worker decode|decode-managed <src> <out> <max_samples>, or version",
        ),
    };
    // The example opts in. Ordinary worker protocols and stderr remain unchanged.
    if std::env::var("FOTELLA_RAW_WORKER_REPORT_RSS").as_deref() == Ok("1") {
        match peak_rss::peak_rss_bytes() {
            Ok(rss) => eprintln!("FOTELLA_PEAK_RSS_BYTES={rss}"),
            Err(error) => return fail(format!("cannot measure worker peak RSS: {error}")),
        }
        #[cfg(target_os = "macos")]
        match peak_footprint_bytes() {
            Ok(footprint) => eprintln!("FOTELLA_PEAK_FOOTPRINT_BYTES={footprint}"),
            Err(error) => return fail(format!("cannot measure worker peak footprint: {error}")),
        }
    }
    status
}
