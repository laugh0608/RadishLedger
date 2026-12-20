use super::*;

#[test]
fn local_book_reopens_receipts_transactions_and_balances_across_processes() {
    let dir = tempfile::tempdir().unwrap();
    let directory = dir.path();
    let run = "00000000000000000000000000000001";
    let password = b"synthetic local ledger process test";
    let (_, recovery) = ok(call(directory, run, json!({"kind":"newRecovery"}), &[]));
    let mut create_input = Zeroizing::new(password.to_vec());
    create_input.extend_from_slice(&recovery);
    let (created, _) = ok(call(
        directory,
        run,
        json!({"kind":"create"}),
        &create_input,
    ));
    let identity = json!([created["vault"], created["device"]]);
    let process = |action, pause| {
        spawn_request(
            Path::new(env!("CARGO_BIN_EXE_m0-bootstrap-worker")),
            json!({"abi":1,"directory":directory,"run":run,"action":action,
                   "pause_at":pause,"expected_identity":identity,"include_ledger":true}),
            password,
        )
    };
    let save = |command, pause| {
        process(
            json!({"kind":"saveLocal","unlock":"password","command":command}),
            pause,
        )
    };
    let reopen = || {
        ok(finish(process(
            json!({"kind":"inspect","unlock":"password"}),
            None,
        )))
        .0
    };
    let id = |n: usize| format!("{n:032x}");
    let write_identity = |n| json!({"operationId":id(n),"eventId":id(n+1),"revisionId":id(n+2)});
    // A01 的银行期初和收入，另在同一账户录入 30 元支出以核对借贷方向。
    let account = json!({"kind":"account","id":id(1),"accountKind":"bank","name":"合成银行",
        "amountYuan":"1000.00","businessDate":"2026-01-01","identity":write_identity(10)});
    let income_category =
        json!({"kind":"category","id":id(2),"categoryKind":"income","name":"合成工资"});
    let expense_category =
        json!({"kind":"category","id":id(3),"categoryKind":"expense","name":"合成餐饮"});
    let income = json!({"kind":"entry","direction":"income","amountYuan":"2000.00",
        "businessDate":"2026-01-05","accountId":id(1),"categoryId":id(2),"identity":write_identity(20)});
    let expense = json!({"kind":"entry","direction":"expense","amountYuan":"30.00",
        "businessDate":"2026-01-07","accountId":id(1),"categoryId":id(3),"identity":write_identity(30)});

    assert_eq!(
        finish(save(account.clone(), None)).0["error"]["code"],
        "recovery_unconfirmed"
    );
    ok(call(directory, run, json!({"kind":"confirm"}), &recovery));
    let mut bad_opening = account.clone();
    bad_opening["businessDate"] = json!("2026-02-29");
    assert_eq!(
        finish(save(bad_opening, None)).0["error"]["code"],
        "invalid_calendar_date"
    );
    assert_eq!(reopen()["book"]["accounts"], json!([]));

    let pending = save(account.clone(), Some("localSavePrepared"));
    let pending_pid = pending.id();
    kill_at(directory, run, pending, "localSavePrepared");
    let rolled_back = reopen();
    assert_ne!(rolled_back["pid"], pending_pid);
    assert_eq!(rolled_back["lastSaveCommitted"], false);
    assert_eq!(rolled_back["book"]["accounts"], json!([]));
    let (opened, _) = ok(finish(save(account.clone(), None)));
    let (replayed, _) = ok(finish(save(account, None)));
    assert_eq!(opened["book"], replayed["book"]);
    assert_eq!(opened["book"]["balancesMinor"][id(1)], "100000");
    assert_eq!(opened["book"]["recentEntries"], json!([]));

    for category in [income_category, expense_category] {
        let (registered, _) = ok(finish(save(category.clone(), None)));
        assert_eq!(
            registered["book"],
            ok(finish(save(category, None))).0["book"]
        );
    }
    let mut wrong_category = income.clone();
    wrong_category["categoryId"] = json!(id(3));
    assert_eq!(
        finish(save(wrong_category, None)).0["error"]["code"],
        "category_type_mismatch"
    );
    let (recorded, _) = ok(finish(save(income, None)));
    assert_eq!(recorded["book"]["balancesMinor"][id(1)], "300000");

    let pending = save(expense.clone(), Some("localSaveCommitted"));
    let pending_pid = pending.id();
    kill_at(directory, run, pending, "localSaveCommitted");
    let reopened = reopen();
    assert_ne!(reopened["pid"], pending_pid);
    assert_eq!(reopened["lastSaveCommitted"], true);
    assert_eq!(reopened["book"]["balancesMinor"][id(1)], "297000");
    let rows = reopened["book"]["recentEntries"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    for (row, event, kind, amount, date, category) in [
        (&rows[0], id(31), "expense", "3000", "2026-01-07", id(3)),
        (&rows[1], id(21), "income", "200000", "2026-01-05", id(2)),
    ] {
        assert_eq!(row["id"], event);
        assert_eq!(row["kind"], kind);
        assert_eq!(row["amountMinor"], amount);
        assert_eq!(row["businessDate"], date);
        assert_eq!(row["accountId"], id(1));
        assert_eq!(row["categoryId"], category);
    }
    assert_eq!(ok(finish(save(expense, None))).0["book"], reopened["book"]);
    let (audit, _) = ok(call(
        directory,
        run,
        json!({"kind":"inspect","unlock":"password"}),
        password,
    ));
    assert_eq!(audit["audit"]["sequence"], 3);
    assert_eq!(audit["audit"]["operations"].as_array().unwrap().len(), 3);
    let edit = json!({"kind":"reviseEntry","amountYuan":"25.00","businessDate":"2026-02-01",
        "previousRevisionId":rows[0]["revisionId"],
        "identity":{"eventId":rows[0]["id"],"operationId":id(40),"revisionId":id(41)}});
    kill_at(
        directory,
        run,
        save(edit.clone(), Some("localSavePrepared")),
        "localSavePrepared",
    );
    let uncommitted = reopen();
    assert_eq!(uncommitted["lastSaveCommitted"], false);
    assert_eq!(uncommitted["book"], reopened["book"]);
    kill_at(
        directory,
        run,
        save(edit.clone(), Some("localSaveCommitted")),
        "localSaveCommitted",
    );
    let committed = reopen();
    assert_eq!(committed["lastSaveCommitted"], true);
    assert_eq!(committed["book"]["balancesMinor"][id(1)], "297500");
    let revised = committed["book"]["recentEntries"].as_array().unwrap();
    assert_eq!(revised.len(), 2);
    assert_eq!(revised[0]["id"], rows[0]["id"]);
    assert_eq!(revised[0]["revisionId"], id(41));
    assert_eq!(revised[0]["businessDate"], "2026-02-01");
    assert_eq!(revised[1], rows[1]);
    assert_eq!(ok(finish(save(edit, None))).0["book"], committed["book"]);
    let delete = json!({"kind":"deleteEntry","previousRevisionId":id(41),
        "identity":{"eventId":id(31),"operationId":id(50),"revisionId":id(51)}});
    kill_at(
        directory,
        run,
        save(delete.clone(), Some("localSavePrepared")),
        "localSavePrepared",
    );
    let pending_delete = reopen();
    assert_eq!(pending_delete["lastSaveCommitted"], false);
    assert_eq!(pending_delete["book"], committed["book"]);
    kill_at(
        directory,
        run,
        save(delete.clone(), Some("localSaveCommitted")),
        "localSaveCommitted",
    );
    let deleted = reopen();
    assert_eq!(deleted["lastSaveCommitted"], true);
    assert_eq!(deleted["book"]["balancesMinor"][id(1)], "300000");
    assert_eq!(deleted["book"]["recentEntries"], json!([rows[1]]));
    assert_eq!(ok(finish(save(delete, None))).0["book"], deleted["book"]);
    let (audit, _) = ok(call(
        directory,
        run,
        json!({"kind":"inspect","unlock":"password"}),
        password,
    ));
    let snapshot = &audit["audit"]["snapshot"];
    assert_eq!(snapshot["deletedEventIds"], json!([id(31)]));
    assert_eq!(snapshot["selectedRevisionIds"][id(31)], id(51));
    assert_eq!(audit["audit"]["revisions"], 5);
    assert_eq!(
        audit["audit"]["operations"],
        json!([id(10), id(20), id(30), id(40), id(50)])
    );
    let restore = json!({"kind":"restoreEntry","previousRevisionId":id(51),
        "identity":{"eventId":id(31),"operationId":id(60),"revisionId":id(61)},
        "sequence":deleted["book"]["sequence"]});
    assert_eq!(
        deleted["book"]["deletedEntries"]["recentEntries"][0]["revisionId"],
        id(51)
    );
    kill_at(
        directory,
        run,
        save(restore.clone(), Some("localSavePrepared")),
        "localSavePrepared",
    );
    let pending_restore = reopen();
    assert_eq!(pending_restore["lastSaveCommitted"], false);
    assert_eq!(pending_restore["book"], deleted["book"]);
    kill_at(
        directory,
        run,
        save(restore.clone(), Some("localSaveCommitted")),
        "localSaveCommitted",
    );
    let restored = reopen();
    assert_eq!(restored["lastSaveCommitted"], true);
    let book = &restored["book"];
    assert_eq!(book["balancesMinor"][id(1)], "297500");
    assert!(book.get("deletedEntries").is_none());
    let mut expected = revised[0].clone();
    expected["revisionId"] = id(61).into();
    assert_eq!(book["recentEntries"], json!([expected, rows[1]]));
    assert_eq!(ok(finish(save(restore, None))).0["book"], *book);
    let (audit, _) = ok(call(
        directory,
        run,
        json!({"kind":"inspect","unlock":"password"}),
        password,
    ));
    assert_eq!(audit["audit"]["snapshot"]["deletedEventIds"], json!([]));
    assert_eq!(
        audit["audit"]["snapshot"]["selectedRevisionIds"][id(31)],
        id(61)
    );
    assert_eq!(audit["audit"]["revisions"], 6);
    assert_eq!(
        audit["audit"]["operations"],
        json!([id(10), id(20), id(30), id(40), id(50), id(60)])
    );
    let (status, _) = ok(call(directory, run, json!({"kind":"status"}), &[]));
    assert_eq!(status["candidates"], json!([]));
    check_refund_recovery(directory, run, save, reopen);
    let (after, _) = ok(call(
        directory,
        run,
        json!({"kind":"inspect","unlock":"password"}),
        password,
    ));
    assert_eq!(after["audit"]["revisions"], 10);
    assert_eq!(
        after["audit"]["operations"],
        json!([
            id(10),
            id(20),
            id(30),
            id(40),
            id(50),
            id(60),
            id(70),
            id(80),
            id(90),
            id(100)
        ])
    );
    assert_eq!(
        after["audit"]["snapshot"]["selectedRevisionIds"][id(72)],
        id(101)
    );
    assert_eq!(
        after["audit"]["snapshot"]["selectedRevisionIds"][id(31)],
        id(61)
    );
}

fn check_refund_recovery(
    directory: &Path,
    run: &str,
    save: impl Fn(Value, Option<&'static str>) -> Child,
    reopen: impl Fn() -> Value,
) {
    let id = |n: usize| format!("{n:032x}");
    let identity = |n| json!({"operationId":id(n),"revisionId":id(n+1),"eventId":id(72)});
    let original = reopen()["book"]["recentEntries"].clone();
    let refund = json!({"kind":"entry","direction":"refund","amountYuan":"30","businessDate":"2026-02-03",
        "accountId":id(1),"categoryId":id(3),"identity":identity(70)});
    let mut book = ok(finish(save(refund, None))).0["book"].clone();
    assert_eq!(book["balancesMinor"][id(1)], "300500");
    for (n, kind, prior) in [
        (80, "reviseEntry", 71),
        (90, "deleteEntry", 81),
        (100, "restoreEntry", 91),
    ] {
        let mut command =
            json!({"kind":kind,"identity":identity(n),"previousRevisionId":id(prior)});
        if kind == "reviseEntry" {
            command["amountYuan"] = "15.00".into();
            command["businessDate"] = "2026-01-31".into();
        } else if kind == "restoreEntry" {
            command["sequence"] = book["sequence"].clone();
        }
        kill_at(
            directory,
            run,
            save(command.clone(), Some("localSavePrepared")),
            "localSavePrepared",
        );
        let pending = reopen();
        assert_eq!(pending["lastSaveCommitted"], false);
        assert_eq!(pending["book"], book);
        kill_at(
            directory,
            run,
            save(command.clone(), Some("localSaveCommitted")),
            "localSaveCommitted",
        );
        let committed = reopen();
        assert_eq!(committed["lastSaveCommitted"], true);
        book = committed["book"].clone();
        let deleted = kind == "deleteEntry";
        assert_eq!(
            book["balancesMinor"][id(1)],
            if deleted { "297500" } else { "299000" }
        );
        assert_eq!(book.get("deletedEntries").is_some(), deleted);
        let page = if deleted {
            &book["deletedEntries"]
        } else {
            &book
        };
        let rows = page["recentEntries"].as_array().unwrap();
        assert_eq!(rows.len(), if deleted { 1 } else { 3 });
        let row = rows.iter().find(|row| row["id"] == id(72)).unwrap();
        assert_eq!(row["kind"], "refund");
        assert_eq!(row["revisionId"], id(n + 1));
        assert_eq!(row["amountMinor"], "1500");
        assert_eq!(row["businessDate"], "2026-01-31");
        let other: Vec<_> = book["recentEntries"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["id"] != id(72))
            .collect();
        assert_eq!(json!(other), original);
        assert_eq!(ok(finish(save(command, None))).0["book"], book);
    }
}

#[test]
fn local_adjustment_opening_and_local_reference_survive_process_death_and_archive() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let run = "00000000000000000000000000000005";
    let local = b"synthetic local adjustment";
    let archive = b"synthetic archive adjustment";
    let (_, recovery) = ok(call(root, run, json!({"kind":"newRecovery"}), &[]));
    let create = Zeroizing::new([local.as_slice(), &recovery].concat());
    let (created, _) = ok(call(root, run, json!({"kind":"create"}), &create));
    ok(call(root, run, json!({"kind":"confirm"}), &recovery));
    let identity = json!([created["vault"], created["device"]]);
    let request = |action: Value, pause: Option<&str>, secret: &[u8]| {
        spawn_request(
            Path::new(env!("CARGO_BIN_EXE_m0-bootstrap-worker")),
            json!({"abi":1,"directory":root,"run":run,"action":action,
                "expected_identity":identity,"pause_at":pause,"include_ledger":true}),
            secret,
        )
    };
    let reopen = || {
        ok(finish(request(
            json!({"kind":"inspect","unlock":"password"}),
            None,
            local,
        )))
        .0
    };
    let save = |command: &Value, pause| {
        request(
            json!({"kind":"saveLocal","unlock":"password","command":command}),
            pause,
            local,
        )
    };
    let id = |n: u32| format!("{n:032x}");
    let ids = |n| json!({"operationId":id(n),"eventId":id(n+1),"revisionId":id(n+2)});
    ok(finish(save(
        &json!({"kind":"account","id":id(1),"accountKind":"cash","name":"现金",
        "amountYuan":"100.00","businessDate":"2026-01-01","identity":ids(10)}),
        None,
    )));
    ok(finish(save(
        &json!({"kind":"category","id":id(2),"categoryKind":"expense","name":"餐饮"}),
        None,
    )));
    let combined = Zeroizing::new([local.as_slice(), archive.as_slice()].concat());
    let backup = |stage: &str| {
        let path = root.join(stage);
        std::fs::create_dir(&path).unwrap();
        ok(finish(request(
            json!({"kind":"prepareArchive","unlock":"password",
            "stage":stage,"archive_bytes":archive.len()}),
            None,
            &combined,
        )));
        path.join("sealed")
    };
    let stage = "archive-before";
    let sealed = backup(stage);
    std::fs::copy(sealed, root.join(stage).join("source.rla")).unwrap();
    ok(finish(request(
        json!({"kind":"upgradeCsvStorage","unlock":"password",
        "stage":stage,"archive_bytes":archive.len()}),
        None,
        &combined,
    )));
    let before = reopen();
    let receipt = root.join(format!("m0c-{run}/save-attempt.json"));
    let previous = std::fs::read(&receipt).unwrap();
    let preview = json!({"kind":"previewAdjustment","unlock":"password","input":{
        "sequence":before["book"]["sequence"],"accountId":id(1),
        "targetYuan":"130","reason":"合成对账差额","businessDate":"2026-01-12"}});
    let report = ok(finish(request(preview.clone(), None, local))).0;
    assert_eq!(report["adjustment"]["deltaMinor"], "3000");
    assert_eq!(std::fs::read(&receipt).unwrap(), previous);
    let command = json!({"kind":"adjustment","identity":ids(20),"preview":report["adjustment"]});
    kill_at(
        root,
        run,
        save(&command, Some("localSavePrepared")),
        "localSavePrepared",
    );
    let pending = reopen();
    assert_eq!(pending["lastSaveCommitted"], false);
    assert_eq!(pending["book"], before["book"]);
    kill_at(
        root,
        run,
        save(&command, Some("localSaveCommitted")),
        "localSaveCommitted",
    );
    let after = reopen();
    assert_eq!(after["lastSaveCommitted"], true);
    assert_eq!(after["book"]["balancesMinor"][id(1)], "13000");
    assert_eq!(after["book"]["adjustments"][id(1)], report["adjustment"]);
    assert_eq!(
        finish(request(preview, None, local)).0["error"]["code"],
        "stale_observation"
    );
    ok(finish(save(
        &json!({"kind":"entry","identity":ids(30),"accountId":id(1),
        "categoryId":id(2),"direction":"expense","amountYuan":"10.00","businessDate":"2026-01-11"}),
        None,
    )));
    let replay = ok(finish(save(&command, None))).0;
    assert_eq!(replay["book"]["balancesMinor"][id(1)], "12000");
    assert_eq!(replay["book"]["sequence"], 3);

    // 已保存的对账为固定差额。期初从 100 改成 120 后仍加 30、扣 10。
    let original_receipt = std::fs::read(&receipt).unwrap();
    let opening = ok(finish(request(
        json!({"kind":"previewOpening","unlock":"password","input":{
        "sequence":3,"accountId":id(1),"amountYuan":"120"}}),
        None,
        local,
    )))
    .0;
    assert_eq!(opening["opening"]["resultingBalanceMinor"], "14000");
    assert_eq!(std::fs::read(&receipt).unwrap(), original_receipt);
    let revise = json!({"kind":"reviseOpening","identity":{"eventId":id(11),
        "operationId":id(40),"revisionId":id(42)},"preview":opening["opening"]});
    kill_at(
        root,
        run,
        save(&revise, Some("localSavePrepared")),
        "localSavePrepared",
    );
    let pending = reopen();
    assert_eq!(pending["lastSaveCommitted"], false);
    assert_eq!(pending["book"], replay["book"]);
    kill_at(
        root,
        run,
        save(&revise, Some("localSaveCommitted")),
        "localSaveCommitted",
    );
    let edited = reopen();
    assert_eq!(edited["lastSaveCommitted"], true);
    assert_eq!(edited["book"]["sequence"], 4);
    assert_eq!(edited["book"]["balancesMinor"][id(1)], "14000");
    assert_eq!(edited["book"]["adjustments"], after["book"]["adjustments"]);
    assert_eq!(
        edited["book"]["recentEntries"],
        replay["book"]["recentEntries"]
    );
    assert_eq!(ok(finish(save(&revise, None))).0["book"], edited["book"]);
    let bytes = std::fs::read(backup("archive-afteradjust")).unwrap();
    let facts = super::csv_upgrade::archived_facts(&bytes, archive);
    let intents = facts["intentHistory"].as_array().unwrap();
    assert_eq!(intents.len(), 4);
    let edit = intents.iter().find(|v| v["operationId"] == id(40)).unwrap();
    assert_eq!(edit["eventId"], id(11));
    assert_eq!(edit["previousRevisionId"], id(12));
    assert_eq!(edit["revisionId"], id(42));
    assert_eq!(edit["expectedSequence"], 3);
    assert_eq!(edit["observedBalanceMinor"], "12000");
    assert_eq!(edit["event"]["amountMinor"], "12000");
    let intent = intents.iter().find(|v| v["operationId"] == id(20)).unwrap();
    assert_eq!(intent["expectedSequence"], 1);
    assert_eq!(intent["observedBalanceMinor"], "10000");
    assert_eq!(intent["targetBalanceMinor"], "13000");
    assert_eq!(intent["event"]["amountMinor"], "3000");
    assert_eq!(intent["event"]["note"], "合成对账差额");

    // 引用变更没有新交易。每次都用同一份账簿，避免用“对象存在”误判成功。
    let mut view = edited["book"].clone();
    for (target, collection, change) in [
        ("account", "accounts", json!({"action":"archive"})),
        (
            "category",
            "categories",
            json!({"action":"rename","name":"合成新分类"}),
        ),
        ("account", "accounts", json!({"action":"reactivate"})),
    ] {
        let command = json!({"kind":"changeReference","target":target,"sequence":view["sequence"],
            "original":view[collection][0],"change":change});
        kill_at(
            root,
            run,
            save(&command, Some("localSavePrepared")),
            "localSavePrepared",
        );
        let rolled_back = reopen();
        assert_eq!(rolled_back["lastSaveCommitted"], false);
        assert_eq!(rolled_back["book"], view);
        kill_at(
            root,
            run,
            save(&command, Some("localSaveCommitted")),
            "localSaveCommitted",
        );
        let committed = reopen();
        assert_eq!(committed["lastSaveCommitted"], true);
        assert_eq!(
            committed["book"]["sequence"],
            view["sequence"].as_i64().unwrap() + 1
        );
        assert_eq!(committed["book"]["balancesMinor"], view["balancesMinor"]);
        assert_eq!(committed["book"]["recentEntries"], view["recentEntries"]);
        assert_eq!(committed["book"]["adjustments"], view["adjustments"]);
        view = committed["book"].clone();
        if target == "category" {
            assert_eq!(view[collection][0]["name"], change["name"]);
            let bytes = std::fs::read(backup("archive-references")).unwrap();
            let archived = super::csv_upgrade::archived_facts(&bytes, archive);
            assert_eq!(archived["accounts"][0]["archived"], true);
            assert_eq!(archived["categories"][0]["name"], change["name"]);
            for field in ["revisions", "selected", "intentHistory"] {
                assert_eq!(archived[field], facts[field]);
            }
        } else {
            assert_eq!(
                view[collection][0]["archived"],
                change["action"] == "archive"
            );
        }
        let previous = std::fs::read(&receipt).unwrap();
        assert_eq!(
            finish(save(&command, None)).0["error"]["code"],
            "stale_reference"
        );
        assert_eq!(std::fs::read(&receipt).unwrap(), previous);
    }
}
