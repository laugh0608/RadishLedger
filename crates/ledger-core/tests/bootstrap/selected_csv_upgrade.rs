//! 已选 1005 布局经正常进程入口升级，原选择、账务与未发送意图完整保留。
use super::*;
use radishledger_core::archive_container::{CANDIDATE_LIMITS, host};
use std::sync::atomic::AtomicBool;

#[test]
fn selected_csv_upgrade_survives_process_death() {
    exercise(None);
}

#[test]
#[ignore = "需独立保留的升级前 worker 实际读写旧布局并拒绝新布局"]
fn selected_csv_upgrade_previous_worker_refuses_new_layout() {
    let path = std::env::var_os("M0_PREVIOUS_SELECTED_WORKER").expect("previous worker required");
    exercise(Some(Path::new(&path)));
}

fn exercise(previous: Option<&Path>) {
    let current = Path::new(env!("CARGO_BIN_EXE_m0-bootstrap-worker"));
    let original = previous.unwrap_or(current);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = "00000000000000000000000000000018";
    let stage = "archive-source";
    let folder = root.join(stage);
    std::fs::create_dir(&folder).unwrap();
    let vector: Value = serde_json::from_str(include_str!(
        "../../../../docs/validation/archive-restored-review-vector.json"
    ))
    .unwrap();
    let bytes: Vec<u8> = vector["output"]["archiveHex"]
        .as_str()
        .unwrap()
        .as_bytes()
        .chunks_exact(2)
        .map(|p| u8::from_str_radix(std::str::from_utf8(p).unwrap(), 16).unwrap())
        .collect();
    std::fs::write(folder.join("source.rla"), &bytes).unwrap();
    let password = b"public-restored-review-password";
    let invoke = |worker: &Path, action: Value, input: &[u8]| {
        finish(start_request_with_worker(
            worker, root, run, action, None, None, input,
        ))
    };
    let old = |action, input: &[u8]| ok(invoke(original, action, input));
    let now = |action, input: &[u8]| ok(invoke(current, action, input)).0;
    let (prepared, key) = old(json!({"kind":"prepareRestore","stage":stage}), password);
    let register = json!({"kind":"registerRestoreCandidate","stage":stage,
                          "ticket":prepared["ticket"],"input_directory":root});
    let auth = Zeroizing::new([&key[..], password].concat());
    let candidate = old(register.clone(), &auth).0["candidate"].clone();
    let (_, protection) = old(
        json!({"kind":"newRestoreProtection","candidate":candidate}),
        &[],
    );
    let mut prepare = register;
    prepare["kind"] = json!("prepareRestoreCandidate");
    prepare["candidate"] = candidate.clone();
    old(prepare, &Zeroizing::new([&protection[..], &auth].concat()));
    let preview = old(
        json!({"kind":"previewRestoreSwitch","candidate":candidate}),
        &protection,
    )
    .0;
    old(
        json!({"kind":"confirmRestoreSwitch","candidate":candidate,
               "confirmation":preview["confirmation"]}),
        &protection,
    );
    let selection = old(json!({"kind":"locate"}), &[]).0["selection"].clone();
    let open = json!({"kind":"openSelectedRestore","candidate":candidate,"selection":selection});
    old(open.clone(), &protection);
    let selected = |op: Value| {
        json!({"kind":"selectedLedger","candidate":candidate,
                                      "selection":selection,"operation":op})
    };
    let combined = Zeroizing::new([&protection[..], password].concat());
    let backup = |stage: &str| {
        let folder = root.join(stage);
        std::fs::create_dir(&folder).unwrap();
        now(
            selected(json!({"kind":"prepareArchive","stage":stage,"archive_bytes":password.len()})),
            &combined,
        );
        let bytes = std::fs::read(folder.join("sealed")).unwrap();
        std::fs::write(folder.join("source.rla"), &bytes).unwrap();
        let _guard = ARCHIVE_KDF.lock().unwrap();
        let decoded =
            host::open(&bytes, password, CANDIDATE_LIMITS, &AtomicBool::new(false)).unwrap();
        json!([
            decoded.snapshot.ledger,
            decoded.snapshot.inherited,
            decoded.verification
        ])
    };
    let id = |n: u32| format!("{n:032x}");
    let upgrade = |stage: &str| {
        selected(json!({"kind":"upgradeCsvStorage","stage":stage,"archive_bytes":password.len()}))
    };
    backup("archive-before");
    let category = selected(
        json!({"kind":"saveLocal","command":{"kind":"category","id":id(500),
                                   "categoryKind":"expense","name":"合成交通"}}),
    );
    old(category, &protection);
    let check_error = |action: Value, secret: &[u8], code: &str| {
        assert_eq!(invoke(current, action, secret).0["error"]["code"], code);
    };
    // 新分类不会推进 outbox 序号，仍必须使旧备份失效。
    check_error(upgrade("archive-before"), &combined, "csv_upgrade_backup");
    let expense = selected(json!({"kind":"saveLocal","command":{"kind":"entry",
        "direction":"expense","amountYuan":"0.37","businessDate":"2026-12-06","accountId":id(1),
        "categoryId":id(500),"identity":{"operationId":id(501),"eventId":id(502),"revisionId":id(503)}}}));
    old(expense.clone(), &protection);
    let before = now(open.clone(), &protection);
    assert_eq!(before["schemaVersion"], 1005);
    assert_eq!(before["activeQueueCount"], 1);
    assert_eq!(before["lastSaveCommitted"], true);
    let facts = backup("archive-latest");
    let action = upgrade("archive-latest");
    let mut stale = action.clone();
    stale["selection"] = json!(id(600));
    check_error(stale, &combined, "selection_stale");
    check_error(
        action.clone(),
        &Zeroizing::new([&protection[..], &vec![b'x'; password.len()]].concat()),
        "archive_unlock_failed",
    );
    check_error(
        action.clone(),
        &Zeroizing::new([&[0_u8; 32][..], password].concat()),
        "authentication_failed",
    );
    let receipt_path = root.join(format!("restore-save-{}.json", selection.as_str().unwrap()));
    let read_bindings = || {
        ["restore-candidate.json", "restore-selection-v1.json"]
            .map(|name| std::fs::read(root.join(name)).unwrap())
    };
    let bindings = read_bindings();
    let receipt = std::fs::read(&receipt_path).unwrap();
    for (point, layout) in [("csvUpgradePrepared", 1005), ("csvUpgradeCommitted", 1008)] {
        let mut child = start(root, run, action.clone(), Some(point), &combined);
        wait_at_marker(&root.join("restore-upgrade-paused.json"), &mut child, point);
        check_error(action.clone(), &combined, "vault_busy");
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
        let report = now(open.clone(), &protection);
        assert_eq!(report["schemaVersion"], layout);
        for field in [
            "selection",
            "candidate",
            "book",
            "lastSaveCommitted",
            "activeQueueCount",
            "intents",
        ] {
            assert_eq!(report[field], before[field], "{field}");
        }
        assert_eq!(report["csvTargetId"].is_null(), layout == 1005);
        assert_eq!(backup(&format!("archive-{point}")), facts);
        assert_eq!(read_bindings(), bindings);
        assert_eq!(std::fs::read(&receipt_path).unwrap(), receipt);
    }
    let target = now(open.clone(), &protection)["csvTargetId"].clone();
    assert_eq!(target.as_str().unwrap().len(), 32);
    assert_eq!(now(action.clone(), &combined)["csvTargetId"], target);
    if let Some(previous) = previous {
        for request in [open.clone(), expense.clone()] {
            assert_eq!(
                invoke(previous, request, &protection).0["error"]["code"],
                "materialization_mismatch"
            );
        }
    }
    assert_eq!(now(expense.clone(), &protection)["book"], before["book"]);
    let mut another = expense;
    another["operation"]["command"]["identity"] =
        json!({"operationId":id(511),"eventId":id(512),"revisionId":id(513)});
    now(another, &protection);
    let after = now(open, &protection);
    assert_eq!(after["activeQueueCount"], 2);
    assert_eq!(after["csvTargetId"], target);
    assert_eq!(
        after["netAssetsMinor"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap(),
        before["netAssetsMinor"]
            .as_str()
            .unwrap()
            .parse::<i64>()
            .unwrap()
            - 37
    );
    check_error(action, &combined, "csv_upgrade_backup");
    let latest = backup("archive-finalbook");
    assert_eq!(
        latest[1].as_array().unwrap().last().unwrap()["intentHistory"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(std::fs::read(folder.join("source.rla")).unwrap(), bytes);
}
