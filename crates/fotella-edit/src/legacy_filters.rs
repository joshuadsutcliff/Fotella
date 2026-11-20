//! Import of the legacy app's `filters=` line (E18).
//!
//! Picasa keeps a photo's edits in its folder `.picasa.ini`, in the photo's
//! `[name.jpg]` section, as `filters=<id>=1,<args>;<id>=1,<args>;...`. This
//! module reads the ids Fotella has an op for and nothing else: `warm`
//! (Warmify, tab 3) and the 24 ids of tabs 4 and 5 (dossier
//! `06-feature-sweep-behaviour.md`, "Tabs 4 and 5: effect name to filter id",
//! run evidence `sweep/effects-tab4-tab5.picasa.ini`). The other tab 1 to 3 ids
//! (`enhance`, `autolight`, `unsharp2`, `sepia` and so on) and the geometry
//! keys are not read here.
//!
//! The arguments after the leading `1` are not decoded. Each id maps to the op
//! its Effects tile applies, which is the op for Picasa's default line (the tile
//! constants quote the line). A line that carries Picasa's default arguments is
//! reported as exact; one with other arguments still imports that same default
//! op and is reported as not exact, because Fotella cannot read the strength
//! back out of it. No Picasa pixel reference exists for non-default arguments:
//! parity there is unverified.
//!
//! The import is a one-way seed, like [`crate::seed_metadata_from_legacy`]. The
//! legacy file is only ever passed as `&LosslessIni`. It runs once per photo
//! (the raw `filters` value is kept under `filters.seed` in the photo's
//! `[fotella.meta:...]` section), never over a photo that already has a Fotella
//! edit record, and it writes through [`crate::write_record`] so the new record
//! starts at render version 4 like any freshly edited photo.

use fotella_catalog::authority::meta_section;
use fotella_catalog::LosslessIni;

use crate::error::Result;
use crate::op::{Frame, Op, TextBox, Vignette};
use crate::record::EditStack;
use crate::sidecar::edit_section;
use crate::version::StackRecord;

/// The levels per channel Picasa's default `QuantizePalette=1,8,...` gives.
pub const POSTERIZE_DEFAULT_LEVELS: u8 = 8;
/// The cell side, as a fraction of the longer side, of Picasa's default
/// `Pixelate=1,20,9,0` as the Pixelate tile applies it.
pub const PIXELATE_DEFAULT_FRACTION: f32 = 0.02;

/// The key under `[fotella.meta:<file>]` that records the raw legacy `filters`
/// value an import read. Present means "imported once, never again".
pub const FILTERS_SEED_KEY: &str = "filters.seed";

/// The key under `[fotella.meta:<file>]` that records the raw legacy `text`
/// value an import read. Present means "imported once, never again".
pub const TEXT_SEED_KEY: &str = "text.seed";

