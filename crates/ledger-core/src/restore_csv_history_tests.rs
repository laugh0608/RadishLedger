//! 独立 0.3 密文以相同 Ticket 续作，在候选库的真实行和索引上复核三代历史。
use super::*;
use crate::archive_container::{Version, restored::CsvSegment};
use crate::restore_stage::tests::{CSV_PASSWORD, csv_vector};
use serde_json::Value;

#[test]
fn restored_csv_ticket_keeps_legacy_bytes_and_binds_version_and_ciphertext() {
    let archive = csv_vector();
    let task = Task::new(&archive).unwrap();
    let ticket = task.ticket();
    let encoded = serde_json::to_string(ticket).unwrap();
    assert!(encoded.ends_with(",\"restored\":3}"));
    // 旧版本只接收 bool；旧 Ticket 的重编码也参与 candidate 指纹和系统钥的 AAD。
    #[derive(Deserialize)]
    struct Old {
        #[serde(default)]
        restored: bool,
    }
    assert!(serde_json::from_str::<Old>(&encoded).is_err());
    let prefix = encoded.strip_suffix(",\"restored\":3}").unwrap();
    for (suffix, version) in [
        ("}", Version::Legacy),
        (",\"restored\":true}", Version::Restored),
    ] {
        let bytes = format!("{prefix}{suffix}");
        let old: Ticket = serde_json::from_str(&bytes).unwrap();
        assert_eq!(old.version, version);
        assert_eq!(
            serde_json::from_str::<Old>(&bytes).unwrap().restored,
            version == Version::Restored
        );
        assert_eq!(serde_json::to_string(&old).unwrap(), bytes);
        let old = Task::resume(old, DbKey::random().unwrap()).unwrap();
        assert_eq!(code(old.check_input(&archive, &flag())), "restore_mismatch");
    }
    assert!(serde_json::from_str::<Ticket>(&format!("{prefix},\"restored\":4}}")).is_err());
    let mut wrong = archive.clone();
    *wrong.last_mut().unwrap() ^= 1;
    assert_eq!(code(task.check_input(&wrong, &flag())), "restore_mismatch");
    let mut wrong_ticket = ticket.clone();
    wrong_ticket.archive_id[0] ^= 1;
    assert_eq!(
        code(
            Task::resume(wrong_ticket, DbKey::random().unwrap())
                .unwrap()
                .check_input(&archive, &flag())
        ),
        "restore_mismatch"
    );
}

