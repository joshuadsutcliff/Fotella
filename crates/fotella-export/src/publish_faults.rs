//! Publisher fault rows, run through the export paths.
//!
//! Every row runs on all four routes (`export_rgba`, `export_rgba_with_report`,
//! `export_linear`, `export_tiled`) in both PNG and JPEG. `on_every_path` is the
//! one place a row gets its cases, and it asserts that it ran all eight, so a
//! row cannot silently cover one route. Hooks reach the publisher through
//! `with_publish_faults`, because the public signatures carry none.

use super::*;

use std::cell::{Cell, RefCell};
use std::io::Cursor;
use std::time::Instant;

use fotella_core::durable::{
    is_output_staging_name, publish_new_verified_with, sweep_output_stages, with_publish_faults,
    PublishCheckpoint, PublishFault, PublishHooks, SweepReport, WriteFault, RENAME_SHARING_RETRIES,
};

use PublishCheckpoint as Cp;

const W: u32 = 16;
const H: u32 = 16;
const SENTINEL: &[u8] = b"DO_NOT_CLOBBER";

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("fotella-export-faults-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create test directory");
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Rgba,
    Report,
    Linear,
    Tiled,
}

const ROUTES: [Route; 4] = [Route::Rgba, Route::Report, Route::Linear, Route::Tiled];
const FORMATS: [ExportFormat; 2] = [ExportFormat::Png, ExportFormat::Jpeg];

fn route_name(s: &str) -> Route {
    ROUTES
        .into_iter()
        .find(|r| format!("{r:?}") == s)
        .expect("route name")
}

fn format_name(s: &str) -> ExportFormat {
    FORMATS
        .into_iter()
        .find(|f| format!("{f:?}") == s)
        .expect("format name")
}

fn ext(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Png => "png",
        ExportFormat::Jpeg => "jpg",
    }
}

/// Everything an export needs, built once per row.
struct Fixture {
    _own: Option<TempDir>,
    source: PathBuf,
    rgba: Vec<u8>,
    linear: LinearImage,
    tiled: TiledImage,
    governor: MemoryGovernor,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new();
        let source = dir.0.join("source.png");
        let (_, _, rgba) = pixels();
        export_rgba(W, H, &rgba, ExportFormat::Png, &source).unwrap();
        Self::with_source(source, Some(dir))
    }

    fn with_source(source: PathBuf, own: Option<TempDir>) -> Self {
        let (_, _, rgba) = pixels();
        let linear_px: Vec<[f32; 4]> = (0..W * H)
            .map(|i| [(i % W) as f32 / 15.0, (i / W) as f32 / 15.0, 0.5, 1.0])
            .collect();
        let linear = LinearImage::from_linear_rgba(W, H, linear_px).unwrap();
        let governor = MemoryGovernor::new(1 << 30).unwrap();
        let tiled = TiledImage::from_linear(&linear, 8, 2, &governor).unwrap();
        Self {
            _own: own,
            source,
            rgba,
            linear,
            tiled,
            governor,
        }
    }
}

fn pixels() -> (u32, u32, Vec<u8>) {
    let rgba = (0..W * H)
        .flat_map(|i| [(i % W * 16) as u8, (i / W * 16) as u8, 128, 255])
        .collect();
    (W, H, rgba)
}

fn export(
    fx: &Fixture,
    route: Route,
    format: ExportFormat,
    dest: &Path,
) -> Result<ColourRecord, ExportError> {
    let strip = || MetadataPolicy::Strip(&fx.source);
    match route {
        Route::Rgba => export_rgba(W, H, &fx.rgba, format, dest),
        Route::Report => export_rgba_with_report(W, H, &fx.rgba, format, dest, strip()),
        Route::Linear => export_linear(
            &fx.linear,
            &SourceColour::AssumedSrgb,
            format,
            dest,
            strip(),
            &fx.governor,
        ),
        Route::Tiled => export_tiled(
            &fx.tiled,
            &SourceColour::AssumedSrgb,
            format,
            dest,
            strip(),
            &fx.governor,
        ),
    }
}

/// One route and format in a fresh folder.
struct Case<'a> {
    fx: &'a Fixture,
    route: Route,
    format: ExportFormat,
    dir: &'a Path,
    dest: PathBuf,
}

