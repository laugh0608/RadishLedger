use super::*;
use crate::archive_container::host::{self, CsvSegment, RestoredLedger};

const CSV_INPUT: &str =
    include_str!("../../../docs/validation/archive-restored-csv-review-input.json");
const CSV_VECTOR: &str =
    include_str!("../../../docs/validation/archive-restored-csv-review-vector.json");

fn vector() -> Vector {
    Vector::from_material(CSV_INPUT, CSV_VECTOR)
}

fn contents(value: &Value, limits: Limits) -> Result<RestoredContents<CsvSegment>> {
    decode(
        &serde_json::to_vec(value).unwrap(),
        limits,
        &AtomicBool::new(false),
    )
}

fn budget(records: usize) -> Limits {
    Limits {
        records,
        ..CANDIDATE_LIMITS
    }
}

fn empty_segment() -> CsvSegment {
    CsvSegment {
        sequence: 0,
        intent_history: vec![],
        imports: None,
    }
}

#[test]
fn restored_archive_csv_matches_independent_ciphertext_and_opens_all_versions() {
    let _guard = crypto::KDF_TESTS.lock().unwrap();
    let v = vector();
    let opened = host::open(&v.archive, v.password(), budget(28), &v.cancel).unwrap();
    let expected = &v.input["baseInput"]["payload"];
    assert_eq!(
        serde_json::to_value(opened.verification).unwrap(),
        expected["verification"]
    );
    assert_eq!(
        serde_json::to_value(opened.snapshot.ledger).unwrap(),
        expected["facts"]["ledger"]
    );
    assert_eq!(
        serde_json::to_value(opened.snapshot.inherited).unwrap(),
        expected["facts"]["history"]
    );
    let snapshot = contents(expected, budget(28)).unwrap();
    let payload = snapshot.encode(budget(28), &v.cancel).unwrap();
    assert_eq!(
        manifest_for(&snapshot.facts, &payload, budget(28))
            .unwrap()
            .as_slice(),
        unhex(&v.output["output"]["manifestHex"])
    );
    assert_eq!(
        seal_with(
            &snapshot,
            v.password(),
            budget(28),
            &v.cancel,
            &v.entropy,
            |_| Ok(())
        )
        .unwrap()
        .as_bytes(),
        v.archive
    );
    for ceiling in [Version::Legacy, Version::Restored] {
        assert_eq!(
            error(open_payload(
                &v.archive,
                v.password(),
                budget(28),
                &v.cancel,
                ceiling,
                &mut |_| panic!("old reader reached KDF")
            )),
            "unsupported_archive"
        );
    }
    let parent = tempfile::tempdir().unwrap();
    let stage = crate::restore_stage::Task::new(&v.archive).unwrap();
    assert_eq!(
        error(stage.prepare(
            parent.path(),
            &v.archive,
            v.password(),
            budget(28),
            &v.cancel
        )),
        "unsupported_archive"
    );
    assert_eq!(parent.path().read_dir().unwrap().count(), 0);
    assert_eq!(
        error(host::open(&v.archive, v.password(), budget(27), &v.cancel)),
        "archive_limit"
    );
    assert_eq!(
        error(host::open(
            &v.archive,
            b"wrong-public-password",
            budget(28),
            &v.cancel
        )),
        "archive_unlock_failed"
    );
    assert_eq!(
        error(host::open(
            &v.archive,
            v.password(),
            budget(28),
            &AtomicBool::new(true)
        )),
        "cancelled"
    );
    let old = Vector::new();
    let opened = host::open(&old.archive, old.password(), CANDIDATE_LIMITS, &v.cancel).unwrap();
    let mut expected: Value = serde_json::from_slice(old.payload()).unwrap();
    expected["facts"]["history"][1]["imports"] = Value::Null;
    assert_eq!(
        serde_json::to_value(opened.snapshot.inherited).unwrap(),
        expected["facts"]["history"]
    );
    assert_eq!(
        serde_json::to_value(opened.verification).unwrap(),
        expected["verification"]
    );
    let legacy: Value = serde_json::from_str(LEGACY).unwrap();
    let old = unhex(&legacy["cryptoExpected"]["archiveHex"]);
    let opened = host::open(&old, b"public-review-password", CANDIDATE_LIMITS, &v.cancel).unwrap();
    assert_eq!(opened.snapshot.inherited.len(), 1);
    assert_eq!(opened.snapshot.inherited[0].view().source_schema, Some(1));
    assert_eq!(opened.verification.projection.net_assets_minor, "0");
}

