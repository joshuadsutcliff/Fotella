//! The lightbox's [`EditStore`], backed by the folder's `.picasa.ini`.
//!
//! A photo's edit stack and its undo journal go through
//! `fotella_edit::{read_stack, write_stack}` into the `.picasa.ini` beside
//! the photo, keyed by the photo's file name. That file may be the user's real
//! Picasa sidecar, so it is read as UTF-8 and never guessed at, and a save
//! writes a temporary file in the same folder and renames it over, so a crash
//! mid-save leaves the old sidecar whole rather than half written.
//!
//! Export decodes the original at full resolution, applies the stack and
//! writes `<stem>-fotella.<ext>` into the album's marked export directory,
//! `<album>/fotella-exports/`, or `<stem>-fotella-2.<ext>` and so on when
//! that name is taken. Never beside the original: the scanner prunes the
//! marked directory, so an export is never indexed, or exported again, as a
//! photo. The exporter refuses to overwrite, so a race with another writer
//! costs a number, never a photo.
//!
//! [`MetadataChoice::Keep`] carries the original's EXIF, XMP, IPTC and ICC
//! profile through `MetadataPolicy::CarryFrom`; [`MetadataChoice::Strip`]
//! drops EXIF, XMP and IPTC through `MetadataPolicy::Strip` but still carries
//! the ICC profile, because a stripped export must not shift colour. If the
//! metadata cannot be carried the export fails with that reason. It is never
//! retried stripped, because that would silently drop what the user asked to
//! keep.

use std::path::{Path, PathBuf};

use fotella_catalog::PicasaIni;
use fotella_edit::EditStack;
use fotella_export::{
    ensure_export_directory, export_rgba_with_metadata, ExportError, ExportFormat, MetadataPolicy,
};
use fotella_ui::edit::{EditStore, MetadataChoice};

use crate::thumbs::decode;

const SIDECAR: &str = ".picasa.ini";
/// Export names tried before giving up, `-fotella` through `-fotella-999`.
const EXPORT_NAMES: u32 = 999;

pub struct SidecarEdits;

impl EditStore for SidecarEdits {
    fn load(&self, photo: &Path) -> Result<EditStack, String> {
        let (sidecar, name) = locate(photo)?;
        let ini = read_ini(&sidecar)?;
        fotella_edit::read_stack(&ini, name).map_err(|e| format!("{}: {e}", sidecar.display()))
    }

    fn save(&self, photo: &Path, stack: &EditStack) -> Result<(), String> {
        let (sidecar, name) = locate(photo)?;
        let mut ini = read_ini(&sidecar)?;
        fotella_edit::write_stack(&mut ini, name, stack);
        let tmp = sidecar.with_file_name(format!("{SIDECAR}.fotella-{}.tmp", std::process::id()));
        std::fs::write(&tmp, ini.to_string_lossless())
            .and_then(|()| std::fs::rename(&tmp, &sidecar))
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("cannot write {}: {e}", sidecar.display())
            })
    }

    fn export(
        &self,
        photo: &Path,
        stack: &EditStack,
        metadata: MetadataChoice,
    ) -> Result<PathBuf, String> {
        let d = decode(photo, u32::MAX)?;
        let source_id = fotella_edit::source_fingerprint(photo).unwrap_or(0);
        let (width, height, rgba) =
            fotella_edit::apply(stack, d.width, d.height, &d.rgba, source_id);
        let stem = photo
            .file_stem()
            .ok_or("photo has no file name")?
            .to_string_lossy();
        let album = photo.parent().ok_or("photo has no folder")?;
        let exports = ensure_export_directory(album).map_err(|e| e.to_string())?;
        let ext = photo
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let (format, ext) = match ext.as_str() {
            "png" => (ExportFormat::Png, "png"),
            "jpeg" => (ExportFormat::Jpeg, "jpeg"),
            _ => (ExportFormat::Jpeg, "jpg"),
        };
        let policy = match metadata {
            MetadataChoice::Keep => MetadataPolicy::CarryFrom(photo),
            MetadataChoice::Strip => MetadataPolicy::Strip(photo),
        };
        for n in 1..=EXPORT_NAMES {
            let suffix = if n == 1 {
                String::new()
            } else {
                format!("-{n}")
            };
            let out = exports.join(format!("{stem}-fotella{suffix}.{ext}"));
            match export_rgba_with_metadata(width, height, &rgba, format, &out, policy) {
                Ok(()) => return Ok(out),
                Err(ExportError::DestinationExists { .. }) => continue,
                Err(e) => return Err(explain(&e, metadata)),
            }
        }
        Err(format!("{EXPORT_NAMES} exports of {stem} already exist"))
    }
}

