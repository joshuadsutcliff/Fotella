//! Phase 4 increment 1: the compound journal entry, its grammar and its checks.
//! Contract `docs/2026-11-04-phase-4-edit-journal-and-render-contract.md`,
//! sections 3, 4, 5 and 14, and requirements Q1, Q2, Q3, Q5, Q10, Q12, Q17 and Q18.

use fotella_catalog::LosslessIni;
use fotella_edit::sidecar::{parse_entries, serialize_entry};
use fotella_edit::{
    copy_records, migrate_final_crop, move_records, read_record, read_stack, write_record,
    write_stack, Applied, CropRect, EditError, EditStack, FilmGrain, FilteredBw, FinalCropStack,
    Flip, FloatStack, FocalBw, Frame, Glow, GraduatedTint, JournalEntry, Levels, NeutralBalance,
    Op, OpKind, Patch, RedEye, RetouchStack, Rotate, SoftFocus, StackRecord, TextBox, Tint,
    Vignette, GROUP_ENTRY_WORD, JOURNAL_VERSION, JOURNAL_VERSION_KEY,
};

const F: &str = "a.jpg";

fn reparse(ini: &LosslessIni) -> LosslessIni {
    LosslessIni::parse(&ini.to_string_lossless())
}

fn retouch() -> Op {
    let patch = Patch::new([0.5, 0.5], [0.2, 0.2], 0.05, 0.02, 1.0).unwrap();
    Op::Retouch(RetouchStack::from_patches(vec![patch]).unwrap())
}

/// A valid edit section, with `undo` and `redo` as the bodies of those sections.
fn sidecar(undo: &str, redo: &str) -> String {
    format!(
        "[a.jpg]\r\nstar=yes\r\n\r\n\
         [fotella.edit:a.jpg]\r\nexposure=0.5\r\n\r\n\
         [fotella.undo:a.jpg]\r\n{undo}\r\n\
         [fotella.redo:a.jpg]\r\n{redo}\r\n\
         [album]\r\nname=Holiday\r\n"
    )
}

/// The lines of one section, header included, so history bytes can be compared.
fn section_text(text: &str, name: &str) -> String {
    let header = format!("[{name}]");
    let Some(start) = text.find(&header) else {
        return String::new();
    };
    let body = &text[start + header.len()..];
    let end = body.find("\r\n[").map_or(body.len(), |at| at + 2);
    text[start..start + header.len() + end].to_string()
}

/// Everything Q17 asks of a refused history, on V1, V2 and V3 alike.
fn assert_history_refused(text: &str, section: &str, needle: &str) {
    // V1, through both readers.
    let ini = LosslessIni::parse(text);
    let stack = read_stack(&ini, F).unwrap();
    assert_eq!(ini.to_string_lossless(), text, "a read writes nothing");
    assert_eq!(
        stack.ops(),
        vec![Op::Exposure(0.5)],
        "the valid ops are read"
    );
    assert!(stack.journal().is_empty() && stack.redo_stack().is_empty());
    let reason = stack.history_refusal().expect("the history is flagged");
    assert!(
        reason.contains(section) && reason.contains(needle),
        "{reason:?} names {section:?} and {needle:?}"
    );

    let mut undone = stack.clone();
    assert_eq!(undone.undo().unwrap(), None, "undo is off");
    assert_eq!(undone.redo().unwrap(), None, "redo is off");

    // Writing it unchanged leaves the whole file as it was.
    let mut written = LosslessIni::parse(text);
    write_stack(&mut written, F, &stack);
    assert_eq!(written.to_string_lossless(), text, "write_stack");
    let record = read_record(&ini, F).unwrap();
    let mut written = LosslessIni::parse(text);
    write_record(&mut written, F, &record);
    assert_eq!(written.to_string_lossless(), text, "write_record");

    // A new edit reaches the edit section, leaves both history sections alone,
    // and adds no undo step.
    let mut edited = stack.clone();
    edited.set(Op::Contrast(1.2)).unwrap();
    assert!(edited.journal().is_empty(), "no undo step for it");
    let mut written = LosslessIni::parse(text);
    write_stack(&mut written, F, &edited);
    let out = written.to_string_lossless();
    assert!(out.contains("contrast=1.2"));
    for name in ["fotella.undo:a.jpg", "fotella.redo:a.jpg"] {
        assert_eq!(section_text(&out, name), section_text(text, name), "{name}");
    }
    let mut grouped = stack.clone();
    grouped
        .set_group([Op::Contrast(1.2), Op::Saturation(1.3)])
        .unwrap();
    assert!(grouped.journal().is_empty(), "a group adds no step either");
}

/// The same history, under the V2 and V3 version keys.
fn assert_history_refused_on_float(text: &str) {
    for version in ["2", "3"] {
        let versioned = text.replace(
            "[fotella.edit:a.jpg]\r\n",
            &format!(
                "[fotella.edit:a.jpg]\r\nschema_version={version}\r\nrender_version={version}\r\n"
            ),
        );
        let ini = LosslessIni::parse(&versioned);
        let record = read_record(&ini, F).unwrap();
        let (ops, flag) = match &record {
            StackRecord::V2(s) => (s.ops(), s.history_refusal().map(str::to_owned)),
            StackRecord::V3(s) => (s.ops(), s.history_refusal().map(str::to_owned)),
            StackRecord::V1(_) => panic!("version {version} read as V1"),
        };
        assert_eq!(ops, vec![Op::Exposure(0.5)]);
        assert!(flag.is_some(), "version {version} is flagged");
        let mut written = LosslessIni::parse(&versioned);
        write_record(&mut written, F, &record);
        assert_eq!(written.to_string_lossless(), versioned, "version {version}");
    }
}

const PLAIN: &str = "exposure:0.5:~";
const MEMBER_A: &str = "contrast:1.2:~";
const MEMBER_B: &str = "saturation:1.3:~";

