//! 正常宿主入口验证恢复账簿的批次提交、暂停续跑及独立归档恢复。
use super::*;
use radishledger_core::{
    archive_container::{self, CANDIDATE_LIMITS, host},
    csv_import::{self, Decision, Mapping},
    logical_snapshot,
    store::{DbKey, Store},
};
use std::sync::atomic::AtomicBool;

const RUN: &str = "00000000000000000000000000000019";
const PASSWORD: &[u8] = b"synthetic-registration-archive";
const CSV: &[u8] = b"kind,amount,date,currency,account,category,source,note\nE,1.01,2026-12-06,CNY,C,F,one,A\nE,2.02,2026-12-06,CNY,C,F,two,B\nE,3.03,2026-12-06,CNY,C,F,,C\n";
fn id(n: u32) -> String {
    format!("{n:032x}")
}

fn source_archive(choices: &Value) -> Vec<u8> {
    let temp = tempfile::tempdir().unwrap();
    let mut store =
        Store::create_csv_experiment(&temp.path().join("source.db"), &DbKey::random().unwrap())
            .unwrap();
    store.add_account(&id(1), "cash", "合成现金").unwrap();
    store.add_category(&id(2), "expense", "合成分类").unwrap();
    let mapping: Mapping = serde_json::from_value(json!({
        "fields":choices["fields"],"hasHeader":true,"sourceNamespace":"sample",
        "kinds":{"E":"expense"},"accounts":{"C":id(1)},"categories":{"F":id(2)}
    }))
    .unwrap();
    let cancel = AtomicBool::new(false);
    let plan = csv_import::prepare(&store, CSV, &mapping, &cancel).unwrap();
    let task = store
        .save_csv_task(&id(10), &plan, &[Decision::Import; 3], 1, &cancel)
        .unwrap();
    store
        .publish_csv_batch(&task.target_id, &task.id, 1, &cancel)
        .unwrap();
    store
        .set_csv_cancelled(&task.target_id, &task.id, true)
        .unwrap();
    let snapshot = store
        .logical_snapshot(
            logical_snapshot::Limits {
                rows: logical_snapshot::MAX_ROWS,
                bytes: logical_snapshot::MAX_BYTES,
            },
            &[],
            &cancel,
        )
        .unwrap();
    let _guard = ARCHIVE_KDF.lock().unwrap();
    archive_container::seal(&snapshot, PASSWORD, CANDIDATE_LIMITS, &cancel)
        .unwrap()
        .as_bytes()
        .to_vec()
}

// 暂存目录在返回前回收；每次调用者只得到候选报告与独立保护材料。
fn restore_empty(root: &Path, bytes: &[u8]) -> (Value, Zeroizing<Vec<u8>>) {
    let temp = tempfile::tempdir().unwrap();
    let stage = "archive-source";
    let folder = temp.path().join(stage);
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("source.rla"), bytes).unwrap();
    let (review, key) = ok(call(
        temp.path(),
        RUN,
        json!({"kind":"prepareRestore","stage":stage}),
        PASSWORD,
    ));
    let mut action = json!({"kind":"registerRestoreCandidate","stage":stage,
              "ticket":review["ticket"],"input_directory":temp.path()});
    let auth = Zeroizing::new([&key[..], PASSWORD].concat());
    let candidate = ok(call(root, RUN, action.clone(), &auth)).0["candidate"].clone();
    let (_, protection) = ok(call(
        root,
        RUN,
        json!({"kind":"newRestoreProtection","candidate":candidate}),
        &[],
    ));
    action["kind"] = json!("prepareRestoreCandidate");
    action["candidate"] = candidate;
    let result = ok(call(
        root,
        RUN,
        action,
        &Zeroizing::new([&protection[..], &auth].concat()),
    ))
    .0;
    (result, protection)
}

