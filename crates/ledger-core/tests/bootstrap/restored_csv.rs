use super::*;

#[test]
fn restored_csv_candidate_reopens_in_new_process_without_archive_or_stage_key() {
    let root = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let run = "00000000000000000000000000000003";
    let password = b"public-restored-review-password";
    let artifact: Value = serde_json::from_str(include_str!(
        "../../../../docs/validation/archive-restored-csv-review-vector.json"
    ))
    .unwrap();
    let bytes: Vec<u8> = artifact["output"]["archiveHex"]
        .as_str()
        .unwrap()
        .as_bytes()
        .chunks_exact(2)
        .map(|b| u8::from_str_radix(std::str::from_utf8(b).unwrap(), 16).unwrap())
        .collect();
    let stage = "archive-history";
    let selected = cache.path().join(stage);
    std::fs::create_dir(&selected).unwrap();
    std::fs::write(selected.join("source.rla"), &bytes).unwrap();
    let stage_action = |action, secret: &[u8]| call(cache.path(), run, action, secret);
    let target = |action, secret: &[u8]| call(root.path(), run, action, secret);
    let prepare = json!({"kind":"prepareRestore","stage":stage});
    assert_eq!(
        stage_action(prepare.clone(), b"wrong").0["error"]["code"],
        "archive_unlock_failed"
    );
    assert_eq!(selected.read_dir().unwrap().count(), 1);
    let (report, key) = ok(stage_action(prepare.clone(), password));
    let ticket = &report["ticket"];
    assert_eq!(ticket["restored"], 3);
    let history = json!({
        "segments":3, "tasks":3, "pausedTasks":1,
        "sources":2, "pendingRows":1, "batches":3
    });
    assert_eq!(report["csvHistory"], history);
    let auth = Zeroizing::new([&key[..], password].concat());
    let inspect = |t: &Value| {
        stage_action(
            json!({"kind":"inspectRestore","stage":stage,"ticket":t}),
            &auth,
        )
    };
    let mut other_version = ticket.clone();
    other_version["restored"] = true.into();
    assert_eq!(
        inspect(&other_version).0["error"]["code"],
        "restore_mismatch"
    );
    let mut other_bytes = bytes.clone();
    *other_bytes.last_mut().unwrap() ^= 1;
    std::fs::write(selected.join("source.rla"), &other_bytes).unwrap();
    assert_eq!(inspect(ticket).0["error"]["code"], "restore_mismatch");
    std::fs::write(selected.join("source.rla"), &bytes).unwrap();
    assert_eq!(ok(inspect(ticket)).0, report);
    let register = |t: &Value, auth: &[u8]| {
        let action = json!({
            "kind": "registerRestoreCandidate",
            "ticket": t,
            "stage": stage,
            "input_directory": cache.path()
        });
        ok(target(action, auth)).0
    };
    let registered = register(ticket, &auth);
    let candidate = &registered["candidate"];
    let (_, protection) = ok(target(
        json!({"kind":"newRestoreProtection","candidate":candidate}),
        &[],
    ));
    let materialize = |t: &Value, k: &[u8], password: &[u8]| {
        let auth = Zeroizing::new([&protection[..], k, password].concat());
        let action = json!({
            "kind": "prepareRestoreCandidate",
            "candidate": candidate,
            "stage": stage,
            "ticket": t,
            "input_directory": cache.path()
        });
        target(action, &auth)
    };
    assert_eq!(
        materialize(ticket, &key, b"wrong").0["error"]["code"],
        "archive_unlock_failed"
    );
    let discard = |t: &Value, k: &[u8]| {
        ok(stage_action(
            json!({"kind":"discardRestore","ticket":t,"stage":stage}),
            k,
        ))
    };
    discard(ticket, &key);
    let (reselected, second_key) = ok(stage_action(prepare, password));
    let second = &reselected["ticket"];
    assert_ne!(second["taskId"], ticket["taskId"]);
    let auth2 = Zeroizing::new([&second_key[..], password].concat());
    assert_eq!(register(second, &auth2)["candidate"], *candidate);
    let result = ok(materialize(second, &second_key, password)).0;
    assert_eq!(result["csvHistory"], history);
    assert_eq!(result["canSelect"], false);
    assert_eq!(result["activeQueueCount"], 0);
    assert_eq!(result["netAssetsMinor"], "8800");
    assert_eq!(result["revisions"], 3);
    assert_eq!(result["intents"], 3);
    assert_eq!(result["ticket"]["restored"], 3);
    discard(second, &second_key);
    assert_eq!(std::fs::read(selected.join("source.rla")).unwrap(), bytes);
    drop(cache);
    let reopen = json!({"kind":"reopenRestoreCandidate","candidate":candidate});
    assert_eq!(ok(target(reopen, &protection)).0, result);
    assert_eq!(
        target(
            json!({"kind":"previewRestoreSwitch","candidate":candidate}),
            &protection
        )
        .0["error"]["code"],
        "unsupported_restore_selection"
    );
    assert_eq!(
        ok(target(json!({"kind":"locate"}), &[])).0["state"],
        "empty"
    );
}