#[test]
fn restored_archive_csv_counts_paused_registered_and_all_skipped_segments() {
    let v = vector();
    let full = &v.input["baseInput"]["payload"];
    let mut two = full.clone();
    two["facts"]["history"].as_array_mut().unwrap().pop();
    for (value, total, counts) in [
        (&two, 23, [1, 1, 3, 3, 0, 3, 2, 4, 2, 2, 0, 0, 0]),
        (full, 28, [1, 1, 3, 3, 0, 3, 3, 6, 2, 3, 0, 0, 0]),
    ] {
        let snapshot = contents(value, budget(total)).unwrap();
        assert_eq!(
            record_counts(
                &snapshot.facts.ledger,
                &snapshot.facts.history,
                budget(total)
            )
            .unwrap(),
            counts
        );
        assert_eq!(error(contents(value, budget(total - 1))), "archive_limit");
        let bytes = snapshot.encode(budget(total), &v.cancel).unwrap();
        let exact = Limits {
            json_depth: 9,
            payload_bytes: bytes.len(),
            ..budget(total)
        };
        assert!(decode::<CsvSegment>(&bytes, exact, &v.cancel).is_ok());
        assert_eq!(
            error(decode::<CsvSegment>(
                &bytes,
                Limits {
                    payload_bytes: bytes.len() - 1,
                    ..exact
                },
                &v.cancel
            )),
            "archive_limit"
        );
        assert_eq!(
            error(decode::<CsvSegment>(
                &bytes,
                Limits {
                    json_depth: 8,
                    ..exact
                },
                &v.cancel
            )),
            "archive_limit"
        );
        assert_eq!(snapshot.verification.projection.net_assets_minor, "8800");
    }
    let mut registered = full.clone();
    let imports = &mut registered["facts"]["history"][2]["imports"];
    imports["tasks"][0]["state"] = "ready".into();
    imports["tasks"][0]["nextRecord"] = 1.into();
    for row in imports["rows"].as_array_mut().unwrap() {
        row["outcome"] = "pending".into();
    }
    imports["batches"] = serde_json::json!([]);
    for value in [&registered, full] {
        let mut history = contents(value, budget(28)).unwrap().facts.history;
        append_restored(&mut history, empty_segment());
        append_restored(&mut history, empty_segment());
        assert_eq!(history.len(), 4);
        assert!(history[2].view().imports.is_some());
        assert!(history[3].view().imports.is_none());
    }
}

