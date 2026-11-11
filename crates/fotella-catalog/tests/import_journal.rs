//! Tests for the Phase 3 import typed form
//! (`docs/2026-11-03-phase-3-import-journal-and-importstate-contract.md`).

use std::fs;
use std::path::PathBuf;

use fotella_catalog::import::{decode_payload, encode_payload, frame_payload, parse_staging_name};
use fotella_catalog::{
    decode_journal, encode_frame, encode_header, is_staging_name, is_watch_ignored, read_journal,
    shoot_erase_eligible, staging_name, Decoded, FailReason, ImportState, JournalError,
    MtimeGranularity, Record, RootId, ScanOptions, Scanner, ShootId, ShootView, SourceIdentity,
    SourceMatch, StateDetail, TornTail, JOURNAL_MAGIC, JOURNAL_VERSION, MAX_PAYLOAD,
    ROOT_MARKER_NAME,
};

// ---- helpers ----

fn shoot() -> ShootId {
    ShootId::from_bytes([0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef])
}

fn root() -> RootId {
    RootId::parse("fr-00112233445566aa").unwrap()
}

/// A scratch directory under the workspace `target/test-scratch`, emptied first.
fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/test-scratch")
        .join(format!("import-journal-{name}"));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn source() -> SourceIdentity {
    SourceIdentity {
        path: PathBuf::from("/Volumes/CARD/DCIM/100CANON/IMG_0001.JPG"),
        len: 4_194_304,
        mtime_secs: 1_762_000_000,
        mtime_nanos: 123_456_789,
        granularity: MtimeGranularity::TwoSecond,
        device: 0x1234_5678_9abc,
    }
}

fn state(entry: u32, detail: StateDetail) -> Record {
    Record::State {
        shoot: shoot(),
        entry,
        detail,
    }
}

fn every_detail() -> Vec<StateDetail> {
    vec![
        StateDetail::Intent,
        StateDetail::Staged {
            len: 4_194_304,
            blake3: [0xab; 32],
        },
        StateDetail::Published { file_key: [7; 16] },
        StateDetail::Verified,
        StateDetail::Cataloged { photo_id: 42 },
        StateDetail::Erased,
        StateDetail::Duplicate { photo_id: -9 },
        StateDetail::Failed {
            reason: FailReason::Io,
            text: Some("disk unplugged".into()),
        },
        StateDetail::Failed {
            reason: FailReason::VerifyMismatch,
            text: None,
        },
        StateDetail::Cancelled,
    ]
}

fn every_record() -> Vec<Record> {
    let mut out = vec![
        Record::ShootOpened {
            shoot: shoot(),
            root: root(),
            created: 1_762_000_123,
            erase_requested: true,
        },
        Record::Intent {
            shoot: shoot(),
            entry: 0,
            source: source(),
            destination: PathBuf::from("/Users/josh/Pictures/2026/IMG_0001.JPG"),
        },
    ];
    out.extend(every_detail().into_iter().map(|d| state(0, d)));
    out.push(Record::Sealed {
        shoot: shoot(),
        file_count: 1,
    });
    out
}

fn journal(records: &[Record]) -> Vec<u8> {
    let mut bytes = encode_header().to_vec();
    for r in records {
        bytes.extend(encode_frame(r));
    }
    bytes
}

fn view(sealed: Option<u32>, entries: Vec<ImportState>) -> ShootView {
    ShootView {
        shoot: shoot(),
        root: root(),
        erase_requested: true,
        sealed,
        entries,
    }
}

// ---- framing ----

#[test]
fn header_is_magic_version_one_and_zero_flags() {
    let h = encode_header();
    assert_eq!(&h[..8], b"FOTJRNL\0");
    assert_eq!(h[..8], JOURNAL_MAGIC);
    assert_eq!(u16::from_le_bytes([h[8], h[9]]), JOURNAL_VERSION);
    assert_eq!(JOURNAL_VERSION, 1);
    assert!(h[10..].iter().all(|&b| b == 0));
    assert_eq!(MAX_PAYLOAD, 1_048_576);
}