#[test]
fn restored_csv_candidate_recovers_after_kill_and_rechecks_every_segment() {
    let _kdf = crate::crypto::KDF_TESTS.lock().unwrap();
    let archive = csv_vector();
    let input_material: Value = serde_json::from_str(include_str!(
        "../../../docs/validation/archive-restored-csv-review-input.json"
    ))
    .unwrap();
    let expected = &input_material["baseInput"]["payload"];
    let blank = BlankHost::new();
    let root = blank.root();
    let original = fs::read(root.join(ACTIVE)).unwrap();
    let task = Task::new(&archive).unwrap();
    let (ticket, key) = task.into_parts();
    let stage_secret = key.into_secret();
    let task = Task::resume(
        ticket.clone(),
        DbKey::from_secret(stage_secret.as_ref()).unwrap(),
    )
    .unwrap();
    // 与既有持久任务的首次调用相同，先登记 owner，重开只允许访问原目标。
    let stage_dir = materialization::directory(root, &ticket);
    let fresh = Task::new(&archive).unwrap();
    assert_eq!(
        code(fresh.prepare_restored::<CsvSegment>(
            root,
            &archive,
            b"incorrect",
            CANDIDATE_LIMITS,
            &flag(),
            |_| Ok(())
        )),
        "archive_unlock_failed"
    );
    assert!(!materialization::directory(root, fresh.ticket()).exists());
    drop(restore_files::Files::acquire(root, &ticket, true).unwrap());
    let ready = task
        .prepare_restored::<CsvSegment>(
            root,
            &archive,
            CSV_PASSWORD,
            CANDIDATE_LIMITS,
            &flag(),
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(serde_json::to_value(ready).unwrap(), *expected);
    let input = StageInput {
        task: &task,
        parent: root,
        archive: &archive,
        password: CSV_PASSWORD,
    };
    fs::write(root.join("synthetic.archive"), &archive).unwrap();
    files::publish(
        &root.join("stage-ticket.json"),
        &serde_json::to_vec(&ticket).unwrap(),
        false,
    )
    .unwrap();
    let mut candidate = Candidate::new(&task).unwrap();
    let target_id = candidate.ticket.clone();
    let target_device = candidate.device.clone();
    let target_secret = crate::crypto::random::<32>().unwrap();
    candidate.key = DbKey::from_secret(target_secret.as_ref()).unwrap();
    Candidate::reserve(root, &candidate.ticket).unwrap();
    files::publish(
        &root.join("materialized-target.json"),
        &serde_json::to_vec(&target(&candidate)).unwrap(),
        false,
    )
    .unwrap();
    let db = materialization::directory(root, &target_id).join("stage.db");
    let count = |sql: &str| restore_store::test_count(&db, &candidate.key, sql).unwrap();
    for boundary in [MaterializePoint::BeforeCommit, MaterializePoint::Written] {
        kill_materialization(
            root,
            CRASH_POINTS.iter().position(|p| *p == boundary).unwrap(),
            stage_secret.as_ref(),
            target_secret.as_ref(),
        );
        let committed = i64::from(boundary == MaterializePoint::Written);
        for (table, rows) in [
            ("revisions", 3),
            ("csv_sources", 2),
            ("archived_operations", 4),
            ("archived_revisions", 1),
            ("archived_events", 1),
            ("outbox", 0),
        ] {
            assert_eq!(
                count(&format!("SELECT count(*) FROM {table}")),
                committed * rows,
                "{table}"
            );
        }
        assert_eq!(fs::read(root.join(ACTIVE)).unwrap(), original);
    }
    // 同一 ready 事务重试必须逐项回读，不会再写入一套来源或回执。
    let mut candidate = Candidate::resume(target_id, target_device, candidate.key).unwrap();
    let reopened = candidate
        .prepare_restored_bound::<CsvSegment>(
            &input,
            &ticket,
            root,
            CANDIDATE_LIMITS,
            &flag(),
            |p| {
                assert!(p != MaterializePoint::Written);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(serde_json::to_value(&reopened).unwrap(), *expected);
    assert_ne!(candidate.ticket.target_id(), ticket.target_id());
    assert!(
        materialized::open(&db, &task.key, &candidate.ticket, &candidate.device, true).is_err()
    );
    let mut other = candidate.ticket.clone();
    other.version = Version::Restored;
    assert!(materialized::open(&db, &candidate.key, &other, &candidate.device, true).is_err());
    assert!(
        candidate
            .with_store(fresh.ticket(), root, false, |_| Ok(()))
            .is_err()
    );
    assert_eq!(
        restore_store::test_count(&db, &candidate.key, "PRAGMA user_version").unwrap(),
        1007
    );
    let active_tables = "SELECT count(*) FROM sqlite_schema
                        WHERE name IN ('csv_tasks','csv_rows','csv_batches','csv_context')";
    assert_eq!(
        restore_store::test_count(&db, &candidate.key, active_tables).unwrap(),
        0
    );
    assert_eq!(
        restore_store::test_count(
            &db,
            &candidate.key,
            "SELECT count(*) FROM csv_sources WHERE namespace='sample' AND source_id IN ('A','B')"
        )
        .unwrap(),
        2
    );
    let pending = &expected["facts"]["history"][1]["imports"]["rows"][2]["intent"];
    for (table, key) in [
        ("archived_operations", "operationId"),
        ("archived_revisions", "revisionId"),
        ("archived_events", "eventId"),
    ] {
        let id = pending[key].as_str().unwrap();
        assert_eq!(
            restore_store::test_count(
                &db,
                &candidate.key,
                &format!("SELECT count(*) FROM {table} WHERE id='{id}'")
            )
            .unwrap(),
            1
        );
    }
    let stage_db = stage_dir.join("stage.db");
    restore_store::test_sql(&stage_db, &task.key, "PRAGMA user_version=1004").unwrap();
    assert!(
        candidate
            .prepare_restored_bound::<CsvSegment>(
                &input,
                &ticket,
                root,
                CANDIDATE_LIMITS,
                &flag(),
                |_| Ok(())
            )
            .is_err()
    );
    restore_store::test_sql(&stage_db, &task.key, "PRAGMA user_version=1006").unwrap();
    task.abandon(root).unwrap();
    assert!(!stage_db.exists());
    let inspect = || {
        candidate.with_store(&ticket, root, false, |store| {
            materialized::inspect_restored_ready::<CsvSegment>(&store, CANDIDATE_LIMITS, &flag())
        })
    };
    assert_eq!(
        code(candidate.with_store(&ticket, root, true, |_| Ok(()))),
        "unsupported_restore_selection"
    );
    candidate
        .with_store(&ticket, root, false, |store| {
            assert_eq!(store.sequence()?, 0);
            assert_eq!(store.outbox_count()?, 0);
            Ok(())
        })
        .unwrap();
    assert_eq!(
        serde_json::to_value(inspect().unwrap().0).unwrap(),
        *expected
    );
    for (change, restore) in [
        (
            "UPDATE csv_sources SET source_id='C' WHERE source_id='B'",
            "UPDATE csv_sources SET source_id='B' WHERE source_id='C'",
        ),
        (
            "UPDATE archived_operations SET id='wrong' WHERE id LIKE '%67'",
            "UPDATE archived_operations SET id='00000000000000000000000000000067' WHERE id='wrong'",
        ),
        (
            "UPDATE archived_revisions SET id='wrong'",
            "UPDATE archived_revisions SET id='0000000000000000000000000000002b'",
        ),
        (
            "UPDATE archived_events SET id='wrong'",
            "UPDATE archived_events SET id='00000000000000000000000000000017'",
        ),
        (
            "UPDATE metadata SET sequence=1",
            "UPDATE metadata SET sequence=0",
        ),
        ("PRAGMA user_version=1005", "PRAGMA user_version=1007"),
    ] {
        restore_store::test_sql(&db, &candidate.key, change).unwrap();
        assert_eq!(code(inspect()), "materialization_mismatch");
        restore_store::test_sql(&db, &candidate.key, restore).unwrap();
    }
    assert_eq!(
        inspect()
            .unwrap()
            .0
            .verification
            .projection
            .net_assets_minor,
        "8800"
    );
    assert_eq!(blank.host(&candidate).recover().unwrap(), blank.original);
}