/// Every entry the reader must refuse, with the section it sits in and a word the
/// flag must carry. Section 3's table, section 14's list and Q18's falsifiers.
fn refusals() -> Vec<(&'static str, String, &'static str)> {
    let m = "journal_version=2\r\n";
    vec![
        (
            "too new",
            "journal_version=3\r\n0=exposure:0.5:~\r\n".into(),
            "journal_version",
        ),
        (
            "not an integer",
            "journal_version=abc\r\n".into(),
            "journal_version",
        ),
        (
            "floor",
            "journal_version=0\r\n0=exposure:0.5:~\r\n".into(),
            "journal_version",
        ),
        ("unknown word", format!("{m}0=@future:a:b\r\n"), "@future"),
        ("bare word", format!("{m}0=@group\r\n"), "@group"),
        (
            "count one",
            format!("{m}0=@group:1\r\n1={MEMBER_A}\r\n"),
            "@group:1",
        ),
        ("count zero", format!("{m}0=@group:0\r\n"), "@group:0"),
        (
            "spelled count",
            format!("{m}0=@group:02\r\n1={MEMBER_A}\r\n2={MEMBER_B}\r\n"),
            "@group:02",
        ),
        (
            "trailing part",
            format!("{m}0=@group:2:x\r\n1={MEMBER_A}\r\n2={MEMBER_B}\r\n"),
            "@group:2:x",
        ),
        (
            "short group",
            format!("{m}0=@group:2\r\n1={MEMBER_A}\r\n"),
            "following",
        ),
        (
            "huge count",
            format!("{m}0=@group:18446744073709551615\r\n1={MEMBER_A}\r\n"),
            "following",
        ),
        (
            "nested header",
            format!("{m}0=@group:2\r\n1=@group:2\r\n2={MEMBER_A}\r\n3={MEMBER_B}\r\n"),
            "@group:2",
        ),
        (
            "repeated kind",
            format!("{m}0=@group:2\r\n1={MEMBER_A}\r\n2=contrast:1.4:1.2\r\n"),
            "repeats",
        ),
        (
            "no marker",
            format!("0=@group:2\r\n1={MEMBER_A}\r\n2={MEMBER_B}\r\n"),
            "journal_version=2",
        ),
        (
            "marker one",
            format!("journal_version=1\r\n0=@group:2\r\n1={MEMBER_A}\r\n2={MEMBER_B}\r\n"),
            "journal_version=2",
        ),
        (
            "two markers",
            format!("{m}journal_version=2\r\n0={PLAIN}\r\n"),
            "more than once",
        ),
        (
            "gap",
            format!("0={PLAIN}\r\n1={MEMBER_A}\r\n3={MEMBER_B}\r\n"),
            "contiguous",
        ),
        (
            "duplicate",
            format!("0={PLAIN}\r\n1={MEMBER_A}\r\n1={MEMBER_B}\r\n"),
            "contiguous",
        ),
        (
            "no zero",
            format!("1={PLAIN}\r\n2={MEMBER_A}\r\n"),
            "contiguous",
        ),
        (
            "spelled key",
            format!("0={PLAIN}\r\n01={MEMBER_A}\r\n"),
            "contiguous",
        ),
        (
            "signed key",
            format!("0={PLAIN}\r\n+1={MEMBER_A}\r\n"),
            "contiguous",
        ),
        (
            "key past usize",
            format!("0={PLAIN}\r\n18446744073709551616={MEMBER_A}\r\n"),
            "contiguous",
        ),
        (
            "merge",
            format!("{m}0={PLAIN}\r\n1=@group:2\r\n2={MEMBER_A}\r\n4={MEMBER_B}\r\n"),
            "contiguous",
        ),
        ("unknown kind", "0=nonsense:1:~\r\n".into(), "nonsense"),
        (
            "bad value",
            "0=exposure:not-a-number:~\r\n".into(),
            "not-a-number",
        ),
        ("missing part", "0=exposure:0.5\r\n".into(), "exposure:0.5"),
    ]
}

#[test]
fn every_malformed_undo_entry_flags_the_history_and_spares_the_record() {
    for (case, body, needle) in refusals() {
        eprintln!("case: {case}");
        let text = sidecar(&body, "0=contrast:1.5:~\r\n");
        assert_history_refused(&text, "fotella.undo:a.jpg", needle);
        assert_history_refused_on_float(&text);
    }
}

#[test]
fn every_malformed_redo_entry_flags_the_history_and_spares_the_record() {
    for (case, body, needle) in refusals() {
        eprintln!("case: {case}");
        let text = sidecar("0=exposure:0.5:~\r\n", &body);
        assert_history_refused(&text, "fotella.redo:a.jpg", needle);
        assert_history_refused_on_float(&text);
    }
}

/// Section 3's table names the error for each row, so check the type, not only the
/// flag's words.
#[test]
fn refusals_carry_the_contract_error() {
    let parse = |lines: &[(&'static str, &'static str)]| parse_entries(lines);
    for value in ["3", "abc", "0", "-1", "02", ""] {
        let lines = [(JOURNAL_VERSION_KEY, value), ("0", "exposure:0.5:~")];
        assert_eq!(
            parse(&lines).unwrap_err(),
            EditError::UnsupportedVersion {
                key: "journal_version",
                value: value.to_string()
            },
            "{value:?}"
        );
    }
    // The version is checked before any entry parses.
    assert!(matches!(
        parse(&[("0", "nonsense"), (JOURNAL_VERSION_KEY, "3")]),
        Err(EditError::UnsupportedVersion { .. })
    ));
    for lines in [
        vec![("0", "exposure:0.5:~"), ("2", "contrast:1.2:~")],
        vec![("0", "exposure:0.5:~"), ("0", "contrast:1.2:~")],
        vec![("1", "exposure:0.5:~")],
        vec![("0", "@group:2"), ("1", MEMBER_A), ("2", MEMBER_B)],
        vec![
            (JOURNAL_VERSION_KEY, "1"),
            ("0", "@group:2"),
            ("1", MEMBER_A),
            ("2", MEMBER_B),
        ],
        vec![(JOURNAL_VERSION_KEY, "2"), ("0", "@future:a:b")],
    ] {
        assert!(
            matches!(parse(&lines), Err(EditError::Parse(_))),
            "{lines:?}"
        );
    }
}