impl Case<'_> {
    fn label(&self) -> String {
        format!("{:?}/{:?}", self.route, self.format)
    }

    fn run(&self, hooks: PublishHooks<'static>) -> Result<ColourRecord, ExportError> {
        with_publish_faults(hooks, || {
            export(self.fx, self.route, self.format, &self.dest)
        })
    }

    fn run_plain(&self) -> Result<ColourRecord, ExportError> {
        export(self.fx, self.route, self.format, &self.dest)
    }

    /// The folder holds no stage, and `dest` is absent or holds `racer` exactly.
    fn assert_clean(&self, racer: Option<&[u8]>) {
        let label = self.label();
        for entry in std::fs::read_dir(self.dir).unwrap() {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            assert!(
                !name.ends_with(".part") && !is_output_staging_name(&name),
                "{label}: a stage remains: {name}"
            );
        }
        match racer {
            Some(bytes) => assert_eq!(
                std::fs::read(&self.dest).unwrap(),
                bytes,
                "{label}: the racer's bytes changed"
            ),
            None => assert!(
                std::fs::symlink_metadata(&self.dest).is_err(),
                "{label}: the destination exists"
            ),
        }
    }

    fn assert_complete(&self) -> Vec<u8> {
        let bytes = std::fs::read(&self.dest).unwrap();
        let r = match self.format {
            ExportFormat::Png => validate_png(&mut Cursor::new(&bytes), W, H),
            ExportFormat::Jpeg => validate_jpeg(&mut Cursor::new(&bytes), W, H),
        };
        assert!(r.is_ok(), "{}: incomplete file: {r:?}", self.label());
        bytes
    }
}

/// Run `body` once for each route and format. Fails if it ran fewer than all.
fn on_every_path(row: &str, mut body: impl FnMut(&Case<'_>)) {
    let fx = Fixture::new();
    let mut ran = Vec::new();
    for route in ROUTES {
        for format in FORMATS {
            let tmp = TempDir::new();
            let case = Case {
                fx: &fx,
                route,
                format,
                dir: &tmp.0,
                dest: tmp.0.join(format!("out.{}", ext(format))),
            };
            body(&case);
            ran.push(case.label());
        }
    }
    assert_eq!(ran.len(), ROUTES.len() * FORMATS.len(), "{row}: {ran:?}");
}

fn at<'a>(f: impl FnMut(Cp, &Path) -> Option<PublishFault> + 'a) -> PublishHooks<'a> {
    PublishHooks {
        at: Box::new(f),
        ..PublishHooks::none()
    }
}

fn fault_at<'a>(cp: Cp, fault: PublishFault) -> PublishHooks<'a> {
    at(move |c, _| (c == cp).then_some(fault))
}

// ---------------------------------------------------------------------------
// Rows 1 and 2: the destination.
// ---------------------------------------------------------------------------

#[test]
fn row1_destination_race_at_the_rename() {
    on_every_path("row1", |c| {
        let dest = c.dest.clone();
        let hooks = at(move |cp, _| {
            if cp == Cp::BeforeRename {
                std::fs::write(&dest, SENTINEL).unwrap();
            }
            None
        });
        let err = c.run(hooks).unwrap_err();
        assert!(
            matches!(&err, ExportError::DestinationExists { path } if *path == c.dest),
            "{}: {err:?}",
            c.label()
        );
        c.assert_clean(Some(SENTINEL));
    });
}

#[test]
fn row2_destination_existing_before_the_call() {
    on_every_path("row2", |c| {
        std::fs::write(&c.dest, SENTINEL).unwrap();
        let fired = std::rc::Rc::new(Cell::new(0u32));
        let fired_hook = std::rc::Rc::clone(&fired);
        let err = c
            .run(at(move |_, _| {
                fired_hook.set(fired_hook.get() + 1);
                None
            }))
            .unwrap_err();
        assert!(
            matches!(&err, ExportError::DestinationExists { path } if *path == c.dest),
            "{}: {err:?}",
            c.label()
        );
        assert_eq!(fired.get(), 0, "{}: a stage was made", c.label());
        c.assert_clean(Some(SENTINEL));
    });
}

// ---------------------------------------------------------------------------
// Row 3 and 4: write faults.
// ---------------------------------------------------------------------------

#[test]
fn row3_write_failure_on_the_first_write() {
    on_every_path("row3a", |c| {
        let hooks = PublishHooks {
            write: Box::new(|_| WriteFault::Fail(std::io::ErrorKind::Other)),
            ..PublishHooks::none()
        };
        let err = c.run(hooks).unwrap_err();
        assert!(
            matches!(&err, ExportError::Io { path, .. } if *path == c.dest),
            "{}: {err:?}",
            c.label()
        );
        c.assert_clean(None);
    });
}

