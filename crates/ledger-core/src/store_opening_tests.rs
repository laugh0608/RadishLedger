use super::*;
use crate::store::DbKey;
use serde_json::{Value, json};

fn preview(store: &Store, account: &str, amount: &str) -> Result<Value> {
    let input = serde_json::from_value(json!({"accountId":account,"amountYuan":amount,
        "sequence":store.sequence()?}))
    .unwrap();
    Ok(serde_json::to_value(store.preview_opening(input)?).unwrap())
}

fn revise(value: &Value) -> Value {
    json!({"kind":"reviseOpening","identity":{"operationId":crate::random_id().unwrap(),
        "revisionId":crate::random_id().unwrap(),"eventId":value["original"]["eventId"]},"preview":value})
}

fn save(store: &mut Store, command: &Value) -> Result<Value> {
    let command = serde_json::from_value(command.clone()).unwrap();
    Ok(serde_json::to_value(store.save_local(command, |_| Ok(()))?).unwrap())
}

#[test]
fn local_opening_a10_revises_only_the_original_and_replays_after_later_edits() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a10.db");
    let key = DbKey::random().unwrap();
    let mut store = Store::create(&path, &key).unwrap();
    let aliases = crate::probe::populate_snapshot_fixture(&mut store, "A10", "expense").unwrap();
    let alias = |name| aliases.iter().find(|(_, v)| v.as_str() == name).unwrap().0;
    let account = alias("cash");
    let before = store.snapshot(&["2026-01".into()]).unwrap();
    let digest = store.content_digest().unwrap();
    let planned = preview(&store, account, "120.00").unwrap();
    assert_eq!(
        planned,
        json!({"accountId":account,"sequence":2,"original":{"eventId":alias("open-cash"),
        "revisionId":alias("open-cash-v1"),"amountMinor":"10000","businessDate":"2026-01-01"},
        "observedBalanceMinor":"9000","amountMinor":"12000","resultingBalanceMinor":"11000"})
    );
    assert_eq!(
        preview(&store, account, "1.001").unwrap_err().code,
        "excess_precision"
    );
    assert_eq!(
        preview(&store, account, "-92233720368547758.08")
            .unwrap_err()
            .code,
        "projection_overflow"
    );
    let no_change = revise(&preview(&store, account, "100").unwrap());
    assert_eq!(
        save(&mut store, &no_change).unwrap_err().code,
        "no_opening_change"
    );
    for pointer in [
        "/original/amountMinor",
        "/original/businessDate",
        "/original/eventId",
        "/accountId",
        "/observedBalanceMinor",
        "/resultingBalanceMinor",
        "/amountMinor",
    ] {
        let mut forged = planned.clone();
        *forged.pointer_mut(pointer).unwrap() = "1".into();
        let mut command = revise(&planned);
        command["preview"] = forged;
        assert_eq!(
            save(&mut store, &command).unwrap_err().code,
            "invalid_opening"
        );
    }
    let mut forged = planned.clone();
    forged["original"]["eventId"] = json!(alias("expense"));
    forged["original"]["revisionId"] = json!(alias("expense-v1"));
    assert_eq!(
        save(&mut store, &revise(&forged)).unwrap_err().code,
        "invalid_opening"
    );
    assert_eq!(store.content_digest().unwrap(), digest);
    let command = revise(&planned);
    let saved = save(&mut store, &command).unwrap();
    assert_eq!(
        saved["openings"][account]["eventId"],
        alias("open-cash").as_str()
    );
    assert_eq!(
        saved["openings"][account]["revisionId"],
        command["identity"]["revisionId"]
    );
    assert_eq!(saved["openings"][account]["businessDate"], "2026-01-01");
    assert_eq!(saved["recentEntries"].as_array().unwrap().len(), 1);
    assert_eq!(saved["balancesMinor"][account], "11000");
    drop(store);
    let mut store = Store::open(&path, &key).unwrap();
    let after = store.snapshot(&["2026-01".into()]).unwrap();
    assert_eq!(after.active_event_ids, before.active_event_ids);
    assert_eq!(
        after.selected_revision_ids[alias("expense")],
        *alias("expense-v1")
    );
    assert_eq!(after.projection.net_assets_minor, "11000");
    assert_eq!(
        after.projection.monthly_reports,
        before.projection.monthly_reports
    );
    let month = &after.projection.monthly_reports["2026-01"];
    assert_eq!(month.income_minor, "0");
    assert_eq!(month.net_expense_minor, "1000");
    assert_eq!(month.expense_categories_minor[alias("dining")], "1000");
    assert_eq!(month.surplus_minor, "-1000");
    assert_eq!(
        store
            .revision_event(alias("open-cash-v1"))
            .unwrap()
            .unwrap()
            .amount_minor,
        "10000"
    );
    assert_eq!(
        save(&mut store, &revise(&planned)).unwrap_err().code,
        "stale_observation"
    );
    let mut stale = planned.clone();
    stale["sequence"] = 3.into();
    assert_eq!(
        save(&mut store, &revise(&stale)).unwrap_err().code,
        "invalid_opening"
    );
    for (amount, expected) in [("0", "-1000"), ("-0.01", "-1001")] {
        let next = revise(&preview(&store, account, amount).unwrap());
        assert_eq!(
            save(&mut store, &next).unwrap()["balancesMinor"][account],
            expected
        );
    }
    let digest = store.content_digest().unwrap();
    assert_eq!(
        save(&mut store, &command).unwrap()["balancesMinor"][account],
        "-1001"
    );
    let mut changed = command.clone();
    changed["preview"]["amountMinor"] = "12100".into();
    changed["preview"]["resultingBalanceMinor"] = "11100".into();
    assert_eq!(
        save(&mut store, &changed).unwrap_err().code,
        "operation_reused"
    );
    assert_eq!(store.content_digest().unwrap(), digest);
}