/// The frontier review's defect: a dropped member must not take a later unrelated
/// edit into its group.
#[test]
fn a_gap_never_merges_a_later_edit_into_a_group() {
    let text = sidecar(
        "journal_version=2\r\n0=exposure:0.5:~\r\n1=@group:2\r\n2=contrast:1.2:~\r\n4=saturation:1.3:~\r\n",
        "",
    );
    let stack = read_stack(&LosslessIni::parse(&text), F).unwrap();
    assert!(stack.journal().is_empty(), "no group was built");
    assert!(stack.history_refusal().unwrap().contains("found 4"));
}

#[test]
fn a_clean_file_carries_no_flag_and_the_flag_is_never_written() {
    let text = sidecar("0=exposure:0.5:~\r\n", "0=contrast:1.5:~\r\n");
    let stack = read_stack(&LosslessIni::parse(&text), F).unwrap();
    assert_eq!(stack.history_refusal(), None);
    assert_eq!(stack.journal().len(), 1);
    assert_eq!(stack.redo_stack().len(), 1);

    let refused = sidecar("0=nonsense\r\n", "");
    let flagged = read_stack(&LosslessIni::parse(&refused), F).unwrap();
    let mut ini = LosslessIni::parse(&refused);
    write_stack(&mut ini, F, &flagged);
    let out = ini.to_string_lossless();
    assert!(!out.contains("refus") && !out.contains("history"));
}

/// The contract's version-accept row: neither `1` nor a groupless `2` is refused,
/// and the next write removes either marker.
#[test]
fn a_marker_with_no_group_reads_and_the_next_write_drops_it() {
    for version in ["1", "2"] {
        let text = sidecar(
            &format!("journal_version={version}\r\n0=exposure:0.5:~\r\n"),
            "",
        );
        let stack = read_stack(&LosslessIni::parse(&text), F).unwrap();
        assert_eq!(stack.history_refusal(), None, "version {version}");
        assert_eq!(stack.journal().len(), 1);
        let mut ini = LosslessIni::parse(&text);
        write_stack(&mut ini, F, &stack);
        let out = ini.to_string_lossless();
        assert!(!out.contains("journal_version"), "{out}");
        assert!(out.contains("0=exposure:0.5:~"));
    }
}

#[test]
fn a_non_numeric_key_is_ignored_on_read_and_kept_on_write() {
    let text = sidecar(
        "note=keep me\r\n0=exposure:0.5:~\r\n",
        "0=contrast:1.5:~\r\n",
    );
    let stack = read_stack(&LosslessIni::parse(&text), F).unwrap();
    assert_eq!(stack.history_refusal(), None);
    let mut ini = LosslessIni::parse(&text);
    write_stack(&mut ini, F, &stack);
    assert_eq!(ini.to_string_lossless(), text);
}

/// An edit section that cannot be read still refuses the record, and a version
/// failure is reported as itself.
#[test]
fn an_edit_section_failure_and_a_version_failure_report_as_themselves() {
    let bad_op = "[fotella.edit:a.jpg]\r\nexposure=nope\r\n";
    assert!(matches!(
        read_stack(&LosslessIni::parse(bad_op), F),
        Err(EditError::Parse(_))
    ));
    assert!(matches!(
        read_record(&LosslessIni::parse(bad_op), F),
        Err(EditError::Parse(_))
    ));

    let too_new = "[fotella.edit:a.jpg]\r\nschema_version=9\r\nrender_version=9\r\n";
    assert!(matches!(
        read_record(&LosslessIni::parse(too_new), F),
        Err(EditError::UnsupportedVersion { .. })
    ));
    let mismatch = "[fotella.edit:a.jpg]\r\nschema_version=2\r\nrender_version=3\r\n";
    assert!(matches!(
        read_record(&LosslessIni::parse(mismatch), F),
        Err(EditError::VersionMismatch { .. })
    ));

    // A V3 photo with a malformed journal reads as V3, so nothing downstream has
    // cause to report a wrong render version. read_stack keeps its own refusal.
    let v3 = "[fotella.edit:a.jpg]\r\nschema_version=3\r\nrender_version=3\r\nexposure=0.5\r\n\
              [fotella.undo:a.jpg]\r\n0=nonsense\r\n";
    let record = read_record(&LosslessIni::parse(v3), F).unwrap();
    let StackRecord::V3(stack) = &record else {
        panic!("a V3 record");
    };
    assert!(stack.history_refusal().unwrap().contains("fotella.undo"));
    assert!(matches!(
        read_stack(&LosslessIni::parse(v3), F),
        Err(EditError::WrongRenderVersion { found: 3, .. })
    ));
}

/// A pre-rename history that cannot be read stays put: not moved, not retired.
#[test]
fn a_refused_pre_rename_history_stays_under_its_old_name() {
    let text = "[grainfold.edit:a.jpg]\r\nexposure=0.5\r\n\r\n\
                [grainfold.undo:a.jpg]\r\n0=nonsense\r\n\r\n\
                [grainfold.redo:a.jpg]\r\n0=contrast:1.5:~\r\n";
    let stack = read_stack(&LosslessIni::parse(text), F).unwrap();
    assert_eq!(stack.ops(), vec![Op::Exposure(0.5)]);
    assert!(stack
        .history_refusal()
        .unwrap()
        .contains("grainfold.undo:a.jpg"));
    let mut ini = LosslessIni::parse(text);
    write_stack(&mut ini, F, &stack);
    let out = ini.to_string_lossless();
    assert!(
        out.contains("[fotella.edit:a.jpg]"),
        "the edit section moved"
    );
    assert!(!out.contains("[grainfold.edit:a.jpg]"));
    for name in ["grainfold.undo:a.jpg", "grainfold.redo:a.jpg"] {
        assert_eq!(section_text(&out, name), section_text(text, name), "{name}");
    }
    assert!(!out.contains("[fotella.undo:a.jpg]"));
}