#[test]
fn row3_write_failure_after_some_bytes_were_accepted() {
    on_every_path("row3b", |c| {
        let calls = std::rc::Rc::new(Cell::new(0u32));
        let calls_hook = std::rc::Rc::clone(&calls);
        let hooks = PublishHooks {
            write: Box::new(move |_| {
                calls_hook.set(calls_hook.get() + 1);
                // The first call accepts 10 bytes at most, every later one fails.
                if calls_hook.get() == 1 {
                    WriteFault::Short(10)
                } else {
                    WriteFault::Fail(std::io::ErrorKind::Other)
                }
            }),
            ..PublishHooks::none()
        };
        let err = c.run(hooks).unwrap_err();
        assert!(calls.get() >= 2, "{}: no second write", c.label());
        assert!(
            matches!(&err, ExportError::Io { path, .. } if *path == c.dest),
            "{}: {err:?}",
            c.label()
        );
        c.assert_clean(None);
    });
}

#[test]
fn row4_short_writes_give_identical_bytes() {
    on_every_path("row4", |c| {
        let reference_dir = TempDir::new();
        let reference = Case {
            fx: c.fx,
            route: c.route,
            format: c.format,
            dir: &reference_dir.0,
            dest: reference_dir.0.join("ref"),
        };
        reference.run_plain().unwrap();
        let want = std::fs::read(&reference.dest).unwrap();
        for n in [1usize, 2, 7, 4096] {
            let _ = std::fs::remove_file(&c.dest);
            let hooks = PublishHooks {
                write: Box::new(move |_| WriteFault::Short(n)),
                ..PublishHooks::none()
            };
            let record = c
                .run(hooks)
                .unwrap_or_else(|e| panic!("{} short {n}: {e:?}", c.label()));
            assert_eq!(record.durability, Durability::Confirmed);
            assert_eq!(
                std::fs::read(&c.dest).unwrap(),
                want,
                "{} short {n}",
                c.label()
            );
            c.assert_clean(Some(&want));
        }
    });
}

// ---------------------------------------------------------------------------
// Rows 5 to 8: flush, verify and validate faults.
// ---------------------------------------------------------------------------

#[test]
fn row5_flush_failure() {
    on_every_path("row5", |c| {
        let err = c
            .run(fault_at(
                Cp::Written,
                PublishFault::Io(std::io::ErrorKind::Other),
            ))
            .unwrap_err();
        assert!(
            matches!(&err, ExportError::Io { path, .. } if *path == c.dest),
            "{}: {err:?}",
            c.label()
        );
        c.assert_clean(None);
    });
}

#[test]
fn row6_byte_mismatch() {
    on_every_path("row6", |c| {
        let hooks = at(|cp, stage| {
            if cp == Cp::Flushed {
                use std::io::{Read, Seek, SeekFrom};
                let mut f = std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(stage)
                    .unwrap();
                let at = f.metadata().unwrap().len() / 2;
                f.seek(SeekFrom::Start(at)).unwrap();
                let mut b = [0u8; 1];
                f.read_exact(&mut b).unwrap();
                f.seek(SeekFrom::Start(at)).unwrap();
                f.write_all(&[b[0] ^ 0xff]).unwrap();
                f.sync_all().unwrap();
            }
            None
        });
        let err = c.run(hooks).unwrap_err();
        assert!(
            matches!(&err, ExportError::Verify { path, .. } if *path == c.dest),
            "{}: {err:?}",
            c.label()
        );
        c.assert_clean(None);
    });
}

#[test]
fn row7_validator_failure() {
    // Truncating at `Flushed` is caught as a byte mismatch first. At `Verified`
    // the byte check has passed and only the validator is left.
    on_every_path("row7", |c| {
        let hooks = at(|cp, stage| {
            if cp == Cp::Verified {
                let f = std::fs::OpenOptions::new().write(true).open(stage).unwrap();
                let len = f.metadata().unwrap().len();
                f.set_len(len - 3).unwrap();
                f.sync_all().unwrap();
            }
            None
        });
        let err = c.run(hooks).unwrap_err();
        assert!(
            matches!(&err, ExportError::Validate { path, .. } if *path == c.dest),
            "{}: {err:?}",
            c.label()
        );
        c.assert_clean(None);
    });
}

