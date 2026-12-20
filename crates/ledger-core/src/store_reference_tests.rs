use super::*;
use crate::store::DbKey;
use serde_json::{Value, json};

fn book(store: &Store) -> Value {
    serde_json::to_value(store.local_book().unwrap()).unwrap()
}

fn command(view: &Value, target: &str, change: Value) -> Value {
    json!({"kind":"changeReference", "sequence":view["sequence"], "target":target,
        "original":view[if target == "account" {"accounts"} else {"categories"}][0], "change":change})
}

fn save(store: &mut Store, input: &Value) -> Result<Value> {
    let cmd = serde_json::from_value(input.clone()).unwrap();
    let result = store.save_local(cmd, |_| Ok(()))?;
    Ok(serde_json::to_value(result).unwrap())
}

#[test]
fn local_reference_a06_preserves_ids_history_and_month_even_when_archived() {
    let dir = tempfile::tempdir().unwrap();
    for version in 1..=3 {
        let key = DbKey::random().unwrap();
        let path = dir.path().join(format!("a06-{version}.db"));
        let mut store = match version {
            1 => Store::create(&path, &key),
            2 => Store::create_csv_experiment(&path, &key),
            _ => Store::create_csv_undo_experiment(&path, &key),
        }
        .unwrap();
        let aliases =
            crate::probe::populate_snapshot_fixture(&mut store, "A06", "expense").unwrap();
        let alias = |name| aliases.iter().find(|(_, v)| v.as_str() == name).unwrap().0;
        let cash = alias("cash");
        let dining = alias("dining");
        let before = book(&store);
        let original = store.snapshot(&["2026-01".into()]).unwrap();
        let expense = json!({"kind":"entry","direction":"expense","accountId":cash,"categoryId":dining,
            "amountYuan":"1","businessDate":"2026-01-07","identity":{"eventId":crate::random_id().unwrap(),
            "revisionId":crate::random_id().unwrap(),"operationId":crate::random_id().unwrap()}});
        let mut view = before.clone();
        for (i, (target, change)) in [
            ("account", json!({"action":"archive"})),
            ("category", json!({"action":"archive"})),
            (
                "account",
                json!({"action":"rename","name":" 合成现金账户 "}),
            ),
            ("category", json!({"action":"rename","name":"合成餐饮分类"})),
        ]
        .into_iter()
        .enumerate()
        {
            let cmd = command(&view, target, change);
            view = save(&mut store, &cmd).unwrap();
            assert_eq!(view["sequence"], 3 + i);
            assert_eq!(view["balancesMinor"][cash], "9000");
            assert_eq!(view["openings"], before["openings"]);
            assert_eq!(view["recentEntries"], before["recentEntries"]);
            assert_eq!(view["accounts"][0]["id"], cash.as_str());
            assert_eq!(view["categories"][0]["id"], dining.as_str());
            assert_eq!(store.outbox_count().unwrap(), 2);
            let digest = store.content_digest().unwrap();
            assert_eq!(save(&mut store, &cmd).unwrap_err().code, "stale_reference");
            assert_eq!(
                save(&mut store, &expense).unwrap_err().code,
                "archived_reference"
            );
            assert_eq!(store.content_digest().unwrap(), digest);
        }
        drop(store);
        let mut store = Store::open(&path, &key).unwrap();
        assert_eq!(book(&store), view);
        let after = store.snapshot(&["2026-01".into()]).unwrap();
        assert_eq!(original.projection, after.projection);
        assert_eq!(original.selected_revision_ids, after.selected_revision_ids);
        assert!(after.archived_account_ids.contains(cash));
        assert!(after.archived_category_ids.contains(dining));
        assert_eq!(view["accounts"][0]["name"], "合成现金账户");
        assert_eq!(view["categories"][0]["name"], "合成餐饮分类");
        let month = store.month_summary("2026-01".into(), 6).unwrap();
        assert_eq!(month.category_names[dining], "合成餐饮分类");
        assert_eq!(month.report.expense_categories_minor[dining], "1000");
        assert_eq!(month.report.surplus_minor, "-1000");
        let refs = store.csv_references().unwrap();
        assert!(refs.accounts.is_empty() && refs.categories.is_empty());
        let activate = |s: &mut Store, target| {
            let cmd = command(&book(s), target, json!({"action":"reactivate"}));
            save(s, &cmd).unwrap()
        };
        activate(&mut store, "account");
        assert_eq!(
            save(&mut store, &expense).unwrap_err().code,
            "archived_reference"
        );
        activate(&mut store, "category");
        assert_eq!(
            save(&mut store, &expense).unwrap()["balancesMinor"][cash],
            "8900"
        );
    }
}