/// The message the user sees for a failed export. A metadata failure says the
/// photo was not exported, so nothing was lost, and offers stripping only where
/// stripping would help: the colour profile is kept under both choices, so an
/// ICC failure is not escaped by stripping.
fn explain(e: &ExportError, metadata: MetadataChoice) -> String {
    use ExportError::*;
    match e {
        IccRead { .. } | IccEncode { .. } => format!(
            "{e}; not exported, so no metadata is lost. The colour profile is kept even when stripping, so stripping will not help"
        ),
        MetadataRead { .. } | XmpRead { .. } | XmpEncode { .. } | IptcRead { .. } | IptcEncode { .. } => {
            match metadata {
                MetadataChoice::Keep => {
                    format!("{e}; not exported, so no metadata is lost. Mark it to strip to export it without")
                }
                MetadataChoice::Strip => format!("{e}; not exported, so no metadata is lost"),
            }
        }
        _ => e.to_string(),
    }
}

/// The sidecar beside `photo` and the section name the photo is keyed by.
fn locate(photo: &Path) -> Result<(PathBuf, &str), String> {
    let name = photo
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("{} has no UTF-8 file name", photo.display()))?;
    Ok((photo.with_file_name(SIDECAR), name))
}

/// The parsed sidecar, or an empty one if the folder has none yet.
fn read_ini(sidecar: &Path) -> Result<PicasaIni, String> {
    match std::fs::read(sidecar) {
        Ok(bytes) => std::str::from_utf8(&bytes)
            .map(PicasaIni::parse)
            .map_err(|e| {
                format!(
                    "{} is not UTF-8 ({e}); leaving it untouched",
                    sidecar.display()
                )
            }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PicasaIni::parse("")),
        Err(e) => Err(format!("cannot read {}: {e}", sidecar.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fotella_edit::Op;
    use fotella_export::EXPORT_DIR_NAME;

    fn tempdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("gf-edits-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn photo(dir: &Path, name: &str) -> PathBuf {
        let p = dir.join(name);
        image::RgbImage::from_pixel(40, 20, image::Rgb([60, 60, 60]))
            .save(&p)
            .unwrap();
        p
    }

    #[test]
    fn an_edit_and_its_undo_survive_a_fresh_store_and_keep_picasa_keys() {
        let dir = tempdir("persist");
        let p = photo(&dir, "a.png");
        let picasa = "[a.png]\r\nstar=yes\r\n[.album:x]\r\nname=Trip\r\n";
        std::fs::write(dir.join(SIDECAR), picasa).unwrap();

        let mut stack = SidecarEdits.load(&p).unwrap();
        assert!(stack.is_empty() && stack.journal_is_empty());
        stack.set(Op::Exposure(1.5)).unwrap();
        SidecarEdits.save(&p, &stack).unwrap();
        drop(stack);

        // Nothing carried over but the file: a new store, a new read.
        let text = std::fs::read_to_string(dir.join(SIDECAR)).unwrap();
        assert!(
            text.starts_with(picasa),
            "Picasa's own lines are untouched:\n{text}"
        );
        let mut again = SidecarEdits.load(&p).unwrap();
        assert_eq!(
            again.get(fotella_edit::OpKind::Exposure),
            Some(Op::Exposure(1.5))
        );
        assert_eq!(again.journal().len(), 1);
        assert!(again.undo().unwrap().is_some());
        assert!(again.is_empty());
        SidecarEdits.save(&p, &again).unwrap();
        let undone = SidecarEdits.load(&p).unwrap();
        assert!(undone.is_empty() && undone.journal_is_empty());
        assert!(!dir.read_dir().unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_non_utf8_sidecar_is_an_error_and_is_not_rewritten() {
        let dir = tempdir("latin1");
        let p = photo(&dir, "a.png");
        let bytes = b"[a.png]\r\ncaption=caf\xe9\r\n";
        std::fs::write(dir.join(SIDECAR), bytes).unwrap();
        assert!(SidecarEdits.load(&p).is_err());
        assert!(SidecarEdits.save(&p, &EditStack::new()).is_err());
        assert_eq!(std::fs::read(dir.join(SIDECAR)).unwrap(), bytes);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn export_writes_a_brighter_new_file_and_never_overwrites() {
        let dir = tempdir("export");
        let p = photo(&dir, "a.png");
        let source = std::fs::read(&p).unwrap();
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(1.0)).unwrap();

        let first = SidecarEdits
            .export(&p, &stack, MetadataChoice::Keep)
            .unwrap();
        let exports = dir.join(EXPORT_DIR_NAME);
        assert_eq!(
            first,
            exports.join("a-fotella.png"),
            "into the export directory, not beside the photo"
        );
        let second = SidecarEdits
            .export(&p, &stack, MetadataChoice::Strip)
            .unwrap();
        assert_eq!(
            second,
            exports.join("a-fotella-2.png"),
            "an existing export is skipped, not replaced"
        );
        assert!(!dir.join("a-fotella.png").exists());
        assert_eq!(
            std::fs::read(&p).unwrap(),
            source,
            "the source photo is unchanged"
        );

        let out = fotella_image::decode_file(&first).unwrap();
        assert_eq!((out.width, out.height), (40, 20));
        assert!(out.rgba[0] > 60, "one stop brighter, got {}", out.rgba[0]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// EXIF and XMP of an image file, read back through the decoder.
    fn metadata(path: &Path) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
        use image::ImageDecoder;
        let mut d = image::ImageReader::open(path)
            .unwrap()
            .with_guessed_format()
            .unwrap()
            .into_decoder()
            .unwrap();
        (d.exif_metadata().unwrap(), d.xmp_metadata().unwrap())
    }

    #[test]
    fn album_export_strips_only_the_marked_photos_and_never_overwrites() {
        use fotella_ui::edit::export_album;
        use MetadataChoice::{Keep, Strip};
        let dir = tempdir("album");
        let names = ["a.jpg", "b.jpg", "c.jpg", "d.png"];
        let photos: Vec<PathBuf> = names
            .iter()
            .map(|n| crate::fixtures::write_photo(&dir, n).unwrap())
            .collect();
        // A taken name in the export directory is numbered past, not replaced.
        let exports = ensure_export_directory(&dir).unwrap();
        std::fs::write(exports.join("b-fotella.jpg"), b"someone else's").unwrap();
        let mut stack = EditStack::new();
        stack.set(Op::Exposure(0.5)).unwrap();
        SidecarEdits.save(&photos[0], &stack).unwrap();

        for marks in [[false; 4], [false, true, false, true], [true; 4]] {
            let plan: Vec<_> = photos
                .iter()
                .zip(marks)
                .map(|(p, m)| (p.clone(), if m { Strip } else { Keep }))
                .collect();
            for (r, marked) in export_album(&SidecarEdits, &plan).iter().zip(marks) {
                let out = r.outcome.as_ref().unwrap();
                let (exif, xmp) = metadata(out);
                if marked {
                    assert!(
                        exif.is_none() && xmp.is_none(),
                        "{} kept metadata",
                        out.display()
                    );
                } else {
                    let exif = exif.unwrap_or_else(|| panic!("{} lost its EXIF", out.display()));
                    assert!(
                        exif.windows(19).any(|w| w == crate::fixtures::DATE),
                        "the date survives"
                    );
                    assert!(
                        xmp.unwrap().windows(7).any(|w| w == b"Fotella"),
                        "the caption survives"
                    );
                }
            }
        }
        assert_eq!(
            std::fs::read(exports.join("b-fotella.jpg")).unwrap(),
            b"someone else's"
        );
        assert!(
            exports.join("b-fotella-4.jpg").is_file() && !exports.join("b-fotella-5.jpg").exists()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keeping_metadata_that_cannot_be_read_fails_and_writes_nothing() {
        let dir = tempdir("unreadable");
        // Decodes as a PNG, but its XMP is marked compressed and is not valid
        // zlib, so it cannot be carried.
        let p = photo(&dir, "a.png");
        let mut bytes = std::fs::read(&p).unwrap();
        let iend = bytes.len() - 12;
        bytes.splice(
            iend..iend,
            crate::fixtures::png_chunk(b"iTXt", b"XML:com.adobe.xmp\0\x01\0\0\0not zlib"),
        );
        std::fs::write(&p, &bytes).unwrap();

        let err = SidecarEdits
            .export(&p, &EditStack::new(), MetadataChoice::Keep)
            .unwrap_err();
        assert!(err.contains("not exported"), "{err}");
        assert!(
            !dir.join(EXPORT_DIR_NAME).join("a-fotella.png").exists(),
            "no stripped copy was written instead"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn icc_and_iptc_failures_say_nothing_was_exported_and_offer_strip_only_where_it_helps() {
        use MetadataChoice::{Keep, Strip};
        let path = PathBuf::from("a.jpg");
        let reason = "truncated";
        let format = ExportFormat::Jpeg;
        let icc = [
            ExportError::IccRead {
                path: path.clone(),
                reason,
            },
            ExportError::IccEncode { format, reason },
        ];
        let iptc = [
            ExportError::IptcRead { path, reason },
            ExportError::IptcEncode { format, reason },
        ];
        for e in &icc {
            for choice in [Keep, Strip] {
                let msg = explain(e, choice);
                assert!(
                    msg.contains("not exported, so no metadata is lost"),
                    "{msg}"
                );
                assert!(
                    msg.contains("ICC") && msg.contains("stripping will not help"),
                    "{msg}"
                );
            }
        }
        for e in &iptc {
            let keep = explain(e, Keep);
            assert!(
                keep.contains("IPTC") && keep.contains("not exported, so no metadata is lost"),
                "{keep}"
            );
            assert!(keep.contains("Mark it to strip"), "{keep}");
            let strip = explain(e, Strip);
            assert!(
                strip.contains("not exported") && !strip.contains("Mark it to strip"),
                "{strip}"
            );
        }
    }
}