#[test]
fn row8_verify_read_fault_and_validation_read_fault() {
    on_every_path("row8", |c| {
        let err = c
            .run(fault_at(
                Cp::Flushed,
                PublishFault::Io(std::io::ErrorKind::Other),
            ))
            .unwrap_err();
        assert!(
            matches!(&err, ExportError::Verify { path, .. } if *path == c.dest),
            "{} verify read: {err:?}",
            c.label()
        );
        c.assert_clean(None);

        let err = c
            .run(fault_at(
                Cp::Verified,
                PublishFault::Io(std::io::ErrorKind::Other),
            ))
            .unwrap_err();
        assert!(
            matches!(&err, ExportError::Validate { path, .. } if *path == c.dest),
            "{} validation read: {err:?}",
            c.label()
        );
        c.assert_clean(None);
    });
}

/// Not in the brief's list but the same table: the stage create and the last
/// step before the rename.
#[test]
fn row8b_created_and_validated_faults() {
    on_every_path("row8b", |c| {
        for cp in [Cp::Created, Cp::Validated] {
            let err = c
                .run(fault_at(cp, PublishFault::Io(std::io::ErrorKind::Other)))
                .unwrap_err();
            assert!(
                matches!(&err, ExportError::Io { path, .. } if *path == c.dest),
                "{} {cp:?}: {err:?}",
                c.label()
            );
            c.assert_clean(None);
        }
    });
}

// ---------------------------------------------------------------------------
// Row 9: cancel. A publisher-level row, because the public export signatures
// carry no cancel token (each makes its own never-set one). It uses the real
// validators and the real encoders the exports use.
// ---------------------------------------------------------------------------

fn publish_buffered(
    format: ExportFormat,
    dest: &Path,
    cancel: &CancelToken,
    hooks: PublishHooks<'_>,
) -> Result<fotella_core::durable::Published<()>, ExportError> {
    let (_, _, rgba) = pixels();
    let encoded = encode_rgba(
        W,
        H,
        &rgba,
        format,
        &Metadata::default(),
        crate::JPEG_QUALITY_AUTOMATIC,
    )?;
    let governor = MemoryGovernor::new(PUBLISH_SCRATCH_BYTES).unwrap();
    publish_new_verified_with(
        dest,
        next_job(),
        &governor,
        cancel,
        |w| {
            w.write_all(&encoded).map_err(|source| ExportError::Io {
                path: dest.to_owned(),
                source,
            })
        },
        |r| match format {
            ExportFormat::Png => validate_png(r, W, H),
            ExportFormat::Jpeg => validate_jpeg(r, W, H),
        },
        hooks,
    )
    .map_err(|e| publish_error(dest, e))
}

fn publish_streamed(
    format: ExportFormat,
    dest: &Path,
    cancel: &CancelToken,
    hooks: PublishHooks<'_>,
) -> Result<fotella_core::durable::Published<()>, ExportError> {
    let transform = Transform::from_working(output_profile()).unwrap();
    let mut read = |y: u32, row: &mut [[f32; 4]]| -> Result<(), ExportError> {
        for (x, px) in row.iter_mut().enumerate() {
            *px = [x as f32 / 15.0, y as f32 / 15.0, 0.5, 1.0];
        }
        Ok(())
    };
    let mut rows = RowConverter::new(W, &transform, &mut read);
    let metadata = Metadata::default();
    let governor = MemoryGovernor::new(PUBLISH_SCRATCH_BYTES).unwrap();
    publish_new_verified_with(
        dest,
        next_job(),
        &governor,
        cancel,
        |w| match format {
            ExportFormat::Png => write_png_stream(w, W, H, &mut rows, &metadata, dest),
            ExportFormat::Jpeg => write_jpeg_stream(
                w,
                W,
                H,
                &mut rows,
                &metadata,
                dest,
                crate::JPEG_QUALITY_AUTOMATIC,
            ),
        },
        |r| match format {
            ExportFormat::Png => validate_png(r, W, H),
            ExportFormat::Jpeg => validate_jpeg(r, W, H),
        },
        hooks,
    )
    .map_err(|e| publish_error(dest, e))
}

