use super::*;

#[test]
fn local_transfer_process_interruption_never_leaves_one_side_or_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let run = "00000000000000000000000000000004";
    let local = b"synthetic transfer test";
    let (_, recovery) = ok(call(root, run, json!({"kind":"newRecovery"}), &[]));
    let input = Zeroizing::new([local.as_slice(), &recovery].concat());
    let (created, _) = ok(call(root, run, json!({"kind":"create"}), &input));
    ok(call(root, run, json!({"kind":"confirm"}), &recovery));
    let process = |action: Value, pause: Option<&str>| {
        spawn_request(
            Path::new(env!("CARGO_BIN_EXE_m0-bootstrap-worker")),
            json!({"abi":1,"directory":root,"run":run,"action":action,"pause_at":pause,
                   "expected_identity":[created["vault"],created["device"]],"include_ledger":true}),
            local,
        )
    };
    let reopen = || {
        ok(finish(process(
            json!({"kind":"inspect","unlock":"password"}),
            None,
        )))
        .0
    };
    let save = |command: &Value, pause| {
        process(
            json!({"kind":"saveLocal","unlock":"password","command":command}),
            pause,
        )
    };
    let id = |n: usize| format!("{n:032x}");
    let ids =
        |n: usize, event| json!({"operationId":id(n),"revisionId":id(n+1),"eventId":id(event)});
    for (n, kind, amount) in [(1, "bank", "100"), (2, "cash", "0")] {
        ok(finish(save(
            &json!({"kind":"account","id":id(n),"accountKind":kind,"name":kind,
            "businessDate":"2026-01-01","amountYuan":amount,"identity":ids(n*10,n*10+2)}),
            None,
        )));
    }
    let mut current = reopen();
    let mut previous = None;
    for (n, action, amount, bank, cash) in [
        (30, "record", "20", "8000", "2000"),
        (40, "revise", "30", "7000", "3000"),
        (50, "delete", "", "10000", "0"),
        (60, "restore", "", "7000", "3000"),
    ] {
        let mut change = json!({"action":action});
        if let Some(prior) = previous {
            change["previousRevisionId"] = json!(id(prior));
        }
        if !amount.is_empty() {
            change["amountYuan"] = json!(amount);
            change["businessDate"] = json!("2026-01-05");
            change["fromAccountId"] = json!(id(1));
            change["toAccountId"] = json!(id(2));
        }
        let command = json!({"kind":"transfer","sequence":current["book"]["sequence"],"identity":ids(n,32),"change":change});
        kill_at(
            root,
            run,
            save(&command, Some("localSavePrepared")),
            "localSavePrepared",
        );
        let rolled_back = reopen();
        assert_eq!(rolled_back["lastSaveCommitted"], false);
        assert_eq!(rolled_back["book"], current["book"]);
        kill_at(
            root,
            run,
            save(&command, Some("localSaveCommitted")),
            "localSaveCommitted",
        );
        current = reopen();
        assert_eq!(current["lastSaveCommitted"], true);
        let book = &current["book"];
        assert_eq!(book["balancesMinor"], json!({id(1):bank,id(2):cash}));
        let deleted = action == "delete";
        assert_eq!(
            book["recentEntries"].as_array().unwrap().len(),
            usize::from(!deleted)
        );
        assert_eq!(book.get("deletedTransfers").is_some(), deleted);
        let page = if deleted {
            &book["deletedTransfers"]
        } else {
            book
        };
        assert_eq!(page["recentEntries"][0]["revisionId"], id(n + 1));
        assert_eq!(page["recentEntries"][0]["id"], id(32));
        assert_eq!(ok(finish(save(&command, None))).0["book"], *book);
        previous = Some(n + 1);
    }
    let audit = ok(call(
        root,
        run,
        json!({"kind":"inspect","unlock":"password"}),
        local,
    ))
    .0;
    assert_eq!(audit["audit"]["revisions"], 6);
    assert_eq!(
        audit["audit"]["operations"],
        json!([id(10), id(20), id(30), id(40), id(50), id(60)])
    );
}