#[test]
fn local_opening_blocks_ambiguous_archived_and_conflicted_accounts() {
    let dir = tempfile::tempdir().unwrap();
    for scenario in ["duplicate", "archive", "conflict"] {
        let mut store = Store::create_csv_undo_experiment(
            &dir.path().join(scenario),
            &DbKey::random().unwrap(),
        )
        .unwrap();
        let aliases =
            crate::probe::populate_snapshot_fixture(&mut store, "A10", "expense").unwrap();
        let alias = |name| aliases.iter().find(|(_, v)| v.as_str() == name).unwrap().0;
        let cash = alias("cash");
        let mut command = revise(&preview(&store, cash, "120").unwrap());
        let code = match scenario {
            "duplicate" => {
                let other = crate::random_id().unwrap();
                store.add_account(&other, "bank", "无期初账户").unwrap();
                assert_eq!(
                    preview(&store, &other, "1").unwrap_err().code,
                    "opening_unavailable"
                );
                let original = store.revision_event(alias("open-cash-v1")).unwrap();
                let identity = WriteIdentity {
                    operation_id: crate::random_id().unwrap(),
                    event_id: crate::random_id().unwrap(),
                    revision_id: crate::random_id().unwrap(),
                };
                store.commit(&identity.write(original, None)).unwrap();
                let book = store.local_book().unwrap();
                assert!(!book.openings.contains_key(cash));
                assert_eq!(book.balances_minor[cash], "19000");
                "opening_unavailable"
            }
            "archive" => {
                store.archive(std::slice::from_ref(cash), &[]).unwrap();
                "archived_reference"
            }
            _ => {
                let prior = alias("expense-v1");
                let mut event = store.revision_event(prior).unwrap().unwrap();
                let branch = WriteIdentity {
                    operation_id: crate::random_id().unwrap(),
                    event_id: alias("expense").clone(),
                    revision_id: crate::random_id().unwrap(),
                };
                event.amount_minor = "1010".into();
                store
                    .commit(&branch.write(Some(event.clone()), Some(prior.clone())))
                    .unwrap();
                event.amount_minor = "1050".into();
                store
                    .receive_candidate(
                        alias("expense"),
                        &crate::random_id().unwrap(),
                        prior,
                        &event,
                    )
                    .unwrap();
                "adjustment_conflict"
            }
        };
        let before = store.content_digest().unwrap();
        assert_eq!(preview(&store, cash, "120").unwrap_err().code, code);
        command["preview"]["sequence"] = store.sequence().unwrap().into();
        assert_eq!(save(&mut store, &command).unwrap_err().code, code);
        assert_eq!(store.content_digest().unwrap(), before);
    }
}