#[test]
fn row9_cancel_before_and_after_the_rename() {
    type Publish = fn(
        ExportFormat,
        &Path,
        &CancelToken,
        PublishHooks<'_>,
    ) -> Result<fotella_core::durable::Published<()>, ExportError>;
    let writers: [(&str, Publish); 2] = [
        ("buffered", publish_buffered),
        ("streamed", publish_streamed),
    ];
    let mut ran = 0;
    for (writer, publish) in writers {
        for format in FORMATS {
            let label = format!("{writer}/{format:?}");
            let tmp = TempDir::new();
            let dest = tmp.0.join(format!("out.{}", ext(format)));
            let listing = || std::fs::read_dir(&tmp.0).unwrap().count();

            // Cancelled before the call: not even a stage.
            let cancel = CancelToken::new();
            cancel.cancel();
            let err = publish(format, &dest, &cancel, PublishHooks::none()).unwrap_err();
            assert!(matches!(err, ExportError::Cancelled), "{label}: {err:?}");
            assert_eq!(listing(), 0, "{label}: early cancel left something");

            // Cancelled during the write (seen at the last check) and at
            // Validated: both stop before the rename.
            for cp in [Cp::Created, Cp::Validated] {
                let cancel = CancelToken::new();
                let c = cancel.clone();
                let hooks = at(move |at_cp, _| {
                    if at_cp == cp {
                        c.cancel();
                    }
                    None
                });
                let err = publish(format, &dest, &cancel, hooks).unwrap_err();
                assert!(
                    matches!(err, ExportError::Cancelled),
                    "{label} {cp:?}: {err:?}"
                );
                assert_eq!(listing(), 0, "{label} {cp:?}: cancel left something");
            }

            // Cancelled at Renamed: too late, the file is published whole.
            let cancel = CancelToken::new();
            let c = cancel.clone();
            let hooks = at(move |cp, _| {
                if cp == Cp::Renamed {
                    c.cancel();
                }
                None
            });
            let p = publish(format, &dest, &cancel, hooks).unwrap();
            assert_eq!(p.durability, Durability::Confirmed, "{label}");
            let bytes = std::fs::read(&dest).unwrap();
            let ok = match format {
                ExportFormat::Png => validate_png(&mut Cursor::new(&bytes), W, H),
                ExportFormat::Jpeg => validate_jpeg(&mut Cursor::new(&bytes), W, H),
            };
            assert!(ok.is_ok(), "{label}: {ok:?}");
            assert_eq!(listing(), 1, "{label}: stage left beside the file");
            ran += 1;
        }
    }
    assert_eq!(ran, 4);
}

// ---------------------------------------------------------------------------
// Rows 10 to 12: after the rename, and the rename itself.
// ---------------------------------------------------------------------------

#[test]
fn row10_post_rename_sync_failure_is_unconfirmed() {
    on_every_path("row10", |c| {
        let record = c
            .run(fault_at(
                Cp::Renamed,
                PublishFault::Io(std::io::ErrorKind::Other),
            ))
            .unwrap_or_else(|e| panic!("{}: {e:?}", c.label()));
        match &record.durability {
            Durability::Unconfirmed(why) => {
                assert!(why.contains("injected fault after Renamed"), "{why}")
            }
            other => panic!("{}: {other:?}", c.label()),
        }
        c.assert_complete();
        c.assert_clean(Some(&std::fs::read(&c.dest).unwrap()));
    });
}

/// Literal errno values, because `fotella-export` has no libc dependency and
/// the manifests are frozen. `EINVAL` is 22 on macOS and Linux; `ENOTSUP` is 45
/// on macOS and 95 on Linux. Both are in the publisher's unsupported set.
#[cfg(unix)]
#[test]
fn row11_no_exclusive_rename() {
    #[cfg(target_os = "macos")]
    const ENOTSUP: i32 = 45;
    #[cfg(not(target_os = "macos"))]
    const ENOTSUP: i32 = 95;
    const EINVAL: i32 = 22;
    for code in [EINVAL, ENOTSUP] {
        on_every_path("row11", |c| {
            let err = c
                .run(fault_at(Cp::BeforeRename, PublishFault::RawOs(code)))
                .unwrap_err();
            assert!(
                matches!(&err, ExportError::NoExclusiveRename { path, .. } if *path == c.dest),
                "{} errno {code}: {err:?}",
                c.label()
            );
            // No direct write at the destination, and no stage.
            c.assert_clean(None);
        });
    }
}

// On a target that is not unix the row is skipped: the publisher's unsupported
// set is unix errnos and there is nothing to inject.
#[cfg(not(unix))]
#[test]
fn row11_no_exclusive_rename() {}