#[test]
fn every_record_kind_and_state_detail_round_trips() {
    let records = every_record();
    let bytes = journal(&records);
    let decoded = decode_journal(&bytes).unwrap();
    assert_eq!(
        decoded,
        Decoded {
            records: records.clone(),
            valid_len: bytes.len() as u64,
            torn: None,
        }
    );
    for r in &records {
        assert_eq!(&decode_payload(&encode_payload(r)).unwrap(), r);
    }
}

#[test]
fn frame_check_is_blake3_prefix_over_length_and_payload() {
    let r = &every_record()[0];
    let frame = encode_frame(r);
    let payload = encode_payload(r);
    assert_eq!(&frame[..4], &(payload.len() as u32).to_le_bytes());
    assert_eq!(&frame[4..4 + payload.len()], &payload[..]);
    let mut hasher = blake3::Hasher::new();
    hasher.update(&frame[..4 + payload.len()]);
    assert_eq!(
        &frame[4 + payload.len()..],
        &hasher.finalize().as_bytes()[..16]
    );
}

fn assert_torn(bytes: &[u8], prefix_records: usize, valid_len: usize) {
    let all = every_record();
    let d = decode_journal(bytes).unwrap();
    assert_eq!(d.records, all[..prefix_records].to_vec());
    assert_eq!(d.valid_len, valid_len as u64);
    assert_eq!(
        d.torn,
        Some(TornTail {
            offset: valid_len as u64,
            bytes: (bytes.len() - valid_len) as u64,
        })
    );
}

#[test]
fn torn_tail_with_one_to_three_length_bytes() {
    let all = every_record();
    let good = journal(&all[..3]);
    let next = encode_frame(&all[3]);
    for n in 1..=3 {
        let mut bytes = good.clone();
        bytes.extend_from_slice(&next[..n]);
        assert_torn(&bytes, 3, good.len());
    }
}

#[test]
fn torn_tail_with_short_payload() {
    let all = every_record();
    let good = journal(&all[..3]);
    let next = encode_frame(&all[3]);
    for cut in [4, 5, next.len() - 17, next.len() - 1] {
        let mut bytes = good.clone();
        bytes.extend_from_slice(&next[..cut]);
        assert_torn(&bytes, 3, good.len());
    }
}

#[test]
fn torn_tail_with_final_check_mismatch() {
    let all = every_record();
    let good = journal(&all[..3]);
    let mut bytes = good.clone();
    let mut next = encode_frame(&all[3]);
    let last = next.len() - 1;
    next[last] ^= 0xff;
    bytes.extend(next);
    assert_torn(&bytes, 3, good.len());
}

#[test]
fn non_final_check_mismatch_is_corrupt() {
    let all = every_record();
    let good = journal(&all[..3]);
    let mut bytes = good.clone();
    let mut next = encode_frame(&all[3]);
    next[6] ^= 0x01;
    bytes.extend(next);
    bytes.extend(encode_frame(&all[4]));
    match decode_journal(&bytes) {
        Err(JournalError::Corrupt { offset, .. }) => assert_eq!(offset, good.len() as u64),
        other => panic!("expected Corrupt, got {other:?}"),
    }
}

#[test]
fn zero_or_oversized_length_with_bytes_following_is_corrupt() {
    let good = journal(&every_record()[..1]);
    for len in [0u32, MAX_PAYLOAD + 1] {
        let mut bytes = good.clone();
        bytes.extend_from_slice(&len.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 40]);
        assert!(matches!(
            decode_journal(&bytes),
            Err(JournalError::Corrupt { offset, .. }) if offset == good.len() as u64
        ));
    }
}