// ---- The grammar as written ----

/// The contract's example, byte for byte.
#[test]
fn a_group_is_written_in_the_contract_grammar() {
    assert_eq!(GROUP_ENTRY_WORD, "@group");
    assert_eq!(JOURNAL_VERSION_KEY, "journal_version");
    assert_eq!(JOURNAL_VERSION, 2);

    let mut stack = EditStack::new();
    stack.set(Op::Rotate(Rotate::Cw90)).unwrap();
    stack.set(Op::Straighten(2.5)).unwrap();
    stack
        .set_group([Op::Straighten(0.0), Op::Rotate(Rotate::None)])
        .unwrap();
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, "IMG_0001.JPG", &stack);
    assert_eq!(
        ini.to_string_lossless(),
        "[fotella.undo:IMG_0001.JPG]\n\
         journal_version=2\n\
         0=rotate:rotate(1):~\n\
         1=straighten:2.5:~\n\
         2=@group:2\n\
         3=rotate:rotate(0):rotate(1)\n\
         4=straighten:0:2.5\n"
            .replace('\n', "\r\n")
    );
    let reread = read_stack(&reparse(&ini), "IMG_0001.JPG").unwrap();
    assert_eq!(reread, stack);
    assert_eq!(reread.journal().len(), 3, "three undo steps on five lines");
}

#[test]
fn serialize_entry_writes_a_header_only_for_several_members() {
    let one = JournalEntry::single(Applied {
        op: Op::Exposure(0.5),
        previous: None,
    });
    assert_eq!(serialize_entry(&one), ["exposure:0.5:~"]);
    let mut stack = EditStack::new();
    let group = stack
        .set_group([Op::Saturation(1.3), Op::Contrast(1.2)])
        .unwrap()
        .unwrap();
    assert_eq!(
        serialize_entry(&group),
        ["@group:2", "contrast:1.2:~", "saturation:1.3:~"],
        "members land in canonical order"
    );
}

fn group_stack() -> EditStack {
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack
        .set_group([Op::Contrast(1.2), Op::Exposure(0.75), Op::Saturation(1.3)])
        .unwrap();
    stack.set(Op::Sepia(0.5)).unwrap();
    stack
}

/// A group round-trips under each render version, and the file is byte-stable.
#[test]
fn a_group_round_trips_on_v1_v2_and_v3() {
    let ops = [Op::Contrast(1.2), Op::Saturation(1.3)];

    let mut v1 = EditStack::new();
    v1.set_group(ops.clone()).unwrap();
    let mut v2 = FloatStack::new();
    v2.set_group(ops.clone()).unwrap();
    let mut v3 = FinalCropStack::default();
    v3.set_group(ops.clone()).unwrap();

    for record in [
        StackRecord::V1(v1),
        StackRecord::V2(v2),
        StackRecord::V3(v3),
    ] {
        let mut ini = LosslessIni::parse("");
        write_record(&mut ini, F, &record);
        let text = ini.to_string_lossless();
        assert!(text.contains("journal_version=2"), "{text}");
        assert!(text.contains("=@group:2"), "{text}");
        let back = read_record(&LosslessIni::parse(&text), F).unwrap();
        assert_eq!(back, record);
        let mut again = LosslessIni::parse(&text);
        write_record(&mut again, F, &back);
        assert_eq!(again.to_string_lossless(), text, "parse then write");
    }
}

/// One undo reverses the whole group after a restart, the redo section takes the
/// marker with it, and a redo after another restart reinstates every member.
#[test]
fn a_group_undoes_and_redoes_as_one_step_across_restarts() {
    let stack = group_stack();
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, F, &stack);

    let mut back = read_stack(&reparse(&ini), F).unwrap();
    assert_eq!(back, stack);
    assert_eq!(back.journal().len(), 3);
    assert_eq!(back.undo().unwrap().unwrap().kinds(), [OpKind::Sepia]);

    let undone = back.undo().unwrap().unwrap();
    assert_eq!(
        undone.kinds(),
        [OpKind::Exposure, OpKind::Contrast, OpKind::Saturation],
        "ALL order"
    );
    assert_eq!(undone.applied().len(), 3);
    assert_eq!(back.ops(), vec![Op::Exposure(0.5)], "every member reversed");
    assert_eq!(back.redo_stack().len(), 2);

    // The marker follows the group into the redo section.
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, F, &back);
    let text = ini.to_string_lossless();
    assert!(!section_text(&text, "fotella.undo:a.jpg").contains("journal_version"));
    assert!(section_text(&text, "fotella.redo:a.jpg").contains("journal_version=2"));

    let mut after = read_stack(&LosslessIni::parse(&text), F).unwrap();
    assert_eq!(after, back);
    let redone = after.redo().unwrap().unwrap();
    assert_eq!(redone, undone);
    assert_eq!(
        after.ops(),
        vec![Op::Exposure(0.75), Op::Contrast(1.2), Op::Saturation(1.3)]
    );
    after.redo().unwrap();
    assert_eq!(after, stack, "back where it started");

    // And bytes: the same state writes the same file it did before the undo.
    let mut first = LosslessIni::parse("");
    write_stack(&mut first, F, &stack);
    let mut second = LosslessIni::parse("");
    write_stack(&mut second, F, &after);
    assert_eq!(first.to_string_lossless(), second.to_string_lossless());
}