#[test]
fn selected_csv_survives_first_batch_process_death_and_resumes_after_pause() {
    let choices = json!({"hasHeader":true, "fields":["kind","amount","date","currency","account","category","sourceId","note"],
        "kinds":["expense"], "accounts":[id(1)], "categories":[id(2)]});
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let (initial, protection) = restore_empty(root, &source_archive(&choices));
    let candidate = &initial["candidate"];
    let run = |action, input: &[u8]| call(root, RUN, action, input);
    let confirm = ok(run(
        json!({"kind":"previewRestoreSwitch","candidate":candidate}),
        &protection,
    ))
    .0;
    ok(run(
        json!({"kind":"confirmRestoreSwitch","candidate":candidate,"confirmation":confirm["confirmation"]}),
        &protection,
    ));
    let selection = ok(run(json!({"kind":"locate"}), &[])).0["selection"].clone();
    let selected = |operation| json!({"kind":"selectedLedger","candidate":candidate,"selection":selection,"operation":operation});
    let combined = Zeroizing::new([&protection[..], PASSWORD].concat());
    let backup = |stage: &str| {
        let folder = root.join(stage);
        std::fs::create_dir(&folder).unwrap();
        let report = ok(run(
            selected(json!({"kind":"prepareArchive","stage":stage,"archive_bytes":PASSWORD.len()})),
            &combined,
        ))
        .0;
        let sealed = std::fs::read(folder.join("sealed")).unwrap();
        std::fs::write(folder.join("readback"), &sealed).unwrap();
        assert_eq!(
            ok(run(
                json!({"kind":"verifyArchive","stage":stage,"digest":report["digest"]}),
                PASSWORD
            ))
            .0["verified"],
            true
        );
        sealed
    };
    let before = backup("archive-before");
    assert_eq!(before[10..12], [0, 2]);
    std::fs::write(root.join("archive-before/source.rla"), before).unwrap();
    let target = ok(run(selected(json!({"kind":"upgradeCsvStorage","stage":"archive-before","archive_bytes":PASSWORD.len()})), &combined)).0["csvTargetId"].clone();
    let csv = |op| selected(json!({"kind":"csvImport","operation":op}));
    // 同一个 taskId 在两个不同 target 下有不同的所有者。
    let mut plan = json!({"kind":"review","target":target,"task":id(10),"batch_size":2,
        "preview":{"sequence":0,"file_bytes":CSV.len(),"credential_bytes":protection.len()}});
    let input = |file: &[u8], choices: &Value, decisions: Value| {
        Zeroizing::new(
            [
                &protection[..],
                file,
                &serde_json::to_vec(
                    &json!({"choices":choices,"namespace":"sample","decisions":decisions}),
                )
                .unwrap(),
            ]
            .concat(),
        )
    };
    let review = ok(run(csv(plan.clone()), &input(CSV, &choices, Value::Null))).0;
    let inherited = &review["inheritedTasks"][0];
    assert_eq!(inherited["taskId"], id(10));
    assert_ne!(inherited["sourceTargetId"], target);
    assert_eq!(
        inherited["processedRange"],
        json!({"firstRecord":1,"lastRecord":1})
    );
    assert_eq!(inherited["state"], "cancelled");
    assert_eq!(
        inherited["mappingFingerprint"],
        review["mappingFingerprint"]
    );
    assert_eq!(inherited["mapping"]["fields"], choices["fields"]);
    assert_eq!(review["csvPreview"]["rows"][0]["source"], "imported");
    assert_eq!(review["csvPreview"]["rows"][1]["source"], "none");
    assert_eq!(review["csvPreview"]["rows"][2]["sourceId"], Value::Null);
    let changed = String::from_utf8(CSV.to_vec())
        .unwrap()
        .replace("one,A", "one,X");
    let conflict = ok(run(
        csv(plan.clone()),
        &input(changed.as_bytes(), &choices, Value::Null),
    ))
    .0;
    assert_eq!(
        conflict["csvPreview"]["rows"][0]["errors"][0]["code"],
        "csv_source_conflict"
    );
    assert_eq!(conflict["inheritedTasks"], json!([]));
    let decisions = json!(["skip", "import", "import"]);
    let request = input(CSV, &choices, decisions.clone());
    plan["kind"] = json!("register");
    plan["proof"] = review["proof"].clone();
    let error = |action: Value, bytes: &[u8]| run(action, bytes).0["error"]["code"].clone();
    let mut foreign = plan.clone();
    foreign["target"] = inherited["sourceTargetId"].clone();
    assert_eq!(error(csv(foreign), &request), "stale_csv_preview");
    let mut obsolete = csv(plan.clone());
    obsolete["selection"] = json!(id(77));
    assert_eq!(error(obsolete, &request), "selection_stale");
    let mut changed_mapping = choices.clone();
    changed_mapping["fields"][7] = json!("ignore");
    assert_eq!(
        error(
            csv(plan.clone()),
            &input(CSV, &changed_mapping, decisions.clone())
        ),
        "stale_csv_preview"
    );
    assert_eq!(
        error(
            csv(plan.clone()),
            &input(CSV, &choices, json!(["import", "import", "skip"]))
        ),
        "csv_duplicate_source"
    );
    let query = csv(json!({"kind":"tasks","target":target,"after":null}));
    assert_eq!(ok(run(query.clone(), &protection)).0["tasks"], json!([]));
    let saved = ok(run(csv(plan.clone()), &request)).0;
    assert_eq!(saved["task"]["nextRecord"], 1);
    assert_eq!(saved["task"]["state"], "ready");
    assert_eq!(ok(run(csv(plan.clone()), &request)).0, saved);
    assert_eq!(
        error(
            csv(plan),
            &input(CSV, &choices, json!(["skip", "skip", "skip"]))
        ),
        "operation_reused"
    );
    assert_eq!(
        ok(run(query.clone(), &protection)).0["tasks"],
        json!([saved["task"]])
    );
    let open_action =
        json!({"kind":"openSelectedRestore","candidate":candidate,"selection":selection});
    let open = || ok(run(open_action.clone(), &protection)).0;
    let before = open();
    assert_eq!(before["sequence"], 0);
    assert_eq!(before["activeQueueCount"], 0);
    let pending = backup("archive-pending");
    let read_history = |archive: &[u8]| {
        assert_eq!(archive[10..12], [0, 3]);
        let _guard = ARCHIVE_KDF.lock().unwrap();
        let opened =
            host::open(archive, PASSWORD, CANDIDATE_LIMITS, &AtomicBool::new(false)).unwrap();
        json!(opened.snapshot.inherited)
    };
    let history = read_history(&pending);
    assert_eq!(history.as_array().unwrap().len(), 2);
    assert_eq!(
        history[0]["imports"]["batches"].as_array().unwrap().len(),
        1
    );
    let local = &history[1];
    assert_eq!(local["sequence"], 0);
    assert_eq!(local["intentHistory"], json!([]));
    let imports = &local["imports"];
    assert_eq!(imports["sourceTargetId"], target);
    assert_eq!(imports["sources"], json!([]));
    assert_eq!(imports["batches"], json!([]));
    assert_eq!(imports["tasks"][0]["id"], id(10));
    assert_eq!(
        imports["tasks"][0]["mappingFingerprint"],
        review["mappingFingerprint"]
    );
    assert_eq!(imports["tasks"][0]["decisions"], decisions);
    for (i, row) in imports["rows"].as_array().unwrap().iter().enumerate() {
        assert_eq!(row["record"], i + 1);
        assert_eq!(row["rowId"].as_str().unwrap().len(), 32);
        assert_eq!(row["outcome"], "pending");
        assert_eq!(row["intent"].is_object(), i > 0);
    }
    let pending_event = &imports["rows"][1]["intent"]["eventId"];
    let collision = selected(json!({"kind":"saveLocal","command":{"kind":"entry",
        "direction":"expense","amountYuan":"0.12","businessDate":"2026-12-06","accountId":id(1),
        "categoryId":id(2),"identity":{"operationId":id(101),"eventId":pending_event,"revisionId":id(103)}}}));
    assert_eq!(error(collision, &protection), "materialization_mismatch");
    assert_eq!(open(), before);

    let publish = |target: &Value, first: usize| {
        csv(json!({"kind":"publish","target":target,"task":id(10),"first":first}))
    };
    assert_eq!(
        error(
            publish(&review["inheritedTasks"][0]["sourceTargetId"], 1),
            &protection
        ),
        "csv_target_changed"
    );
    let action = publish(&target, 1);
    assert_eq!(error(publish(&target, 2), &protection), "csv_batch_order");
    let kill_at_batch_boundary = |point| {
        let mut child = start(root, RUN, action.clone(), Some(point), &protection);
        wait_at_marker(
            &root.join("restore-csv-batch-paused.json"),
            &mut child,
            point,
        );
        let competing = run(action.clone(), &protection).0;
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());
        assert_eq!(competing["error"]["code"], "vault_busy");
    };
    kill_at_batch_boundary("selectedCsvBatchPrepared");
    assert_eq!(open(), before);
    assert_eq!(read_history(&backup("archive-rollback")), history);

    kill_at_batch_boundary("selectedCsvBatchCommitted");
    let committed = open();
    assert_eq!(committed["sequence"], 1);
    assert_eq!(committed["activeQueueCount"], 1);
    assert_eq!(committed["netAssetsMinor"], "-303");
    let reply = ok(run(action.clone(), &protection)).0;
    assert_eq!(
        reply["batch"],
        json!({"firstRecord":1,"lastRecord":2,"imported":1,"skipped":1,"replayed":true})
    );
    for (field, expected) in [("nextRecord", 3), ("imported", 1), ("skipped", 1)] {
        assert_eq!(reply["task"][field], expected, "{field}");
    }
    assert_eq!(ok(run(action.clone(), &protection)).0, reply);
    assert_eq!(open(), committed);

    let published = backup("archive-published");
    let after = read_history(&published);
    assert_eq!(after.as_array().unwrap().len(), 2);
    assert_eq!(after[0], history[0]);
    assert_eq!(after[0]["imports"]["sources"][0]["sourceId"], "one");
    assert_eq!(after[1]["sequence"], 1);
    let published_imports = &after[1]["imports"];
    assert_eq!(published_imports["sourceTargetId"], target);
    assert_eq!(
        published_imports["batches"],
        json!([{"taskId":id(10),"firstRecord":1,"lastRecord":2,"imported":1,"skipped":1}])
    );
    let rows = published_imports["rows"].as_array().unwrap();
    assert_eq!(rows.len(), 3);
    for (i, outcome) in ["skipped", "imported", "pending"].iter().enumerate() {
        assert_eq!(rows[i]["outcome"], *outcome);
        assert_eq!(rows[i]["rowId"], imports["rows"][i]["rowId"]);
        assert_eq!(rows[i]["intent"], imports["rows"][i]["intent"]);
    }
    let imported = &rows[1]["intent"];
    assert_eq!(after[1]["intentHistory"], json!([imported]));
    assert_eq!(
        published_imports["sources"],
        json!([{"namespace":"sample","sourceId":"two",
        "event":imported["event"],"eventId":imported["eventId"],"revisionId":imported["revisionId"]}])
    );

    let pause = |target: &Value, paused: bool| {
        csv(json!({"kind":"pause","target":target,"task":id(10),"paused":paused}))
    };
    assert_eq!(
        error(pause(&inherited["sourceTargetId"], true), &protection),
        "csv_target_changed"
    );
    let mut stale_pause = pause(&target, true);
    stale_pause["selection"] = json!(id(77));
    assert_eq!(error(stale_pause, &protection), "selection_stale");

    let mut paused_task = reply["task"].clone();
    paused_task["state"] = json!("cancelled");
    for _ in 0..2 {
        assert_eq!(
            ok(run(pause(&target, true), &protection)).0["task"],
            paused_task
        );
    }
    // 每次 run 均使用新进程；重开、查任务和重读首批回执都不启动下一批。
    let reopened = open();
    assert_eq!(reopened["sequence"], 1);
    assert_eq!(reopened["activeQueueCount"], 1);
    assert_eq!(reopened["netAssetsMinor"], "-303");
    assert_eq!(
        ok(run(query.clone(), &protection)).0["tasks"],
        json!([paused_task])
    );
    let paused_receipt = ok(run(action.clone(), &protection)).0;
    assert_eq!(paused_receipt["batch"], reply["batch"]);
    assert_eq!(paused_receipt["task"], paused_task);
    let next = paused_task["nextRecord"].as_u64().unwrap() as usize;
    let second = publish(&target, next);
    assert_eq!(error(second.clone(), &protection), "csv_task_stopped");
    assert_eq!(open(), reopened);

    let paused = backup("archive-paused");
    let mut expected_paused_history = after.clone();
    expected_paused_history[1]["imports"]["tasks"][0]["state"] = json!("cancelled");
    assert_eq!(read_history(&paused), expected_paused_history);

    for _ in 0..2 {
        assert_eq!(
            ok(run(pause(&target, false), &protection)).0["task"],
            reply["task"]
        );
    }
    assert_eq!(open(), committed);
    let completed = ok(run(second.clone(), &protection)).0;
    assert_eq!(
        completed["batch"],
        json!({"firstRecord":3,"lastRecord":3,"imported":1,"skipped":0,"replayed":false})
    );
    assert_eq!(completed["task"]["state"], "complete");
    assert_eq!(completed["task"]["nextRecord"], 4);
    assert_eq!(completed["task"]["imported"], 2);
    assert_eq!(completed["task"]["skipped"], 1);
    for paused in [true, false] {
        assert_eq!(
            ok(run(pause(&target, paused), &protection)).0["task"],
            completed["task"]
        );
    }
    let mut second_replay = completed.clone();
    second_replay["batch"]["replayed"] = json!(true);
    assert_eq!(ok(run(second, &protection)).0, second_replay);
    let first_replay = ok(run(action, &protection)).0;
    assert_eq!(first_replay["batch"], reply["batch"]);
    assert_eq!(first_replay["task"], completed["task"]);
    let finished = open();
    assert_eq!(finished["sequence"], 2);
    assert_eq!(finished["activeQueueCount"], 2);
    assert_eq!(finished["netAssetsMinor"], "-606");

    let all_batches = backup("archive-complete");
    let finished_history = read_history(&all_batches);
    assert_eq!(finished_history.as_array().unwrap().len(), 2);
    assert_eq!(finished_history[0], after[0]);
    let mut expected_finished_history = after;
    let tail = &mut expected_finished_history[1];
    tail["sequence"] = json!(2);
    let imports = &mut tail["imports"];
    imports["tasks"][0]["state"] = json!("complete");
    imports["tasks"][0]["nextRecord"] = json!(4);
    imports["rows"][2]["outcome"] = json!("imported");
    let last_intent = imports["rows"][2]["intent"].clone();
    imports["batches"]
        .as_array_mut()
        .unwrap()
        .push(json!({"taskId":id(10),"firstRecord":3,"lastRecord":3,"imported":1,"skipped":0}));
    let intents = tail["intentHistory"].as_array_mut().unwrap();
    intents.push(last_intent);
    intents.sort_by(|left, right| {
        left["operationId"]
            .as_str()
            .cmp(&right["operationId"].as_str())
    });
    // 第 3 行无来源 ID，提交后仍只保留第 2 行的来源绑定。
    assert_eq!(finished_history, expected_finished_history);

    drop(temp);
    for (archive, balance, batches, next, state, historical_sequence) in [
        (&pending, "-101", 0, 1, "ready", 0),
        (&published, "-303", 1, 3, "ready", 1),
        (&paused, "-303", 1, 3, "cancelled", 1),
        (&all_batches, "-606", 2, 4, "complete", 2),
    ] {
        let fresh = tempfile::tempdir().unwrap();
        let (restored, new_protection) = restore_empty(fresh.path(), archive);
        let reopened = ok(call(
            fresh.path(),
            RUN,
            json!({"kind":"reopenRestoreCandidate","candidate":restored["candidate"]}),
            &new_protection,
        ))
        .0;
        assert_eq!(reopened, restored);
        assert_eq!(
            reopened["lastSegmentCsv"],
            json!({"sourceTargetId":target,"tasks":1,"rows":3,"batches":batches,"taskSample":[{
                "id":id(10), "state":state,"nextRecord":next,"total":3,"mappingFingerprint":review["mappingFingerprint"]
            }]})
        );
        // 报告保留尾段历史序号；候选重开的内部检查另要求当前库序号和 outbox 为空。
        assert_eq!(reopened["sequence"], historical_sequence);
        assert_eq!(reopened["activeQueueCount"], 0);
        assert_eq!(reopened["netAssetsMinor"], balance);
        let switch = call(
            fresh.path(),
            RUN,
            json!({"kind":"previewRestoreSwitch","candidate":restored["candidate"]}),
            &new_protection,
        )
        .0;
        assert_eq!(switch["error"]["code"], "unsupported_restore_selection");
    }
}