#[test]
fn undecodable_payload_with_a_valid_check_is_corrupt() {
    let good = journal(&every_record()[..1]);
    let mut unknown_kind = encode_payload(&every_record()[0]);
    unknown_kind[0] = 9;
    let mut bad_state = encode_payload(&state(0, StateDetail::Verified));
    let last = bad_state.len() - 1;
    bad_state[last] = 10;
    let mut other_family = encode_payload(&every_record()[1]);
    // Tag 7 is the first field after kind (1), tag 1 (5 + 8) and tag 2 (5 + 4);
    // its form byte sits after its own 5 byte field header.
    let form_at = 1 + 13 + 9 + 5;
    assert_eq!(other_family[form_at - 5], 7);
    other_family[form_at] = if cfg!(windows) { 1 } else { 2 };
    for payload in [unknown_kind, bad_state, other_family] {
        let mut bytes = good.clone();
        bytes.extend(frame_payload(&payload));
        assert!(matches!(
            decode_journal(&bytes),
            Err(JournalError::Corrupt { offset, .. }) if offset == good.len() as u64
        ));
    }
}

#[test]
fn torn_header_empty_and_ten_byte_prefix_give_zero_records() {
    let empty = decode_journal(&[]).unwrap();
    assert!(empty.records.is_empty());
    assert_eq!(empty.valid_len, 0);
    assert_eq!(empty.torn, None);

    let ten = decode_journal(&encode_header()[..10]).unwrap();
    assert!(ten.records.is_empty());
    assert_eq!(ten.valid_len, 0);
    assert_eq!(
        ten.torn,
        Some(TornTail {
            offset: 0,
            bytes: 10
        })
    );
}

#[test]
fn bad_magic_is_not_a_journal() {
    let mut bytes = journal(&every_record());
    bytes[0] = b'X';
    assert!(matches!(
        decode_journal(&bytes),
        Err(JournalError::NotAJournal)
    ));
    assert!(matches!(
        decode_journal(b"PNG"),
        Err(JournalError::NotAJournal)
    ));
}

#[test]
fn version_zero_flags_and_reserved_are_corrupt() {
    for (at, offset) in [(8usize, 8u64), (10, 10), (12, 12)] {
        let mut bytes = journal(&every_record()[..1]);
        bytes[8] = if at == 8 { 0 } else { 1 };
        if at != 8 {
            bytes[at] = 1;
        }
        assert!(matches!(
            decode_journal(&bytes),
            Err(JournalError::Corrupt { offset: o, .. }) if o == offset
        ));
    }
}

#[test]
fn future_version_file_is_refused_and_left_unchanged() {
    let dir = scratch("version-too-new");
    let path = dir.join("0123456789abcdef.fjournal");
    let mut bytes = journal(&every_record());
    bytes[8..10].copy_from_slice(&2u16.to_le_bytes());
    fs::write(&path, &bytes).unwrap();
    let before = fs::read(&path).unwrap();
    let before_len = fs::metadata(&path).unwrap().len();

    match read_journal(&path) {
        Err(JournalError::VersionTooNew { found, supported }) => {
            assert_eq!((found, supported), (2, 1));
        }
        other => panic!("expected VersionTooNew, got {other:?}"),
    }

    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(fs::metadata(&path).unwrap().len(), before_len);
    let _ = fs::remove_dir_all(&dir);
}

// ---- ImportState ----

#[test]
fn import_state_code_token_round_trip_and_rejects_zero_and_ten() {
    let tokens = [
        "intent",
        "staged",
        "published",
        "verified",
        "cataloged",
        "erased",
        "duplicate",
        "failed",
        "cancelled",
    ];
    for (i, s) in ImportState::ALL.iter().enumerate() {
        assert_eq!(s.code() as usize, i + 1);
        assert_eq!(s.token(), tokens[i]);
        assert_eq!(ImportState::from_code(s.code()), Some(*s));
    }
    assert_eq!(ImportState::from_code(0), None);
    assert_eq!(ImportState::from_code(10), None);
}

#[test]
fn terminal_and_erase_eligible_flags_match_section_1() {
    use ImportState::*;
    let terminal: Vec<_> = ImportState::ALL
        .into_iter()
        .filter(|s| s.is_terminal())
        .collect();
    assert_eq!(terminal, [Erased, Duplicate, Failed, Cancelled]);
    let eligible: Vec<_> = ImportState::ALL
        .into_iter()
        .filter(|s| s.is_erase_eligible())
        .collect();
    assert_eq!(eligible, [Cataloged, Erased, Duplicate]);
}