/// One argument of a legacy filter line.
#[derive(Debug, Clone, Copy)]
enum Arg {
    Num(f64),
    Hex(&'static str),
}

use Arg::{Hex, Num};

/// One id Fotella reads: the legacy id, Picasa's default arguments after the
/// leading `1`, and the op the matching tile applies.
struct Known {
    id: &'static str,
    defaults: &'static [Arg],
    op: fn() -> Op,
}

const KNOWN: [Known; 25] = [
    Known {
        id: "warm",
        defaults: &[],
        op: || Op::Warmify(1.0),
    },
    Known {
        id: "IR",
        defaults: &[Num(0.0)],
        op: || Op::Infrared(1.0),
    },
    Known {
        id: "Lomo",
        defaults: &[Num(50.0), Num(0.0)],
        op: || Op::Lomo(1.0),
    },
    Known {
        id: "Holga",
        defaults: &[Num(70.0), Num(30.0), Num(0.0)],
        op: || Op::Holga(1.0),
    },
    Known {
        id: "HDR",
        defaults: &[Num(20.0), Num(3.0), Num(0.0)],
        op: || Op::Hdr(1.0),
    },
    Known {
        id: "Cinemascope",
        defaults: &[Num(1.0)],
        op: || Op::Cinemascope(1.0),
    },
    Known {
        id: "Orton",
        defaults: &[Num(25.0), Num(50.0), Num(0.0)],
        op: || Op::Orton(1.0),
    },
    Known {
        id: "Sixties",
        defaults: &[Num(20.0), Hex("00ffffff"), Num(1.0)],
        op: || Op::Sixties(1.0),
    },
    Known {
        id: "Invert",
        defaults: &[],
        op: || Op::Invert(1.0),
    },
    Known {
        id: "HeatMap",
        defaults: &[Num(0.0), Num(0.0)],
        op: || Op::HeatMap(1.0),
    },
    Known {
        id: "CrossProcess",
        defaults: &[Num(0.0)],
        op: || Op::CrossProcess(1.0),
    },
    Known {
        id: "QuantizePalette",
        defaults: &[Num(8.0), Num(80.0), Num(0.0)],
        op: || Op::Posterize(POSTERIZE_DEFAULT_LEVELS),
    },
    Known {
        id: "TwoTone",
        defaults: &[
            Num(0.0),
            Num(20.0),
            Num(0.0),
            Hex("00004488"),
            Hex("00ffff00"),
        ],
        op: || Op::DuoTone(1.0),
    },
    Known {
        id: "Boost",
        defaults: &[Num(50.0)],
        op: || Op::Boost(1.0),
    },
    Known {
        id: "Soften",
        defaults: &[Num(50.0), Num(50.0)],
        op: || Op::Soften(1.0),
    },
    Known {
        id: "Vignette",
        defaults: &[Num(35.0), Num(1.4), Num(0.0), Hex("00000000")],
        op: || Op::Vignette(Vignette::DEFAULT),
    },
    Known {
        id: "Pixelate",
        defaults: &[Num(20.0), Num(9.0), Num(0.0)],
        op: || Op::Pixelate(PIXELATE_DEFAULT_FRACTION),
    },
    Known {
        id: "FocalZoom",
        defaults: &[
            Num(0.5),
            Num(0.5),
            Num(50.0),
            Num(50.0),
            Num(50.0),
            Num(0.0),
        ],
        op: || Op::FocalZoom(1.0),
    },
    Known {
        id: "PencilSketch",
        defaults: &[Num(2.0), Num(100.0), Num(0.0)],
        op: || Op::PencilSketch(1.0),
    },
    Known {
        id: "Neon",
        defaults: &[Num(0.0), Hex("00ff0000")],
        op: || Op::Neon(1.0),
    },
    Known {
        id: "Comicize",
        defaults: &[Num(20.0), Num(50.0), Num(50.0)],
        op: || Op::ComicBook(1.0),
    },
    Known {
        id: "Border",
        defaults: &[
            Num(20.0),
            Num(5.0),
            Num(0.0),
            Hex("00000000"),
            Hex("00ffffff"),
            Num(0.0),
        ],
        op: || Op::Border(Frame::BORDER),
    },
    Known {
        id: "DropShadow",
        defaults: &[
            Num(4.0),
            Num(90.0),
            Num(10.0),
            Hex("00000000"),
            Hex("00ffffff"),
            Num(30.0),
        ],
        op: || Op::DropShadow(Frame::DROP_SHADOW),
    },
    Known {
        id: "MuseumMatte",
        defaults: &[Num(25.0), Num(40.0), Hex("001a0e03"), Hex("00f0eae4")],
        op: || Op::MuseumMatte(Frame::MUSEUM_MATTE),
    },
    Known {
        id: "Polaroid",
        defaults: &[Num(5.0), Hex("00e2e2e2")],
        op: || Op::Polaroid(Frame::POLAROID),
    },
];

/// One legacy filter that became an op.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedFilter {
    /// The legacy id, as written in the line.
    pub id: String,
    /// The op it became.
    pub op: Op,
    /// Whether the line carried Picasa's default arguments, so the op is the
    /// same effect at the same strength. `false`: the arguments differ and are
    /// not decoded, so the op is the tile's default.
    pub exact: bool,
}

/// What reading one `filters=` value found.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FiltersRead {
    /// The filters Fotella has an op for, in line order. A repeated id appears
    /// once, at its last occurrence, as Picasa keeps one line per filter.
    pub imported: Vec<ImportedFilter>,
    /// Ids read and left alone: tab 1 to 3 filters, geometry and anything
    /// unknown, in line order.
    pub skipped: Vec<String>,
}

