use super::*;
use radishledger_core::archive_container::{self, CANDIDATE_LIMITS};
use sha2::{Digest, Sha256};
use std::sync::atomic::AtomicBool;

#[test]
fn csv_upgrade_preserves_original_book_receipt_and_outbox_across_process_death() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let run = "00000000000000000000000000000071";
    let local = b"public synthetic local";
    let password = b"public synthetic archive";
    let (_, recovery) = ok(call(root, run, json!({"kind":"newRecovery"}), &[]));
    let create = Zeroizing::new([local.as_slice(), &recovery].concat());
    let (created, _) = ok(call(root, run, json!({"kind":"create"}), &create));
    ok(call(root, run, json!({"kind":"confirm"}), &recovery));
    let identity = json!([created["vault"], created["device"]]);
    let process = |action: Value, expected: &Value, pause: Option<&str>, secret: &[u8]| {
        spawn_request(
            Path::new(env!("CARGO_BIN_EXE_m0-bootstrap-worker")),
            json!({"abi":1,"directory":root,"run":run,"action":action,
                "expected_identity":expected,"pause_at":pause,"include_ledger":true}),
            secret,
        )
    };
    let reopen = || {
        process(
            json!({"kind":"inspect","unlock":"password"}),
            &identity,
            None,
            local,
        )
    };
    let audit = || {
        ok(call(
            root,
            run,
            json!({"kind":"inspect","unlock":"recovery"}),
            &recovery,
        ))
        .0["audit"]
            .clone()
    };
    let save = |command: &Value| {
        ok(finish(process(
            json!({"kind":"saveLocal","unlock":"password","command":command}),
            &identity,
            None,
            local,
        )))
        .0
    };
    let id = |n: u32| format!("{n:032x}");
    let ids = |n| json!({"operationId":id(n),"eventId":id(n+1),"revisionId":id(n+2)});
    save(
        &json!({"kind":"account","id":id(1),"accountKind":"bank","name":"合成银行",
        "amountYuan":"100.00","businessDate":"2026-01-01","identity":ids(10)}),
    );
    let combined = Zeroizing::new([local.as_slice(), password.as_slice()].concat());
    let backup = |stage: &str| {
        let directory = root.join(stage);
        std::fs::create_dir(&directory).unwrap();
        let prepared = ok(finish(process(
            json!({"kind":"prepareArchive","unlock":"password",
            "stage":stage,"archive_bytes":password.len()}),
            &identity,
            None,
            &combined,
        )))
        .0;
        // 模拟已保存归档的重新选择。断言从文件读出的密文为原归档，并由独立口令认证。
        std::fs::copy(directory.join("sealed"), directory.join("source.rla")).unwrap();
        let bytes = std::fs::read(directory.join("source.rla")).unwrap();
        assert_eq!(json!(Sha256::digest(&bytes).as_slice()), prepared["digest"]);
        bytes
    };
    let upgrade = |stage: &str| {
        json!({"kind":"upgradeCsvStorage","unlock":"password",
        "stage":stage,"archive_bytes":password.len()})
    };
    backup("archive-before");
    let before_category = audit();
    save(&json!({"kind":"category","id":id(2),"categoryKind":"expense","name":"合成餐饮"}));
    assert_eq!(audit()["sequence"], before_category["sequence"]);
    assert_eq!(
        finish(process(
            upgrade("archive-before"),
            &identity,
            None,
            &combined
        ))
        .0["error"]["code"],
        "csv_upgrade_backup"
    );
    let expense = json!({"kind":"entry","direction":"expense","amountYuan":"12.34",
        "businessDate":"2026-01-02","accountId":id(1),"categoryId":id(2),"identity":ids(20)});
    save(&expense);
    let bytes = backup("archive-latest");
    let archived_facts = |input: &[u8]| {
        let _guard = ARCHIVE_KDF.lock().unwrap();
        let archive =
            archive_container::open(input, password, CANDIDATE_LIMITS, &AtomicBool::new(false))
                .unwrap();
        serde_json::to_value(&archive.contents().facts).unwrap()
    };
    let original_facts = archived_facts(&bytes);
    assert_eq!(original_facts["sourceSchema"], 1);
    assert!(original_facts["imports"].is_null());
    let action = upgrade("archive-latest");
    let state = ok(finish(reopen())).0;
    let before = audit();
    assert_eq!(state["schemaVersion"], 1);
    assert_eq!(state["book"]["balancesMinor"][id(1)], "8766");
    assert_eq!(state["book"]["recentEntries"][0]["id"], id(21));
    assert_eq!(state["lastSaveCommitted"], true);
    assert_eq!(before["operations"], json!([id(10), id(20)]));

    let original = root.join(format!("m0c-{run}"));
    let wraps = std::fs::read(original.join("bootstrap.json")).unwrap();
    let receipt = std::fs::read(original.join("save-attempt.json")).unwrap();
    for (expected, secret, code) in [
        (
            json!([id(40), id(41)]),
            combined.to_vec(),
            "selection_changed",
        ),
        (Value::Null, combined.to_vec(), "invalid_action"),
        (
            identity.clone(),
            [b"wrong local".as_slice(), password].concat(),
            "authentication_failed",
        ),
        (
            identity.clone(),
            [local.as_slice(), vec![b'x'; password.len()].as_slice()].concat(),
            "archive_unlock_failed",
        ),
    ] {
        assert_eq!(
            finish(process(action.clone(), &expected, None, &secret)).0["error"]["code"],
            code
        );
    }

    for (point, version) in [("csvUpgradePrepared", 1), ("csvUpgradeCommitted", 2)] {
        let mut child = process(action.clone(), &identity, Some(point), &combined);
        wait_at_marker(&original.join("paused.json"), &mut child, point);
        assert_eq!(finish(reopen()).0["error"]["code"], "vault_busy");
        assert_eq!(
            finish(process(action.clone(), &identity, None, &combined)).0["error"]["code"],
            "vault_busy"
        );
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
        let after = ok(finish(reopen())).0;
        assert_ne!(after["pid"], child.id());
        assert_eq!(after["schemaVersion"], version);
        if version == 1 {
            assert!(after["csvTargetId"].is_null());
        } else {
            assert_eq!(after["csvTargetId"].as_str().unwrap().len(), 32);
        }
        for field in ["vault", "device", "book", "lastSaveCommitted"] {
            assert_eq!(after[field], state[field], "{field}");
        }
        // 再次读取归档中的完整修订与原意图正文，仅允许版本与新导入上下文变化。
        let mut expected = original_facts.clone();
        expected["sourceSchema"] = json!(version);
        if version == 2 {
            expected["imports"] = json!({"sourceTargetId":after["csvTargetId"],
                "tasks":[],"rows":[],"sources":[],"batches":[],"undoTasks":[],"undoRows":[],"undoBatches":[]});
        }
        let after_bytes = backup(&format!("archive-{point}"));
        assert_eq!(archived_facts(&after_bytes), expected);
        assert_eq!(audit(), before);
        assert_eq!(
            std::fs::read(original.join("save-attempt.json")).unwrap(),
            receipt
        );
        assert_eq!(
            std::fs::read(original.join("bootstrap.json")).unwrap(),
            wraps
        );
    }
    let result = || ok(finish(process(action.clone(), &identity, None, &combined))).0;
    let migrated = result();
    assert_eq!(migrated["csvTargetId"].as_str().unwrap().len(), 32);
    assert_eq!(
        ok(finish(reopen())).0["csvTargetId"],
        migrated["csvTargetId"]
    );
    assert_eq!(result(), migrated);
    assert_eq!(save(&expense)["book"], state["book"]);
    assert_eq!(audit(), before);
    assert_eq!(
        std::fs::read(root.join("archive-latest/source.rla")).unwrap(),
        bytes
    );
}