#[test]
fn fail_reason_codes_and_tokens() {
    let want = [
        (1, "source_changed"),
        (2, "verify_mismatch"),
        (3, "destination_collision"),
        (4, "disk_full"),
        (5, "io"),
        (6, "source_missing"),
        (7, "erase_source_changed"),
        (8, "erase_destination_missing"),
        (9, "erase_destination_changed"),
    ];
    for (r, (code, token)) in FailReason::ALL.iter().zip(want) {
        assert_eq!((r.code(), r.token()), (code, token));
        assert_eq!(FailReason::from_code(code), Some(*r));
    }
    assert_eq!(FailReason::from_code(0), None);
    assert_eq!(FailReason::from_code(10), None);
    assert_eq!(FailReason::ALL.len(), 9);
}

#[test]
fn can_advance_to_matches_section_2_for_all_81_pairs() {
    // Rows: from, in code order. Columns: to, in code order
    // intent staged published verified cataloged erased duplicate failed cancelled.
    const T: bool = true;
    const F: bool = false;
    const EXPECTED: [[bool; 9]; 9] = [
        [F, T, F, F, F, F, T, T, T], // intent
        [F, F, T, F, F, F, T, T, T], // staged
        [F, F, F, T, F, F, F, T, T], // published
        [F, F, F, F, T, F, F, T, T], // verified
        [F, F, F, F, F, T, F, T, F], // cataloged
        [F, F, F, F, F, F, F, F, F], // erased
        [F, F, F, F, F, F, F, F, F], // duplicate
        [F, F, F, F, F, F, F, F, F], // failed
        [F, F, F, F, F, F, F, F, F], // cancelled
    ];
    let mut allowed = 0;
    for (from, row) in ImportState::ALL.iter().zip(EXPECTED.iter()) {
        for (to, want) in ImportState::ALL.iter().zip(row.iter()) {
            assert_eq!(from.can_advance_to(*to), *want, "{from} -> {to}");
            if *want {
                allowed += 1;
            }
        }
        assert!(!from.can_advance_to(*from));
    }
    assert_eq!(allowed, 16);
}

// ---- source identity ----

#[test]
fn source_compare_fine_granularity() {
    let mut a = source();
    a.granularity = MtimeGranularity::Fine;
    assert_eq!(a.compare(&a.clone()), SourceMatch::Same);
    let mut b = a.clone();
    b.mtime_nanos += 1;
    assert_eq!(a.compare(&b), SourceMatch::Changed);
    let mut b = a.clone();
    b.mtime_secs += 3600;
    assert_eq!(a.compare(&b), SourceMatch::Changed);
    let mut b = a.clone();
    b.len += 1;
    assert_eq!(a.compare(&b), SourceMatch::Changed);
    let mut b = a.clone();
    b.device += 1;
    assert_eq!(a.compare(&b), SourceMatch::Changed);
    let mut b = a.clone();
    b.path = PathBuf::from("/Volumes/CARD 1/DCIM/100CANON/IMG_0001.JPG");
    assert_eq!(a.compare(&b), SourceMatch::Changed);
}

#[test]
fn source_compare_two_second_granularity_and_hour_shift() {
    let a = source();
    let at = |delta: i64, nanos: u32| {
        let mut b = a.clone();
        b.mtime_secs += delta;
        b.mtime_nanos = nanos;
        a.compare(&b)
    };
    assert_eq!(at(0, 0), SourceMatch::Same);
    assert_eq!(at(2, 999), SourceMatch::Same);
    assert_eq!(at(-2, 5), SourceMatch::Same);
    assert_eq!(at(3, 0), SourceMatch::Changed);
    assert_eq!(at(3600, 0), SourceMatch::NeedsContentCheck);
    assert_eq!(at(-3600, 0), SourceMatch::NeedsContentCheck);
    assert_eq!(at(3602, 0), SourceMatch::NeedsContentCheck);
    assert_eq!(at(7198, 0), SourceMatch::NeedsContentCheck);
    assert_eq!(at(3603, 0), SourceMatch::Changed);
    assert_eq!(at(1800, 0), SourceMatch::Changed);
    let mut b = a.clone();
    b.mtime_secs += 3600;
    b.len += 1;
    assert_eq!(a.compare(&b), SourceMatch::Changed);
}