/// The same restart, through the record types: the grammar is not V1's alone.
macro_rules! group_survives_restarts {
    ($stack:expr, $arm:path) => {{
        let mut stack = $stack;
        stack.set(Op::Exposure(0.5)).unwrap();
        stack
            .set_group([Op::Contrast(1.2), Op::Exposure(0.75)])
            .unwrap();
        let start = stack.ops();

        let mut ini = LosslessIni::parse("");
        write_record(&mut ini, F, &$arm(stack));
        let $arm(mut back) = read_record(&reparse(&ini), F).unwrap() else {
            panic!("the render version moved");
        };
        let undone = back.undo().unwrap().unwrap();
        assert_eq!(undone.kinds(), [OpKind::Exposure, OpKind::Contrast]);
        assert_eq!(back.ops(), vec![Op::Exposure(0.5)]);

        write_record(&mut ini, F, &$arm(back));
        let $arm(mut after) = read_record(&reparse(&ini), F).unwrap() else {
            panic!("the render version moved");
        };
        assert_eq!(after.redo().unwrap().unwrap(), undone);
        assert_eq!(after.ops(), start);
    }};
}

#[test]
fn a_group_undoes_and_redoes_across_restarts_on_v2_and_v3() {
    group_survives_restarts!(FloatStack::new(), StackRecord::V2);
    group_survives_restarts!(FinalCropStack::default(), StackRecord::V3);
}

/// In an existing section the marker lands after the keys already there, not at
/// the top. The reader does not care where it sits, and it still leaves with the
/// last group.
#[test]
fn a_group_added_to_an_existing_section_reads_back() {
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, F, &stack);

    stack
        .set_group([Op::Contrast(1.2), Op::Saturation(1.3)])
        .unwrap();
    write_stack(&mut ini, F, &stack);
    assert_eq!(
        section_text(&ini.to_string_lossless(), "fotella.undo:a.jpg"),
        "[fotella.undo:a.jpg]\r\n0=exposure:0.5:~\r\njournal_version=2\r\n\
         1=@group:2\r\n2=contrast:1.2:~\r\n3=saturation:1.3:~\r\n"
    );
    assert_eq!(read_stack(&reparse(&ini), F).unwrap(), stack);

    stack.undo().unwrap();
    write_stack(&mut ini, F, &stack);
    assert_eq!(
        section_text(&ini.to_string_lossless(), "fotella.undo:a.jpg"),
        "[fotella.undo:a.jpg]\r\n0=exposure:0.5:~\r\n"
    );
    assert_eq!(read_stack(&reparse(&ini), F).unwrap(), stack);
}

/// Shortening the journal removes stale lines and the marker with them.
#[test]
fn undoing_every_group_removes_the_marker_and_the_stale_lines() {
    let mut stack = group_stack();
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, F, &stack);
    stack.undo().unwrap();
    stack.undo().unwrap();
    write_stack(&mut ini, F, &stack);
    let text = ini.to_string_lossless();
    let undo = section_text(&text, "fotella.undo:a.jpg");
    assert_eq!(undo, "[fotella.undo:a.jpg]\r\n0=exposure:0.5:~\r\n");
    let reread = read_stack(&LosslessIni::parse(&text), F).unwrap();
    assert_eq!(reread, stack);
}

/// A sidecar this writer produced with no group is byte-identical after a parse
/// and a write, and matches the form every older build wrote.
#[test]
fn a_group_free_file_is_byte_identical_after_parse_and_write() {
    let text = "; a comment\r\n[a.jpg]\r\nstar=yes\r\n\r\n\
                [fotella.edit:a.jpg]\r\nexposure=0.75\r\nsome_future_key=keep\r\n\r\n\
                [fotella.undo:a.jpg]\r\n1=exposure:0.75:0.5\r\n0=exposure:0.5:~\r\n\r\n\
                [fotella.redo:a.jpg]\r\n0=contrast:1.5:~\r\n\r\n\
                [album]\r\nname=Holiday\r\n";
    let ini = LosslessIni::parse(text);
    let stack = read_stack(&ini, F).unwrap();
    assert_eq!(stack.history_refusal(), None);
    assert_eq!(stack.journal().len(), 2);
    let mut written = LosslessIni::parse(text);
    write_stack(&mut written, F, &stack);
    assert_eq!(written.to_string_lossless(), text);

    let mut fresh = EditStack::new();
    fresh.set(Op::Exposure(0.5)).unwrap();
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, F, &fresh);
    assert_eq!(
        ini.to_string_lossless(),
        "[fotella.edit:a.jpg]\r\nexposure=0.5\r\n[fotella.undo:a.jpg]\r\n0=exposure:0.5:~\r\n"
    );
}

/// A move carries the groups and the marker. A copy starts a new history.
#[test]
fn a_move_keeps_groups_and_a_copy_drops_them() {
    let stack = group_stack();
    let mut src = LosslessIni::parse("");
    write_stack(&mut src, "a.jpg", &stack);
    let original = src.to_string_lossless();

    let mut copied = LosslessIni::parse("");
    copy_records(&src, &mut copied, "a.jpg", "b.jpg").unwrap();
    let text = copied.to_string_lossless();
    assert!(!text.contains("journal_version") && !text.contains("@group"));
    assert!(read_stack(&copied, "b.jpg").unwrap().journal().is_empty());

    let mut dst = LosslessIni::parse("");
    move_records(&mut src, &mut dst, "a.jpg", "b.jpg").unwrap();
    assert!(dst.to_string_lossless().contains("journal_version=2"));
    assert_eq!(read_stack(&dst, "b.jpg").unwrap(), stack);
    assert_eq!(
        section_text(&dst.to_string_lossless(), "fotella.undo:b.jpg"),
        section_text(&original, "fotella.undo:a.jpg").replace("a.jpg", "b.jpg")
    );
}

/// A refused history travels with a move as raw bytes, and is still refused there.
#[test]
fn a_move_carries_a_refused_history_verbatim() {
    let text = sidecar("0=nonsense\r\n", "");
    let mut src = LosslessIni::parse(&text);
    let mut dst = LosslessIni::parse("");
    move_records(&mut src, &mut dst, "a.jpg", "b.jpg").unwrap();
    let moved = read_stack(&dst, "b.jpg").unwrap();
    assert!(moved
        .history_refusal()
        .unwrap()
        .contains("fotella.undo:b.jpg"));
    assert!(dst.to_string_lossless().contains("0=nonsense"));
}