#[test]
fn local_reference_rejects_stale_malformed_and_unchanged_intents() {
    let dir = tempfile::tempdir().unwrap();
    let key = DbKey::random().unwrap();
    let path = dir.path().join("references.db");
    let mut store = Store::create(&path, &key).unwrap();
    crate::probe::populate_snapshot_fixture(&mut store, "A06", "expense").unwrap();
    let view = book(&store);
    let before = store.content_digest().unwrap();
    let rename = |name: &str| command(&view, "account", json!({"action":"rename","name":name}));
    for name in [" ", "bad\0name", "bad\nname", &"账".repeat(86)] {
        assert_eq!(
            save(&mut store, &rename(name)).unwrap_err().code,
            "invalid_name"
        );
    }
    let unchanged = rename(view["accounts"][0]["name"].as_str().unwrap());
    assert_eq!(
        save(&mut store, &unchanged).unwrap_err().code,
        "reference_unchanged"
    );
    let active = command(&view, "account", json!({"action":"reactivate"}));
    assert_eq!(
        save(&mut store, &active).unwrap_err().code,
        "reference_unchanged"
    );
    for (field, value) in [
        ("name", json!("不同名称")),
        ("kind", json!("bank")),
        ("archived", json!(true)),
        ("id", view["categories"][0]["id"].clone()),
    ] {
        let mut forged = rename("新名称");
        forged["original"][field] = value;
        assert_eq!(
            save(&mut store, &forged).unwrap_err().code,
            "stale_reference"
        );
    }
    let mut wrong = rename("新名称");
    wrong["target"] = "category".into();
    assert_eq!(
        save(&mut store, &wrong).unwrap_err().code,
        "stale_reference"
    );
    for change in [
        json!({"action":"archive","name":"忽略"}),
        json!({"action":"delete"}),
        json!({"action":"rename","name":"新名称","kind":"bank"}),
    ] {
        assert!(
            serde_json::from_value::<LedgerCommand>(command(&view, "account", change)).is_err()
        );
    }
    assert_eq!(store.content_digest().unwrap(), before);
    let mut writer = Store::open(&path, &key).unwrap();
    writer
        .archive(&[], &[view["categories"][0]["id"].as_str().unwrap().into()])
        .unwrap();
    let changed = store.content_digest().unwrap();
    assert_eq!(
        save(&mut store, &rename("新名称")).unwrap_err().code,
        "stale_reference"
    );
    assert_eq!(store.content_digest().unwrap(), changed);
}

#[test]
fn local_reference_receipt_checks_exact_state_and_legacy_types() {
    let dir = tempfile::tempdir().unwrap();
    let key = DbKey::random().unwrap();
    let mut store = Store::create(&dir.path().join("receipt.db"), &key).unwrap();
    crate::probe::populate_snapshot_fixture(&mut store, "A06", "expense").unwrap();
    let view = book(&store);
    let id = view["categories"][0]["id"].as_str().unwrap();
    let mut legacy = [0_u8; 32];
    legacy.copy_from_slice(id.as_bytes());
    legacy[0] |= 0x80;
    assert!(store.local_save_committed(legacy).unwrap());
    let operation = store.validation_audit().unwrap().operations[0].clone();
    let mut old_operation = [0_u8; 32];
    old_operation.copy_from_slice(operation.as_bytes());
    assert!(store.local_save_committed(old_operation).unwrap());
    let intent = command(&view, "category", json!({"action":"rename","name":"同名"}));
    let mut receipt = [0; 32];
    store
        .add_category(&crate::random_id().unwrap(), "expense", "同名")
        .unwrap();
    let attempt = |receipt: &mut [u8; 32], s: &mut Store, fail: bool| {
        s.save_local(serde_json::from_value(intent.clone()).unwrap(), |a| {
            *receipt = a.encode();
            if fail {
                return Err(CoreError::new("interrupted", "中断"));
            }
            Ok(())
        })
    };
    assert_eq!(
        attempt(&mut receipt, &mut store, true).err().unwrap().code,
        "interrupted"
    );
    assert!(!store.local_save_committed(receipt).unwrap());
    let mut committed = [0; 32];
    attempt(&mut committed, &mut store, false).unwrap();
    assert_eq!(committed, receipt);
    assert!(store.local_save_committed(receipt).unwrap());
    receipt[1] ^= 1;
    assert!(!store.local_save_committed(receipt).unwrap());
    assert!(store.local_save_committed(legacy).unwrap());
}