/// The classifier here is a test closure on raw 99. The real classifier, raw
/// 32 and 33 (`ERROR_SHARING_VIOLATION`, `ERROR_LOCK_VIOLATION`), ran on no
/// Windows host in this work; only the retry loop is exercised.
#[test]
fn row12_sharing_violation_retries_then_succeeds_or_gives_up() {
    on_every_path("row12", |c| {
        let calls = std::rc::Rc::new(Cell::new(0u32));
        let calls_hook = std::rc::Rc::clone(&calls);
        let hooks = PublishHooks {
            at: Box::new(move |cp, _| {
                if cp == Cp::BeforeRename {
                    calls_hook.set(calls_hook.get() + 1);
                    if calls_hook.get() <= 3 {
                        return Some(PublishFault::RawOs(99));
                    }
                }
                None
            }),
            sharing_violation: Box::new(|e| e.raw_os_error() == Some(99)),
            ..PublishHooks::none()
        };
        let record = c
            .run(hooks)
            .unwrap_or_else(|e| panic!("{}: {e:?}", c.label()));
        assert_eq!(record.durability, Durability::Confirmed);
        assert_eq!(
            calls.get(),
            4,
            "{}: three failures then the rename",
            c.label()
        );
        c.assert_complete();
        c.assert_clean(Some(&std::fs::read(&c.dest).unwrap()));
    });

    on_every_path("row12-exhausted", |c| {
        let calls = std::rc::Rc::new(Cell::new(0u32));
        let calls_hook = std::rc::Rc::clone(&calls);
        let hooks = PublishHooks {
            at: Box::new(move |cp, _| {
                if cp == Cp::BeforeRename {
                    calls_hook.set(calls_hook.get() + 1);
                    return Some(PublishFault::RawOs(99));
                }
                None
            }),
            sharing_violation: Box::new(|e| e.raw_os_error() == Some(99)),
            ..PublishHooks::none()
        };
        let err = c.run(hooks).unwrap_err();
        assert!(
            matches!(&err, ExportError::Io { path, .. } if *path == c.dest),
            "{}: {err:?}",
            c.label()
        );
        assert_eq!(calls.get(), 1 + RENAME_SHARING_RETRIES, "{}", c.label());
        c.assert_clean(None);
    });
}

// ---------------------------------------------------------------------------
// Row 13: kill and restart at each of the seven checkpoints, a real abort in a
// re-exec child. The child body is a test that does nothing unless the
// environment variables are set, so a normal `cargo test` skips it.
// ---------------------------------------------------------------------------

const ENV_AT: &str = "FOTELLA_EXPORT_CRASH_AT";
const ENV_DIR: &str = "FOTELLA_EXPORT_CRASH_DIR";
const ENV_SRC: &str = "FOTELLA_EXPORT_CRASH_SRC";
const ENV_ROUTE: &str = "FOTELLA_EXPORT_CRASH_ROUTE";
const ENV_FORMAT: &str = "FOTELLA_EXPORT_CRASH_FORMAT";
const CHILD_TEST: &str = "publish_faults::kill_child_body";

const CHECKPOINTS: [(Cp, &str); 7] = [
    (Cp::Created, "Created"),
    (Cp::Written, "Written"),
    (Cp::Flushed, "Flushed"),
    (Cp::Verified, "Verified"),
    (Cp::Validated, "Validated"),
    (Cp::BeforeRename, "BeforeRename"),
    (Cp::Renamed, "Renamed"),
];

#[test]
fn kill_child_body() {
    let Some(at_name) = std::env::var_os(ENV_AT) else {
        return;
    };
    let var = |k: &str| std::env::var(k).unwrap();
    let target = CHECKPOINTS
        .iter()
        .find(|(_, n)| *n == at_name.to_string_lossy())
        .unwrap()
        .0;
    let route = route_name(&var(ENV_ROUTE));
    let format = format_name(&var(ENV_FORMAT));
    let dir = PathBuf::from(var(ENV_DIR));
    let fx = Fixture::with_source(PathBuf::from(var(ENV_SRC)), None);
    let dest = dir.join(format!("out.{}", ext(format)));
    let _ = with_publish_faults(fault_at(target, PublishFault::Crash), || {
        export(&fx, route, format, &dest)
    });
    // Reaching here means the abort never came.
    std::process::exit(3);
}

fn stages_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| is_output_staging_name(n))
        .collect();
    v.sort();
    v
}