fn identity_of(kind: OpKind) -> Op {
    match kind {
        OpKind::Rotate => Op::Rotate(Rotate::None),
        OpKind::Flip => Op::Flip(Flip::NONE),
        OpKind::Crop => Op::Crop(CropRect::FULL),
        OpKind::Straighten => Op::Straighten(0.0),
        OpKind::RedEye => Op::RedEye(RedEye::EMPTY),
        OpKind::Retouch => Op::Retouch(RetouchStack::new()),
        OpKind::Levels => Op::Levels(Levels::IDENTITY),
        OpKind::Exposure => Op::Exposure(0.0),
        OpKind::Contrast => Op::Contrast(1.0),
        OpKind::FillLight => Op::FillLight(0.0),
        OpKind::Highlights => Op::Highlights(0.0),
        OpKind::Shadows => Op::Shadows(0.0),
        OpKind::WhiteBalance => Op::WhiteBalance(0.0),
        OpKind::ColorTemperature => Op::ColorTemperature(0.0),
        OpKind::NeutralBalance => Op::NeutralBalance(NeutralBalance::IDENTITY),
        OpKind::Saturation => Op::Saturation(1.0),
        OpKind::Sharpen => Op::Sharpen(0.0),
        OpKind::FilteredBw => Op::FilteredBw(FilteredBw::identity([200, 100, 50])),
        OpKind::FocalBw => Op::FocalBw(FocalBw::identity(0.5, 0.5, 0.5, 0.5)),
        OpKind::GraduatedTint => {
            Op::GraduatedTint(GraduatedTint::identity([200, 100, 50], 0.5, 0.5, 0.5))
        }
        OpKind::Sepia => Op::Sepia(0.0),
        OpKind::Warmify => Op::Warmify(0.0),
        OpKind::Invert => Op::Invert(0.0),
        OpKind::Posterize => Op::Posterize(0),
        OpKind::Pixelate => Op::Pixelate(0.0),
        OpKind::Vignette => Vignette::new(0.0, 0.41, [0, 0, 0])
            .map(Op::Vignette)
            .unwrap(),
        OpKind::Border => Frame::new(0.0, 0.0, 0.0, [0, 0, 0], [255, 255, 255])
            .map(Op::Border)
            .unwrap(),
        OpKind::Polaroid => Frame::new(0.0, 0.0, 0.0, [255; 3], [226; 3])
            .map(Op::Polaroid)
            .unwrap(),
        OpKind::DropShadow => Frame::new(0.0, 0.01, 90.0, [0; 3], [255; 3])
            .map(Op::DropShadow)
            .unwrap(),
        OpKind::MuseumMatte => Frame::new(0.0, 0.0, 0.0, [26, 14, 3], [240, 234, 228])
            .map(Op::MuseumMatte)
            .unwrap(),
        OpKind::Cinemascope => Op::Cinemascope(0.0),
        OpKind::Infrared => Op::Infrared(0.0),
        OpKind::HeatMap => Op::HeatMap(0.0),
        OpKind::DuoTone => Op::DuoTone(0.0),
        OpKind::PencilSketch => Op::PencilSketch(0.0),
        OpKind::Neon => Op::Neon(0.0),
        OpKind::ComicBook => Op::ComicBook(0.0),
        OpKind::Lomo => Op::Lomo(0.0),
        OpKind::Holga => Op::Holga(0.0),
        OpKind::Hdr => Op::Hdr(0.0),
        OpKind::Orton => Op::Orton(0.0),
        OpKind::Sixties => Op::Sixties(0.0),
        OpKind::CrossProcess => Op::CrossProcess(0.0),
        OpKind::Boost => Op::Boost(0.0),
        OpKind::Soften => Op::Soften(0.0),
        OpKind::FocalZoom => Op::FocalZoom(0.0),
        OpKind::Tint => Op::Tint(Tint::identity([200, 100, 50])),
        OpKind::SoftFocus => Op::SoftFocus(SoftFocus::identity(0.5, 0.5, 0.5, 0.5)),
        OpKind::Glow => Op::Glow(Glow::identity(0.5)),
        OpKind::FilmGrain => Op::FilmGrain(FilmGrain::identity(7)),
        OpKind::Text => Op::Text(TextBox::new("", "Arial").unwrap()),
    }
}

/// Section 14: every kind's identity survives the journal. This was inferred for
/// Text and Retouch, whose UI tests use an in-memory store.
#[test]
fn every_kinds_identity_round_trips_through_the_journal() {
    assert_eq!(OpKind::ALL.len(), 51);
    let mut stack = EditStack::new();
    for kind in OpKind::ALL {
        let op = identity_of(kind);
        assert!(op.is_identity(), "{} identity", kind.key());
        stack.set(op).unwrap();
    }
    assert!(stack.is_empty());
    assert_eq!(stack.journal().len(), 51);
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, F, &stack);
    let back = read_stack(&reparse(&ini), F).unwrap();
    assert_eq!(back.history_refusal(), None);
    assert_eq!(back, stack);
}

/// The same, as `previous` and as `op`, in a group that clears real values.
#[test]
fn identity_values_round_trip_inside_a_group() {
    let mut stack = EditStack::new();
    stack.set(retouch()).unwrap();
    stack
        .set(Op::Text(TextBox::new("hello: world", "Arial").unwrap()))
        .unwrap();
    stack
        .set_group([
            identity_of(OpKind::Retouch),
            identity_of(OpKind::Text),
            Op::Exposure(0.5),
        ])
        .unwrap();
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, F, &stack);
    let mut back = read_stack(&reparse(&ini), F).unwrap();
    assert_eq!(back, stack);
    assert_eq!(back.ops(), vec![Op::Exposure(0.5)]);
    back.undo().unwrap();
    assert!(back.get(OpKind::Retouch).is_some() && back.get(OpKind::Text).is_some());
}

// ---- set_group ----