#[test]
fn restored_archive_csv_rejects_misattributed_receipts_sources_and_reserved_identities() {
    let v = vector();
    let base = &v.input["baseInput"]["payload"];
    let reject = |value: &Value| {
        assert_eq!(
            error(contents(value, CANDIDATE_LIMITS)),
            "invalid_archive_payload"
        )
    };
    let mut value = base.clone();
    let history = &mut value["facts"]["history"];
    history[1]["imports"]["rows"][1]["intent"] = history[0]["intentHistory"][1].clone();
    reject(&value);
    for (pointer, replacement) in [
        ("/facts/profile", "m0-logical-snapshot-v2".into()),
        (
            "/facts/history/2/imports/sourceTargetId",
            base["facts"]["history"][0]["imports"]["sourceTargetId"].clone(),
        ),
        ("/facts/history/2/imports/batches/0/lastRecord", 1.into()),
        ("/facts/history/2/imports/batches/0/imported", 1.into()),
        (
            "/facts/history/2/imports/tasks/0/decisions/0",
            "import".into(),
        ),
        (
            "/facts/history/1/imports/sources/0/event/note",
            "changed".into(),
        ),
        (
            "/facts/history/1/imports/undoTasks",
            serde_json::json!([{}]),
        ),
    ] {
        let mut value = base.clone();
        *value.pointer_mut(pointer).unwrap() = replacement;
        reject(&value);
    }
    let mut missing = base.clone();
    missing["facts"]["history"][2]
        .as_object_mut()
        .unwrap()
        .remove("imports");
    reject(&missing);
    let mut duplicate = base.clone();
    let imports = &mut duplicate["facts"]["history"][1]["imports"];
    imports["rows"][1]["sourceId"] = "A".into();
    imports["sources"][0]["sourceId"] = "A".into();
    reject(&duplicate);
    // 相同来源编号可在不同命名空间独立使用。
    let imports = &mut duplicate["facts"]["history"][1]["imports"];
    let task = &mut imports["tasks"][0];
    let mut mapping: crate::csv_import::Mapping =
        serde_json::from_value(task["mapping"].clone()).unwrap();
    mapping.source_namespace = "another".into();
    let fingerprint = Sha256::digest(
        [
            crate::csv_import::PROFILE.as_bytes(),
            &serde_json::to_vec(&mapping).unwrap(),
        ]
        .concat(),
    );
    task["mapping"] = serde_json::to_value(mapping).unwrap();
    task["mappingFingerprint"] = crypto::hex(&fingerprint).into();
    imports["sources"][0]["namespace"] = "another".into();
    assert!(contents(&duplicate, CANDIDATE_LIMITS).is_ok());
    // 跳过的行不能从另一段复制相同绑定。
    let source = base["facts"]["history"][0]["imports"]["sources"][0].clone();
    let mut duplicate = base.clone();
    duplicate["facts"]["history"][2]["imports"]["sources"] = serde_json::json!([source]);
    reject(&duplicate);
    let mut no_csv = base.clone();
    for i in [1, 2] {
        no_csv["facts"]["history"][i]["imports"] = Value::Null;
    }
    reject(&no_csv);
    for field in ["operationId", "revisionId", "eventId"] {
        let mut value = base.clone();
        let history = &mut value["facts"]["history"];
        history[1]["imports"]["rows"][2]["intent"][field] =
            history[0]["intentHistory"][1][field].clone();
        reject(&value);
        // 两个目标都只有待发布计划时也要保留身份，不能依靠当前修订图碰巧发现。
        let mut value = base.clone();
        let history = &mut value["facts"]["history"];
        let mut next = history[1]["imports"].clone();
        next["sourceTargetId"] = history[2]["imports"]["sourceTargetId"].clone();
        next["tasks"][0]["decisions"] = serde_json::json!(["skip", "skip", "import"]);
        next["rows"][1]["intent"] = Value::Null;
        next["rows"][1]["outcome"] = "skipped".into();
        next["batches"][0]["skipped"] = 2.into();
        next["batches"][0]["imported"] = 0.into();
        next["sources"] = serde_json::json!([]);
        let plan = &mut next["rows"][2]["intent"];
        for (n, id) in ["operationId", "revisionId", "eventId"]
            .into_iter()
            .enumerate()
        {
            if id != field {
                plan[id] = format!("{:032x}", 900 + n).into();
            }
        }
        history[2]["imports"] = next;
        reject(&value);
        value["facts"]["history"].as_array_mut().unwrap().swap(1, 2);
        reject(&value);
        value["facts"]["history"][1]["imports"]["rows"][2]["intent"][field] =
            format!("{:032x}", 999).into();
        assert!(contents(&value, CANDIDATE_LIMITS).is_ok());
    }
}