#[test]
fn row13_kill_and_restart_at_each_checkpoint() {
    if std::env::var_os(ENV_AT).is_some() {
        return;
    }
    let fx = Fixture::new();
    let mut ran = 0;
    for route in ROUTES {
        for format in FORMATS {
            let ref_dir = TempDir::new();
            let ref_dest = ref_dir.0.join(format!("out.{}", ext(format)));
            export(&fx, route, format, &ref_dest).unwrap();
            let want = std::fs::read(&ref_dest).unwrap();

            for (_, name) in CHECKPOINTS {
                let label = format!("{route:?}/{format:?}/{name}");
                let tmp = TempDir::new();
                let dest = tmp.0.join(format!("out.{}", ext(format)));
                let status = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", CHILD_TEST, "--nocapture", "--test-threads=1"])
                    .env(ENV_AT, name)
                    .env(ENV_DIR, &tmp.0)
                    .env(ENV_SRC, &fx.source)
                    .env(ENV_ROUTE, format!("{route:?}"))
                    .env(ENV_FORMAT, format!("{format:?}"))
                    .output()
                    .unwrap()
                    .status;
                assert!(
                    !status.success(),
                    "{label}: the child did not die: {status}"
                );
                #[cfg(unix)]
                {
                    use std::os::unix::process::ExitStatusExt;
                    assert_eq!(status.signal(), Some(6), "{label}: not SIGABRT: {status}");
                }

                let left = stages_in(&tmp.0);
                if name == "Renamed" {
                    assert_eq!(std::fs::read(&dest).unwrap(), want, "{label}: dest differs");
                    assert!(left.is_empty(), "{label}: stage remains {left:?}");
                } else {
                    assert!(!dest.exists(), "{label}: dest exists before the rename");
                    assert_eq!(left.len(), 1, "{label}: expected one stage, saw {left:?}");
                }

                // Restart: the same export into the same folder.
                if name == "Renamed" {
                    let err = export(&fx, route, format, &dest).unwrap_err();
                    assert!(
                        matches!(err, ExportError::DestinationExists { .. }),
                        "{label}: {err:?}"
                    );
                    assert_eq!(std::fs::read(&dest).unwrap(), want, "{label}");
                    let second = tmp.0.join(format!("second.{}", ext(format)));
                    export(&fx, route, format, &second).unwrap();
                    assert_eq!(std::fs::read(&second).unwrap(), want, "{label}");
                } else {
                    export(&fx, route, format, &dest)
                        .unwrap_or_else(|e| panic!("{label}: restart failed: {e:?}"));
                    assert_eq!(
                        std::fs::read(&dest).unwrap(),
                        want,
                        "{label}: restart bytes"
                    );
                }
                assert_eq!(stages_in(&tmp.0), Vec::<String>::new(), "{label}");
                ran += 1;
            }
        }
    }
    assert_eq!(ran, ROUTES.len() * FORMATS.len() * CHECKPOINTS.len());
}

// ---------------------------------------------------------------------------
// Row 14: a live stage is spared by a sweep run from inside the export.
// ---------------------------------------------------------------------------

#[test]
fn row14_a_live_stage_is_spared() {
    on_every_path("row14", |c| {
        let observed =
            std::rc::Rc::new(RefCell::new(Vec::<(bool, SweepReport, SweepReport)>::new()));
        let observed_hook = std::rc::Rc::clone(&observed);
        let dir = c.dir.to_path_buf();
        let hooks = at(move |cp, stage| {
            if cp == Cp::Written {
                let same_thread = sweep_output_stages(&dir);
                let other_thread =
                    std::thread::scope(|s| s.spawn(|| sweep_output_stages(&dir)).join().unwrap());
                observed_hook
                    .borrow_mut()
                    .push((stage.exists(), same_thread, other_thread));
            }
            None
        });
        let record = c
            .run(hooks)
            .unwrap_or_else(|e| panic!("{}: {e:?}", c.label()));
        assert_eq!(record.durability, Durability::Confirmed);
        let observed = observed.borrow();
        assert_eq!(
            observed.len(),
            1,
            "{}: hook fired {}x",
            c.label(),
            observed.len()
        );
        let (still_there, a, b) = &observed[0];
        assert!(*still_there, "{}: the live stage was removed", c.label());
        assert_eq!(
            *a,
            SweepReport::default(),
            "{}: same-thread sweep",
            c.label()
        );
        assert_eq!(
            *b,
            SweepReport::default(),
            "{}: other-thread sweep",
            c.label()
        );
        c.assert_complete();
        c.assert_clean(Some(&std::fs::read(&c.dest).unwrap()));
    });
}

// ---------------------------------------------------------------------------
// Row 15: every truncation of a STREAMED output is rejected.
// ---------------------------------------------------------------------------