// ---- staging name and shoot id ----

#[test]
fn shoot_id_hex_round_trip_and_rejections() {
    let s = shoot();
    assert_eq!(s.to_hex(), "0123456789abcdef");
    assert_eq!(ShootId::parse_hex("0123456789abcdef"), Some(s));
    assert_eq!(
        s.as_bytes(),
        &[0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef]
    );
    for bad in [
        "0123456789ABCDEF",
        "0123456789abcde",
        "0123456789abcdef0",
        "0123456789abcdeg",
        "",
    ] {
        assert_eq!(ShootId::parse_hex(bad), None, "{bad}");
    }
}

#[test]
fn staging_name_round_trip_and_rejections() {
    let name = staging_name(shoot(), 7);
    assert_eq!(name, ".fotella-import-0123456789abcdef-00000007.part");
    assert!(is_staging_name(&name));
    assert_eq!(parse_staging_name(&name), Some((shoot(), 7)));
    for entry in [0, 99_999_999, 100_000_000, u32::MAX] {
        assert_eq!(
            parse_staging_name(&staging_name(shoot(), entry)),
            Some((shoot(), entry))
        );
    }
    for bad in [
        ".fotella-import-0123456789abcdef-0000007.part",
        ".fotella-import-0123456789abcdef-000000007.part",
        ".fotella-import-0123456789ABCDEF-00000007.part",
        ".fotella-import-0123456789abcde-00000007.part",
        ".fotella-import-0123456789abcdef-0000000x.part",
        ".fotella-import-0123456789abcdef-+0000007.part",
        ".fotella-import-0123456789abcdef-00000007.PART",
        ".fotella-import-0123456789abcdef-00000007.part.tmp",
        "fotella-import-0123456789abcdef-00000007.part",
        ".fotella-import-0123456789abcdef00000007.part",
        "IMG_0001.part",
    ] {
        assert!(!is_staging_name(bad), "{bad}");
    }
}

#[test]
fn scanner_ignores_a_staging_file_next_to_a_photo() {
    let dir = scratch("scanner-staging");
    fs::write(dir.join("IMG_0001.jpg"), b"jpeg").unwrap();
    fs::write(dir.join(staging_name(shoot(), 0)), b"partial").unwrap();
    let found = Scanner::new(ScanOptions::default()).scan(&dir).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].path.file_name().unwrap(), "IMG_0001.jpg");
    assert_eq!(found[0].extension, "jpg");
    let _ = fs::remove_dir_all(&dir);
}

// ---- watcher ----

#[test]
fn watch_ignores_staging_sidecar_temporaries_and_root_marker() {
    assert!(is_watch_ignored(&staging_name(shoot(), 3)));
    assert!(is_watch_ignored(".fotella.ini.4242-1.tmp"));
    assert!(is_watch_ignored(ROOT_MARKER_NAME));
    assert!(is_watch_ignored(".fotella-root"));
    for kept in [
        "IMG_0001.jpg",
        ".fotella.ini",
        ".fotella.ini.4242-1.tmp.jpg",
        "keep.txt.1-1.tmp",
        ".fotella-root.bak",
        ".fotella-exports",
    ] {
        assert!(!is_watch_ignored(kept), "{kept}");
    }
}

// ---- root identity ----

#[test]
fn root_id_parse_and_marker_round_trip() {
    let r = root();
    assert_eq!(r.as_str(), "fr-00112233445566aa");
    assert_eq!(
        r.marker_contents(),
        "fotella-root v1\nfr-00112233445566aa\n"
    );
    assert_eq!(RootId::from_marker_contents(&r.marker_contents()), Some(r));
    assert_eq!(ROOT_MARKER_NAME, ".fotella-root");
}

