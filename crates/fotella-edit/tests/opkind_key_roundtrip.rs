use fotella_edit::OpKind;

#[test]
fn every_op_kind_round_trips_through_its_sidecar_key() {
    for kind in OpKind::ALL {
        assert_eq!(OpKind::from_key(kind.key()), Some(kind), "{kind:?}");
    }
}

#[test]
fn every_op_kind_has_a_unique_sidecar_key() {
    let mut keys = std::collections::HashSet::new();
    for kind in OpKind::ALL {
        assert!(
            keys.insert(kind.key()),
            "duplicate sidecar key: {}",
            kind.key()
        );
    }
}

#[test]
fn every_sidecar_key_is_non_empty_and_uses_lowercase_ascii_letters() {
    // Source rule (op.rs:2031): "The stable lower-case key used in the sidecar serialisation."
    for kind in OpKind::ALL {
        let key = kind.key();
        assert!(!key.is_empty(), "{kind:?} has an empty sidecar key");
        assert!(
            key.chars().all(|character| character.is_ascii_lowercase()),
            "{kind:?} has an invalid sidecar key: {key}"
        );
    }
}

#[test]
fn from_key_rejects_unknown_empty_changed_and_wrong_case_keys() {
    let unknown = format!("{}_", OpKind::ALL[0].key());
    assert_eq!(OpKind::from_key(&unknown), None);
    assert_eq!(OpKind::from_key(""), None);

    for kind in OpKind::ALL {
        let key = kind.key();

        let mut changed = key.as_bytes().to_vec();
        changed[0] = b'_';
        let changed = String::from_utf8(changed).expect("an ASCII key remains UTF-8");
        assert_eq!(OpKind::from_key(&changed), None, "{kind:?}: {changed}");

        let different_case = key.to_ascii_uppercase();
        assert_eq!(
            OpKind::from_key(&different_case),
            None,
            "{kind:?}: {different_case}"
        );
    }
}

#[test]
fn op_kind_all_has_no_duplicate_entry() {
    let mut kinds = std::collections::HashSet::new();
    for kind in OpKind::ALL {
        assert!(kinds.insert(kind), "duplicate OpKind::ALL entry: {kind:?}");
    }
}