#[test]
fn row15_every_truncation_of_a_streamed_output_is_rejected() {
    let fx = Fixture::new();
    let mut swept = 0;
    for route in [Route::Linear, Route::Tiled] {
        for format in FORMATS {
            let tmp = TempDir::new();
            let dest = tmp.0.join(format!("out.{}", ext(format)));
            export(&fx, route, format, &dest).unwrap();
            let bytes = std::fs::read(&dest).unwrap();
            let check = |b: &[u8]| match format {
                ExportFormat::Png => validate_png(&mut Cursor::new(b), W, H),
                ExportFormat::Jpeg => validate_jpeg(&mut Cursor::new(b), W, H),
            };
            check(&bytes).unwrap();
            for len in 0..bytes.len() {
                assert!(
                    check(&bytes[..len]).is_err(),
                    "{route:?}/{format:?} cut to {len} of {} bytes was accepted",
                    bytes.len()
                );
            }
            swept += 1;
        }
    }
    assert_eq!(swept, 4);
}

// ---------------------------------------------------------------------------
// P6-g: what the read-back and the validation read cost. Ignored; run with
// `--ignored --nocapture`. It measures the volume holding `std::env::temp_dir()`
// only. Memory cards and network shares are not measured.
// ---------------------------------------------------------------------------

const P6G_W: u32 = 6000;
const P6G_H: u32 = 4000;

fn p6g_image() -> LinearImage {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut px = Vec::with_capacity(P6G_W as usize * P6G_H as usize);
    for y in 0..P6G_H {
        for x in 0..P6G_W {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let noise = (state >> 40) as f32 / (1u64 << 24) as f32 * 0.08;
            let fx = x as f32 / P6G_W as f32;
            let fy = y as f32 / P6G_H as f32;
            px.push([
                (fx * 0.8 + noise).min(1.0),
                (fy * 0.7 + noise * 0.5).min(1.0),
                (((x ^ y) & 255) as f32 / 255.0 * 0.6 + noise).min(1.0),
                1.0,
            ]);
        }
    }
    LinearImage::from_linear_rgba(P6G_W, P6G_H, px).unwrap()
}

fn ms(a: Instant, b: Instant) -> f64 {
    b.duration_since(a).as_secs_f64() * 1000.0
}

#[test]
#[ignore = "P6-g measurement; run with --ignored --nocapture"]
fn p6g_validation_read_cost() {
    println!(
        "P6G volume_temp_dir={} pixels={}x{}",
        std::env::temp_dir().display(),
        P6G_W,
        P6G_H
    );
    let image = p6g_image();
    let governor = MemoryGovernor::new(1 << 30).unwrap();
    for format in FORMATS {
        for run in 1..=3 {
            let tmp = TempDir::new();
            let dest = tmp.0.join(format!("big.{}", ext(format)));
            let stamps = std::rc::Rc::new(RefCell::new(Vec::<(Cp, Instant)>::new()));
            let stamps_hook = std::rc::Rc::clone(&stamps);
            let hooks = at(move |cp, _| {
                stamps_hook.borrow_mut().push((cp, Instant::now()));
                None
            });
            let record = with_publish_faults(hooks, || {
                export_linear(
                    &image,
                    &SourceColour::AssumedSrgb,
                    format,
                    &dest,
                    MetadataPolicy::Strip(&dest),
                    &governor,
                )
            })
            .unwrap();
            let end = Instant::now();
            assert_eq!(record.durability, Durability::Confirmed);
            let s = stamps.borrow();
            let t = |cp: Cp| s.iter().find(|(c, _)| *c == cp).unwrap().1;
            let len = std::fs::metadata(&dest).unwrap().len();
            println!(
                "P6G format={} run={run} write_ms={:.1} flush_ms={:.1} verify_read_ms={:.1} \
                 validate_read_ms={:.1} rename_ms={:.1} sync_ms={:.1} file_bytes={len} \
                 bytes_read={}",
                ext(format),
                ms(t(Cp::Created), t(Cp::Written)),
                ms(t(Cp::Written), t(Cp::Flushed)),
                ms(t(Cp::Flushed), t(Cp::Verified)),
                ms(t(Cp::Verified), t(Cp::Validated)),
                ms(t(Cp::BeforeRename), t(Cp::Renamed)),
                ms(t(Cp::Renamed), end),
                2 * len,
            );
        }
    }

    let folder = TempDir::new();
    for i in 0..10_000 {
        std::fs::File::create(folder.0.join(format!("photo-{i:05}.jpg"))).unwrap();
    }
    for run in 1..=3 {
        let t0 = Instant::now();
        let report = sweep_output_stages(&folder.0);
        let t1 = Instant::now();
        println!(
            "P6G sweep run={run} files=10000 removed={} left={} ms={:.1}",
            report.removed.len(),
            report.left.len(),
            ms(t0, t1)
        );
    }
}