#[test]
fn restored_archive_csv_host_writer_selects_version_and_reopens_skipped_history() {
    let _guard = crypto::KDF_TESTS.lock().unwrap();
    let v = vector();
    let mut facts = contents(&v.input["baseInput"]["payload"], budget(28))
        .unwrap()
        .facts;
    facts.ledger.revisions.reverse();
    facts.ledger.selected.reverse();
    let months = ["2026-01".to_owned()];
    let Segment::Restored(current) = facts.history.pop().unwrap() else {
        panic!()
    };
    let sealed = RestoredLedger {
        ledger: facts.ledger,
        inherited: facts.history,
    }
    .seal(current, &months, v.password(), budget(28), &v.cancel)
    .unwrap();
    let opened = host::open(sealed.as_bytes(), v.password(), budget(28), &v.cancel).unwrap();
    let expected = &v.input["baseInput"]["payload"];
    assert_eq!(
        serde_json::to_value(&opened.snapshot.ledger).unwrap(),
        expected["facts"]["ledger"]
    );
    assert_eq!(
        serde_json::to_value(&opened.snapshot.inherited).unwrap(),
        expected["facts"]["history"]
    );
    let sealed = opened
        .snapshot
        .seal(
            empty_segment(),
            &months,
            v.password(),
            budget(29),
            &v.cancel,
        )
        .unwrap();
    let mut snapshot = host::open(sealed.as_bytes(), v.password(), budget(29), &v.cancel)
        .unwrap()
        .snapshot;
    assert_eq!(snapshot.inherited.len(), 4);
    assert_eq!(
        snapshot.inherited[2].view().imports.unwrap().batches[0].skipped,
        2
    );
    assert!(snapshot.inherited.pop().unwrap().view().imports.is_none());
    let Segment::Restored(skipped) = snapshot.inherited.pop().unwrap() else {
        panic!()
    };
    // 只有首段 CSV 时写 0.2。随后从实际旧密文继承该段，再登记新目标的任务。
    let Segment::Restored(mut current) = snapshot.inherited.pop().unwrap() else {
        panic!()
    };
    current.imports = None;
    let sealed = snapshot
        .seal(current, &months, v.password(), CANDIDATE_LIMITS, &v.cancel)
        .unwrap();
    assert_eq!(&sealed.as_bytes()[10..12], &[0, 2]);
    assert!(matches!(
        open(sealed.as_bytes(), v.password(), CANDIDATE_LIMITS, &v.cancel).unwrap(),
        Opened::Restored(_)
    ));
    let old = host::open(sealed.as_bytes(), v.password(), CANDIDATE_LIMITS, &v.cancel).unwrap();
    let sealed = old
        .snapshot
        .seal(skipped, &months, v.password(), CANDIDATE_LIMITS, &v.cancel)
        .unwrap();
    assert_eq!(&sealed.as_bytes()[10..12], &[0, 3]);
    let upgraded =
        host::open(sealed.as_bytes(), v.password(), CANDIDATE_LIMITS, &v.cancel).unwrap();
    let restored = &upgraded.snapshot.inherited;
    assert_eq!(restored.len(), 3);
    assert!(
        serde_json::to_value(&restored[1])
            .unwrap()
            .get("imports")
            .unwrap()
            .is_null()
    );
    assert_eq!(restored[2].view().imports.unwrap().batches[0].skipped, 2);
}