#[test]
fn set_group_refuses_a_repeated_kind_and_changes_nothing() {
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    let before = stack.clone();
    assert!(matches!(
        stack.set_group([Op::Contrast(1.2), Op::Contrast(1.3)]),
        Err(EditError::InvalidGroup(_))
    ));
    assert_eq!(stack, before);
}

#[test]
fn set_group_validates_every_op_first_and_changes_nothing() {
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    let before = stack.clone();
    assert!(matches!(
        stack.set_group([Op::Contrast(1.2), Op::Exposure(999.0)]),
        Err(EditError::OutOfBounds { .. })
    ));
    assert_eq!(stack, before);
}

#[test]
fn set_group_drops_unchanged_members() {
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    let group = stack
        .set_group([
            Op::Exposure(0.5),
            Op::Sepia(0.0),
            Op::Contrast(1.2),
            Op::Saturation(1.3),
        ])
        .unwrap()
        .unwrap();
    assert_eq!(group.kinds(), [OpKind::Contrast, OpKind::Saturation]);
}

#[test]
fn set_group_with_nothing_left_writes_nothing_and_keeps_redo() {
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack.set(Op::Contrast(1.2)).unwrap();
    stack.undo().unwrap();
    let before = stack.clone();
    assert_eq!(
        stack
            .set_group([Op::Exposure(0.5), Op::Sepia(0.0)])
            .unwrap(),
        None
    );
    assert_eq!(stack.set_group(Vec::<Op>::new()).unwrap(), None);
    assert_eq!(stack, before);
}

#[test]
fn a_real_group_clears_redo_and_captures_every_previous() {
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack.set(Op::Sepia(0.5)).unwrap();
    stack.undo().unwrap();
    assert!(!stack.redo_is_empty());
    let group = stack
        .set_group([Op::Exposure(0.0), Op::Contrast(1.2)])
        .unwrap()
        .unwrap();
    assert!(stack.redo_is_empty());
    assert_eq!(
        group.applied(),
        [
            Applied {
                op: Op::Exposure(0.0),
                previous: Some(Op::Exposure(0.5)),
            },
            Applied {
                op: Op::Contrast(1.2),
                previous: None,
            },
        ]
    );
    assert_eq!(
        stack.ops(),
        vec![Op::Contrast(1.2)],
        "identity clears its slot"
    );
}

#[test]
fn one_surviving_member_is_a_plain_entry_with_no_marker() {
    let mut stack = EditStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack
        .set_group([Op::Exposure(0.5), Op::Contrast(1.2)])
        .unwrap();
    let mut ini = LosslessIni::parse("");
    write_stack(&mut ini, F, &stack);
    let text = ini.to_string_lossless();
    assert!(!text.contains("@group") && !text.contains("journal_version"));
    assert!(text.contains("1=contrast:1.2:~"));
}

// ---- Q1, Q2, Q3, Q5, Q10 ----

fn v2_with_history() -> FloatStack {
    let mut stack = FloatStack::new();
    stack
        .set(Op::Crop(CropRect {
            x: 0.25,
            y: 0.25,
            w: 0.5,
            h: 0.5,
        }))
        .unwrap();
    stack.set(Op::Straighten(5.0)).unwrap();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack.undo().unwrap();
    stack
}

/// Q1: journalled V2 crops are in the wrong frame for V3, so no history survives.
#[test]
fn migration_clears_both_histories() {
    let stack = v2_with_history();
    assert!(!stack.journal_is_empty() && !stack.redo_is_empty());
    let migrated = migrate_final_crop(&StackRecord::V2(stack), 640, 480).unwrap();
    let StackRecord::V3(mut v3) = migrated else {
        panic!("a V3 record");
    };
    assert!(v3.journal_is_empty() && v3.redo_is_empty());
    assert_eq!(v3.undo().unwrap(), None);
    assert_eq!(v3.redo().unwrap(), None);
}

/// With no crop to remap, migration calls no `set`, so nothing else clears redo.
#[test]
fn migration_clears_both_histories_with_no_crop_to_remap() {
    let mut stack = FloatStack::new();
    stack.set(Op::Exposure(0.5)).unwrap();
    stack.set(Op::Contrast(1.2)).unwrap();
    stack.undo().unwrap();
    assert!(!stack.journal_is_empty() && !stack.redo_is_empty());
    let migrated = migrate_final_crop(&StackRecord::V2(stack), 640, 480).unwrap();
    let StackRecord::V3(v3) = migrated else {
        panic!("a V3 record");
    };
    assert!(v3.journal_is_empty());
    assert!(v3.redo_is_empty());
}

/// A migrated stack that lost its history to a refusal must not sweep it on write.
#[test]
fn migration_keeps_a_refused_history_refused() {
    let text =
        "[fotella.edit:a.jpg]\r\nschema_version=2\r\nrender_version=2\r\nexposure=0.5\r\n\r\n\
                [fotella.undo:a.jpg]\r\n0=nonsense\r\n";
    let record = read_record(&LosslessIni::parse(text), F).unwrap();
    let migrated = migrate_final_crop(&record, 640, 480).unwrap();
    let mut ini = LosslessIni::parse(text);
    write_record(&mut ini, F, &migrated);
    assert!(ini.to_string_lossless().contains("0=nonsense"));
}

/// Q2: a record that could not render is never produced.
#[test]
fn migration_refuses_a_retouch() {
    let mut stack = FloatStack::new();
    stack.set(retouch()).unwrap();
    assert_eq!(
        migrate_final_crop(&StackRecord::V2(stack), 640, 480).unwrap_err(),
        EditError::NotInRenderVersion {
            op: "retouch",
            version: 3
        }
    );
}

fn retouch_refused<T: std::fmt::Debug>(result: fotella_edit::Result<T>) {
    assert_eq!(
        result.unwrap_err(),
        EditError::NotInRenderVersion {
            op: "retouch",
            version: 3
        }
    );
}