fn same(arg: Arg, text: &str) -> bool {
    match arg {
        Num(n) => text
            .trim()
            .parse::<f64>()
            .is_ok_and(|v| (v - n).abs() < 1e-6),
        Hex(h) => text.trim().eq_ignore_ascii_case(h),
    }
}

/// Read one raw `filters=` value. A part that is not `id=args` is skipped by
/// name. A filter written with a leading `0` (switched off) is skipped.
pub fn read_filters(raw: &str) -> FiltersRead {
    let mut out = FiltersRead::default();
    for part in raw.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        let Some((id, args)) = part.split_once('=') else {
            out.skipped.push(part.to_string());
            continue;
        };
        let id = id.trim();
        let args: Vec<&str> = args.split(',').collect();
        let Some(known) = KNOWN.iter().find(|k| k.id == id) else {
            out.skipped.push(id.to_string());
            continue;
        };
        if args.first().map(|a| a.trim()) != Some("1") {
            out.skipped.push(id.to_string());
            continue;
        }
        let rest = &args[1..];
        let exact = rest.len() == known.defaults.len()
            && rest.iter().zip(known.defaults).all(|(t, d)| same(*d, t));
        let filter = ImportedFilter {
            id: id.to_string(),
            op: (known.op)(),
            exact,
        };
        out.imported.retain(|f| f.id != id);
        out.imported.push(filter);
    }
    out
}

/// What [`seed_edits_from_legacy`] did for one photo.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SeedEdits {
    /// The filters written as ops. Empty when nothing was seeded.
    pub imported: Vec<ImportedFilter>,
    /// Ids left alone (see [`FiltersRead::skipped`]).
    pub skipped: Vec<String>,
    /// Whether the legacy `text=` record was written as a text op.
    pub text: bool,
}

impl SeedEdits {
    /// Whether the sidecar was changed.
    pub fn seeded(&self) -> bool {
        !self.imported.is_empty() || self.text
    }
}

/// Seed `filename`'s Fotella edit record from the legacy `[filename]`
/// `filters=` value, once.
///
/// Nothing is written when the legacy section or key is missing, when the
/// photo already has a Fotella edit section (its edits win and are never
/// touched), when `filters.seed` shows an earlier import, or when no id in the
/// line has an op. Two filters of one kind collapse to the last, because a
/// stack holds one op per kind.
pub fn seed_edits_from_legacy(
    ini: &mut LosslessIni,
    legacy: &LosslessIni,
    filename: &str,
) -> Result<SeedEdits> {
    let Some(section) = legacy.section(filename) else {
        return Ok(SeedEdits::default());
    };
    let raw = section.get("filters").map(str::to_string);
    // The Text tool's record, unless Picasa had the text switched off.
    let text = (section.get("textactive").map(str::trim) != Some("0"))
        .then(|| section.get("text"))
        .flatten()
        .and_then(|record| TextBox::from_legacy_record(record).map(|b| (record.to_string(), b)))
        .filter(|(_, b)| !b.is_identity());
    if raw.is_none() && text.is_none() {
        return Ok(SeedEdits::default());
    }
    let meta = meta_section(filename);
    let seed_key = FILTERS_SEED_KEY;
    if ini.section(&edit_section(filename)).is_some()
        || ini
            .section(&meta)
            .is_some_and(|s| s.get(seed_key).is_some() || s.get(TEXT_SEED_KEY).is_some())
    {
        return Ok(SeedEdits::default());
    }
    let read = raw.as_deref().map(read_filters).unwrap_or_default();
    if read.imported.is_empty() && text.is_none() {
        return Ok(SeedEdits {
            imported: Vec::new(),
            skipped: read.skipped,
            text: false,
        });
    }
    let ops = read
        .imported
        .iter()
        .map(|f| f.op.clone())
        .chain(text.iter().map(|(_, b)| Op::Text(b.clone())));
    let stack = EditStack::from_ops(ops)?;
    crate::sidecar::write_record(ini, filename, &StackRecord::V1(stack.with_parity(true)));
    if let Some(raw) = &raw {
        ini.set(&meta, seed_key, raw);
    }
    if let Some((record, _)) = &text {
        ini.set(&meta, TEXT_SEED_KEY, record);
    }
    Ok(SeedEdits {
        imported: read.imported,
        skipped: read.skipped,
        text: text.is_some(),
    })
}
