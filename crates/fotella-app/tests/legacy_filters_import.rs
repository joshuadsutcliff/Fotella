//! E18 through the app: a folder's `.picasa.ini` `filters=` lines become Fotella
//! edit records once, when the library projects its photos. Real files in a
//! real folder, a real index, the real sidecar writer.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fotella_app::metadata::SidecarMetadata;
use fotella_app::sidecar::FOTELLA_SIDECAR;
use fotella_catalog::{CatalogIndex, LosslessIni, Scanner};
use fotella_edit::{edit_section, read_record, Op, StackRecord};

const LEGACY_FILE: &str = ".picasa.ini";
const LEGACY: &str =
    "[a.jpg]\r\nfilters=enhance=1;warm=1;Vignette=1,35.000000,1.400000,0.000000,00000000;\r\n\
[b.jpg]\r\nfilters=enhance=1;unsharp2=1,0.600000;\r\n\
[c.cr2]\r\nfilters=warm=1;\r\n\
[d.jpg]\r\nstar=yes\r\n";

fn tempdir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let d = std::env::temp_dir().join(format!("fotella-e18-{}-{name}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.canonicalize().unwrap()
}

fn sidecar(dir: &Path) -> Option<LosslessIni> {
    let bytes = std::fs::read(dir.join(FOTELLA_SIDECAR)).ok()?;
    Some(LosslessIni::parse_bytes(Some(&bytes)).unwrap())
}

#[test]
fn projecting_a_folder_seeds_edits_from_its_picasa_ini_once() {
    let root = tempdir("project");
    let photos = root.join("photos");
    std::fs::create_dir_all(&photos).unwrap();
    for name in ["a.jpg", "b.jpg", "c.cr2", "d.jpg"] {
        std::fs::write(photos.join(name), format!("photo {name} bytes")).unwrap();
    }
    std::fs::write(photos.join(LEGACY_FILE), LEGACY).unwrap();
    let paths: Vec<PathBuf> = ["a.jpg", "b.jpg", "c.cr2", "d.jpg"]
        .iter()
        .map(|n| photos.join(n))
        .collect();

    let mut index = CatalogIndex::open(root.join("index.sqlite")).unwrap();
    index
        .upsert_all(&Scanner::with_defaults().scan(&photos).unwrap())
        .unwrap();
    let store = SidecarMetadata::new(index, Some(LEGACY_FILE.to_string()));
    let report = store.project_all(&paths).unwrap();
    assert!(report.refused.is_empty(), "{:?}", report.refused);
    assert_eq!(report.seeded_folders, 1);

    let ini = sidecar(&photos).expect("the sidecar was written");
    let StackRecord::V1(stack) = read_record(&ini, "a.jpg").unwrap() else {
        panic!("a version 1 style record");
    };
    let mut kinds: Vec<String> = stack
        .ops()
        .iter()
        .map(|o| format!("{:?}", o.kind()))
        .collect();
    kinds.sort();
    assert_eq!(
        kinds,
        ["Vignette", "Warmify"],
        "enhance is not read, the two ids are"
    );
    assert_eq!(
        stack.get(fotella_edit::OpKind::Warmify),
        Some(Op::Warmify(1.0))
    );
    assert!(
        ini.section(&edit_section("b.jpg")).is_none(),
        "no id Fotella reads"
    );
    assert!(
        ini.section(&edit_section("c.cr2")).is_none(),
        "RAW is left alone"
    );
    assert!(ini.section(&edit_section("d.jpg")).is_none());
    assert_eq!(
        std::fs::read(photos.join(LEGACY_FILE)).unwrap(),
        LEGACY.as_bytes()
    );

    // The index knows a.jpg has edits.
    let row = store.photo(&photos.join("a.jpg")).unwrap().unwrap();
    assert!(row.has_edits, "projected as edited");

    // A second pass, after a restart, writes nothing.
    let before = std::fs::read(photos.join(FOTELLA_SIDECAR)).unwrap();
    let index = CatalogIndex::open(root.join("index.sqlite")).unwrap();
    let again = SidecarMetadata::new(index, Some(LEGACY_FILE.to_string()));
    let report = again.project_all(&paths).unwrap();
    assert_eq!(report.seeded_folders, 0);
    assert_eq!(std::fs::read(photos.join(FOTELLA_SIDECAR)).unwrap(), before);
    let _ = std::fs::remove_dir_all(&root);
}