/// Q3, the construction paths.
#[test]
fn a_v3_stack_refuses_retouch_on_every_path() {
    let mut stack = FinalCropStack::from_ops([Op::Exposure(0.5)]).unwrap();
    let before = stack.clone();
    retouch_refused(stack.set(retouch()));
    assert_eq!(stack, before);
    retouch_refused(stack.set_group([Op::Contrast(1.2), retouch()]));
    assert_eq!(stack, before);
    retouch_refused(FinalCropStack::from_ops([Op::Exposure(0.5), retouch()]));

    // The identity draws nothing and renders on V3.
    stack.set(identity_of(OpKind::Retouch)).unwrap();
    assert!(FinalCropStack::from_ops([identity_of(OpKind::Retouch)]).is_ok());
}

fn v3_text(extra_edit: &str, undo: &str, redo: &str) -> String {
    format!(
        "[fotella.edit:a.jpg]\r\nschema_version=3\r\nrender_version=3\r\nexposure=0.5\r\n{extra_edit}\r\n\
         [fotella.undo:a.jpg]\r\n{undo}\r\n\
         [fotella.redo:a.jpg]\r\n{redo}\r\n"
    )
}

/// Q3, the read: the edit section refuses the record, and history refuses only
/// the history. Neither changes a byte.
#[test]
fn a_v3_read_refuses_retouch_at_the_right_scope() {
    let value = retouch().serialize_value();

    let text = v3_text(&format!("retouch={value}\r\n"), "", "");
    let ini = LosslessIni::parse(&text);
    retouch_refused(read_record(&ini, F));
    assert_eq!(ini.to_string_lossless(), text);

    for (undo, redo, section) in [
        (format!("0=retouch:{value}:~\r\n"), String::new(), "undo"),
        (
            format!(
                "0=exposure:0.5:~\r\n1=retouch:{}:{value}\r\n",
                identity_of(OpKind::Retouch).serialize_value()
            ),
            String::new(),
            "undo",
        ),
        (String::new(), format!("0=retouch:{value}:~\r\n"), "redo"),
        (
            format!(
                "journal_version=2\r\n0=@group:2\r\n1=exposure:0.5:~\r\n2=retouch:{value}:~\r\n"
            ),
            String::new(),
            "undo",
        ),
    ] {
        let text = v3_text("", &undo, &redo);
        let ini = LosslessIni::parse(&text);
        let record = read_record(&ini, F).unwrap();
        assert_eq!(ini.to_string_lossless(), text, "the read changes nothing");
        let StackRecord::V3(stack) = &record else {
            panic!("a V3 record");
        };
        assert_eq!(stack.get(OpKind::Retouch), None, "no retouch in the stack");
        assert_eq!(stack.ops(), vec![Op::Exposure(0.5)]);
        assert!(stack.journal_is_empty() && stack.redo_is_empty());
        let reason = stack.history_refusal().unwrap();
        assert!(
            reason.contains(&format!("fotella.{section}:a.jpg")),
            "{reason}"
        );
        assert!(reason.contains("retouch"), "{reason}");
        let mut written = LosslessIni::parse(&text);
        write_record(&mut written, F, &record);
        assert_eq!(
            written.to_string_lossless(),
            text,
            "the write changes nothing"
        );
    }

    // An identity Retouch in history is no refusal, and neither is any Retouch
    // on V1 or V2, which can render one.
    let identity = identity_of(OpKind::Retouch).serialize_value();
    let text = v3_text("", &format!("0=retouch:{identity}:~\r\n"), "");
    let StackRecord::V3(stack) = read_record(&LosslessIni::parse(&text), F).unwrap() else {
        panic!("a V3 record");
    };
    assert_eq!(stack.history_refusal(), None);
    let v2 = text.replace("_version=3", "_version=2").replace(
        &format!("0=retouch:{identity}:~"),
        &format!("0=retouch:{value}:~"),
    );
    let StackRecord::V2(stack) = read_record(&LosslessIni::parse(&v2), F).unwrap() else {
        panic!("a V2 record");
    };
    assert_eq!(stack.history_refusal(), None);
}

/// Q5: a hand-built journal, the only route to an invalid `previous`.
#[test]
fn a_failed_undo_or_redo_changes_nothing() {
    let mut stack = EditStack::from_ops([Op::Exposure(0.5)]).unwrap();
    stack.set_journal(vec![JournalEntry::single(Applied {
        op: Op::Exposure(0.5),
        previous: Some(Op::Exposure(999.0)),
    })]);
    let before = stack.clone();
    assert!(stack.undo().is_err());
    assert_eq!(stack, before);

    stack.set_journal(Vec::new());
    stack.set_redo(vec![JournalEntry::single(Applied {
        op: Op::Exposure(999.0),
        previous: None,
    })]);
    let before = stack.clone();
    assert!(stack.redo().is_err());
    assert_eq!(stack, before);
}

/// Q10: the public accessors tell a V3 record with ops and no journal apart.
#[test]
fn the_history_accessors_are_public_and_honest() {
    let mut v2 = FloatStack::from_ops([Op::Exposure(0.5)]).unwrap();
    assert!(v2.journal_is_empty() && v2.redo_is_empty());
    v2.set(Op::Contrast(1.2)).unwrap();
    assert!(!v2.journal_is_empty());
    v2.undo().unwrap();
    assert!(v2.journal_is_empty() && !v2.redo_is_empty());

    let mut v3 = FinalCropStack::from_ops([Op::Exposure(0.5)]).unwrap();
    assert!(!v3.is_empty());
    assert!(v3.journal_is_empty() && v3.redo_is_empty());
    v3.set(Op::Contrast(1.2)).unwrap();
    assert!(!v3.journal_is_empty());
    v3.undo().unwrap();
    assert!(v3.journal_is_empty() && !v3.redo_is_empty());
}

#[test]
fn the_new_error_reads_plainly() {
    assert_eq!(
        EditError::InvalidGroup("a group repeats an operation kind").to_string(),
        "edit group is invalid: a group repeats an operation kind"
    );
}