#[test]
fn restored_archive_csv_authentication_does_not_authorize_bad_history_or_manifest() {
    let _guard = crypto::KDF_TESTS.lock().unwrap();
    let v = vector();
    let original = &v.input["baseInput"]["payload"];
    for case in ["foreign-row", "count", "manifest-profile", "facts-profile"] {
        let mut payload = original.clone();
        match case {
            "foreign-row" => {
                let h = &mut payload["facts"]["history"];
                h[1]["imports"]["rows"][1]["intent"] = h[0]["intentHistory"][1].clone();
            }
            "facts-profile" => payload["facts"]["profile"] = "m0-logical-snapshot-v2".into(),
            _ => {}
        }
        let payload = serde_json::to_vec(&payload).unwrap();
        let mut manifest = build_manifest(
            Version::RestoredCsv,
            3,
            0,
            [1, 1, 3, 3, 0, 3, 3, 6, 2, 3, 0, 0, 0],
            &payload,
        );
        if case == "manifest-profile" {
            manifest[11] = 2;
        }
        if case == "count" {
            manifest[59] = 1;
        }
        let sealed = seal_payload(
            Version::RestoredCsv,
            &payload,
            &manifest,
            v.password(),
            &v.cancel,
            &Entropy::random().unwrap(),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(
            error(host::open(
                sealed.as_bytes(),
                v.password(),
                CANDIDATE_LIMITS,
                &v.cancel
            )),
            "invalid_archive_payload",
            "{case}"
        );
    }
}

#[test]
fn restored_archive_csv_keeps_original_binding_after_a_later_edit_or_deletion() {
    let v = vector();
    let original = &v.input["baseInput"]["payload"];
    let source = &original["facts"]["history"][0]["imports"]["sources"][0];
    for deleted in [false, true] {
        let mut value = original.clone();
        let mut edit = value["facts"]["history"][0]["intentHistory"][1].clone();
        let event_id = edit["eventId"].as_str().unwrap().to_owned();
        let revision_id = format!("{:032x}", 1200);
        edit["previousRevisionId"] = edit["revisionId"].clone();
        edit["revisionId"] = revision_id.clone().into();
        edit["operationId"] = format!("{:032x}", 1201).into();
        if deleted {
            edit["event"] = Value::Null;
        } else {
            edit["event"]["note"] = "后来修改".into();
        }
        let ledger = &mut value["facts"]["ledger"];
        ledger["revisions"].as_array_mut().unwrap().push(serde_json::json!({
            "id":revision_id,"eventId":event_id,"predecessor":edit["previousRevisionId"],"event":edit["event"]
        }));
        ledger["selected"][1]["revisionId"] = revision_id.clone().into();
        value["facts"]["history"][2]["sequence"] = 1.into();
        value["facts"]["history"][2]["intentHistory"] = serde_json::json!([edit]);
        let check = &mut value["verification"];
        check["selectedRevisionIds"][&event_id] = revision_id.into();
        if deleted {
            check["activeEventIds"].as_array_mut().unwrap().remove(1);
            check["deletedEventIds"] = serde_json::json!([event_id]);
            let account = format!("{:032x}", 1);
            check["balancesMinor"][account] = "9800".into();
            check["assetsMinor"] = "9800".into();
            check["netAssetsMinor"] = "9800".into();
            let report = &mut check["monthlyReports"]["2026-01"];
            report["grossExpenseMinor"] = "200".into();
            report["netExpenseMinor"] = "200".into();
            report["surplusMinor"] = "-200".into();
            report["expenseCategoriesMinor"][format!("{:032x}", 2)] = "200".into();
        }
        let snapshot = contents(&value, CANDIDATE_LIMITS).unwrap();
        let binding = &snapshot.facts.history[0].view().imports.unwrap().sources[0];
        assert_eq!(serde_json::to_value(binding).unwrap(), *source);
    }
    let mut unbound = original.clone();
    let imports = &mut unbound["facts"]["history"][1]["imports"];
    imports["rows"][1]["sourceId"] = Value::Null;
    imports["sources"] = serde_json::json!([]);
    assert!(contents(&unbound, CANDIDATE_LIMITS).is_ok());
}

#[test]
fn restored_archive_csv_preserves_legacy_undo_and_rejects_restored_undo() {
    let v = vector();
    let base = &v.input["baseInput"]["payload"];
    for (segment, index) in [(0, 0), (1, 1)] {
        let mut value = base.clone();
        value["facts"]["history"][0]["sourceSchema"] = 3.into();
        let imports = &mut value["facts"]["history"][segment]["imports"];
        let row = &imports["rows"][index];
        let undo_id = format!("{:032x}", 1030);
        let selection = serde_json::json!({
            "record":row["record"],"rowId":row["rowId"],"eventId":row["intent"]["eventId"],
            "revisionId":row["intent"]["revisionId"],
        });
        let mut plan = row["intent"].clone();
        plan["previousRevisionId"] = plan["revisionId"].clone();
        plan["revisionId"] = format!("{:032x}", 1031).into();
        plan["operationId"] = format!("{:032x}", 1032).into();
        plan["event"] = Value::Null;
        let undo_row = serde_json::json!({
            "undoId":undo_id,"ordinal":1,"record":row["record"],"rowId":row["rowId"],"intent":plan,"deleted":false,
        });
        imports["undoTasks"] = serde_json::json!([{
            "id":undo_id,"importTaskId":row["taskId"],"selection":[selection],
            "state":"ready","total":1,"nextOrdinal":1,"batchSize":1
        }]);
        imports["undoRows"] = serde_json::json!([undo_row]);
        if segment == 0 {
            let snapshot = contents(&value, budget(30)).unwrap();
            let bytes = snapshot.encode(budget(30), &v.cancel).unwrap();
            assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), value);
        } else {
            assert_eq!(
                error(contents(&value, budget(30))),
                "invalid_archive_payload"
            );
        }
    }
}