#[test]
fn root_id_rejections() {
    for bad in [
        "fr-00112233445566AA",
        "fr-00112233445566a",
        "fr-00112233445566aab",
        "FR-00112233445566aa",
        "00112233445566aa",
        "fr-0011223344556zaa",
        "",
    ] {
        assert_eq!(RootId::parse(bad), None, "{bad}");
    }
    for bad in [
        "fotella-root v1\nfr-00112233445566aa",
        "fotella-root v1\r\nfr-00112233445566aa\r\n",
        "fotella-root v2\nfr-00112233445566aa\n",
        "fotella-root v1\nfr-00112233445566aa\n\n",
        "fotella-root v1\n fr-00112233445566aa\n",
        "fr-00112233445566aa\n",
    ] {
        assert_eq!(RootId::from_marker_contents(bad), None, "{bad:?}");
    }
}

// ---- erase eligibility ----

#[test]
fn erase_eligibility_section_12_rows() {
    use ImportState::*;
    // shoot not sealed
    assert!(!shoot_erase_eligible(&view(None, vec![Cataloged])));
    // sealed, zero entries
    assert!(!shoot_erase_eligible(&view(Some(0), vec![])));
    // sealed, entry count differs from the sealed file count
    assert!(!shoot_erase_eligible(&view(Some(2), vec![Cataloged])));
    assert!(!shoot_erase_eligible(&view(
        Some(1),
        vec![Cataloged, Cataloged]
    )));
    // any entry intent, staged, published, verified, failed or cancelled
    for blocker in [Intent, Staged, Published, Verified, Failed, Cancelled] {
        assert!(!shoot_erase_eligible(&view(
            Some(3),
            vec![Cataloged, blocker, Duplicate]
        )));
    }
    // sealed, counts match, every entry cataloged, erased or duplicate
    assert!(shoot_erase_eligible(&view(
        Some(3),
        vec![Cataloged, Erased, Duplicate]
    )));
}

#[test]
fn erase_eligibility_of_each_state_alone_in_a_sealed_one_entry_shoot() {
    for s in ImportState::ALL {
        let want = matches!(
            s,
            ImportState::Cataloged | ImportState::Erased | ImportState::Duplicate
        );
        assert_eq!(shoot_erase_eligible(&view(Some(1), vec![s])), want, "{s}");
    }
}

#[test]
fn one_cataloged_and_one_staged_entry_blocks_the_shoot() {
    use ImportState::*;
    assert!(!shoot_erase_eligible(&view(
        Some(2),
        vec![Cataloged, Staged]
    )));
}

// ---- shoot view fold ----

#[test]
fn shoot_view_folds_latest_state_per_entry() {
    let opened = every_record()[0].clone();
    let intent = |entry| Record::Intent {
        shoot: shoot(),
        entry,
        source: source(),
        destination: PathBuf::from(format!("/lib/{entry}.jpg")),
    };
    let records = vec![
        opened,
        intent(0),
        intent(1),
        Record::Sealed {
            shoot: shoot(),
            file_count: 2,
        },
        state(0, StateDetail::Cataloged { photo_id: 1 }),
        state(1, StateDetail::Duplicate { photo_id: 1 }),
    ];
    let v = ShootView::from_records(&records).unwrap();
    assert_eq!(
        v,
        ShootView {
            shoot: shoot(),
            root: root(),
            erase_requested: true,
            sealed: Some(2),
            entries: vec![ImportState::Cataloged, ImportState::Duplicate],
        }
    );
    assert!(shoot_erase_eligible(&v));

    let mut unknown = records.clone();
    unknown.push(state(5, StateDetail::Verified));
    assert!(matches!(
        ShootView::from_records(&unknown),
        Err(JournalError::Corrupt { offset: 6, .. })
    ));
    assert!(matches!(
        ShootView::from_records(&records[1..]),
        Err(JournalError::Corrupt { .. })
    ));
}
