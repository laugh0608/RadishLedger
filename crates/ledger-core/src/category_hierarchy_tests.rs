use super::*;
use crate::logical_snapshot::{Limits, MAX_BYTES, MAX_ROWS};
use crate::store::DbKey;
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

fn id(number: u32) -> String {
    format!("{number:032x}")
}

fn schema4() -> (tempfile::TempDir, DbKey, Store) {
    let directory = tempfile::tempdir().unwrap();
    let key = DbKey::random().unwrap();
    let mut store = Store::create(&directory.path().join("hierarchy.db"), &key).unwrap();
    store.upgrade_category_schema().unwrap();
    assert_eq!(store.schema_version().unwrap(), 4);
    (directory, key, store)
}

fn entry(store: &mut Store, account: &str, category: &str, amount: &str, event: u32, date: &str) {
    store
        .save_local(
            LedgerCommand::Entry {
                direction: Direction::Expense,
                amount_yuan: amount.into(),
                business_date: date.into(),
                account_id: account.into(),
                category_id: category.into(),
                identity: WriteIdentity {
                    event_id: id(event),
                    revision_id: id(event + 1000),
                    operation_id: id(event + 2000),
                },
            },
            |_| Ok(()),
        )
        .unwrap();
}

fn reference_command(view: &Value, target: &str, change: Value) -> LedgerCommand {
    let id = view[if target == "account" {
        "accounts"
    } else {
        "categories"
    }][0]["id"]
        .clone();
    reference_command_for(view, target, id.as_str().unwrap(), change)
}

fn reference_command_for(view: &Value, target: &str, id: &str, change: Value) -> LedgerCommand {
    let rows = &view[if target == "account" {
        "accounts"
    } else {
        "categories"
    }];
    let original = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap();
    serde_json::from_value(json!({
        "kind": "changeReference",
        "target": target,
        "sequence": view["sequence"],
        "original": original,
        "change": change,
    }))
    .unwrap()
}

#[test]
fn h01_parent_and_child_are_directly_usable_with_explicit_subtree_total() {
    let (_directory, _key, mut store) = schema4();
    let account = id(1);
    let parent = id(2);
    let child = id(3);
    store.add_account(&account, "cash", "合成现金").unwrap();
    store.add_category(&parent, "expense", "餐饮").unwrap();
    store
        .add_category_with_parent(&child, "expense", "午餐", Some(&parent))
        .unwrap();
    entry(&mut store, &account, &parent, "1", 10, "2026-01-03");
    entry(&mut store, &account, &child, "2", 11, "2026-01-04");
    let summary = store
        .month_summary("2026-01".into(), store.sequence().unwrap())
        .unwrap();
    assert_eq!(summary.report.expense_categories_minor[&parent], "100");
    assert_eq!(summary.report.expense_categories_minor[&child], "200");
    let subtree = [&parent, &child]
        .into_iter()
        .map(|category| {
            summary.report.expense_categories_minor[category]
                .parse::<i64>()
                .unwrap()
        })
        .sum::<i64>();
    assert_eq!(subtree, 300);
    let categories =
        serde_json::to_value(store.local_book().unwrap()).unwrap()["categories"].clone();
    let parent_row = categories
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == parent)
        .unwrap();
    let child_row = categories
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == child)
        .unwrap();
    assert_eq!(parent_row.get("parentId"), None);
    assert_eq!(child_row["parentId"], parent);
}

#[test]
fn h02_invalid_parent_relations_leave_sequence_and_outbox_unchanged() {
    let (_directory, _key, mut store) = schema4();
    let parent = id(1);
    let child = id(2);
    let income = id(3);
    store.add_category(&parent, "expense", "父").unwrap();
    store
        .add_category_with_parent(&child, "expense", "子", Some(&parent))
        .unwrap();
    store.add_category(&income, "income", "收入").unwrap();
    let before = (store.sequence().unwrap(), store.outbox_count().unwrap());
    let cases = [
        (id(10), "expense", Some(id(10)), "category_cycle"),
        (id(11), "expense", Some(id(99)), "missing_category_parent"),
        (
            id(12),
            "income",
            Some(parent.clone()),
            "category_type_mismatch",
        ),
        (id(13), "expense", Some(child.clone()), "category_depth"),
    ];
    for (id_value, kind, parent_id, expected) in cases {
        assert_eq!(
            store
                .add_category_with_parent(&id_value, kind, "坏关系", parent_id.as_deref())
                .unwrap_err()
                .code,
            expected
        );
        assert_eq!(
            (store.sequence().unwrap(), store.outbox_count().unwrap()),
            before
        );
    }
}

#[test]
fn h03_parent_archive_requires_children_first_and_reactivation_is_ordered() {
    let (_directory, _key, mut store) = schema4();
    let parent = id(1);
    let child = id(2);
    store.add_category(&parent, "expense", "父").unwrap();
    store
        .add_category_with_parent(&child, "expense", "子", Some(&parent))
        .unwrap();
    let view = serde_json::to_value(store.local_book().unwrap()).unwrap();
    let parent_command =
        reference_command_for(&view, "category", &parent, json!({"action":"archive"}));
    let before = store.sequence().unwrap();
    assert_eq!(
        store
            .save_local(parent_command, |_| Ok(()))
            .err()
            .unwrap()
            .code,
        "active_children"
    );
    assert_eq!(store.sequence().unwrap(), before);
    let child_view = serde_json::to_value(store.local_book().unwrap()).unwrap();
    store
        .save_local(
            reference_command_for(&child_view, "category", &child, json!({"action":"archive"})),
            |_| Ok(()),
        )
        .unwrap();
    let parent_view = serde_json::to_value(store.local_book().unwrap()).unwrap();
    store
        .save_local(
            reference_command_for(
                &parent_view,
                "category",
                &parent,
                json!({"action":"archive"}),
            ),
            |_| Ok(()),
        )
        .unwrap();
    let archived_parent = serde_json::to_value(store.local_book().unwrap()).unwrap();
    assert!(
        archived_parent["categories"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["archived"] == true)
    );
    let parent_reactivated = reference_command_for(
        &archived_parent,
        "category",
        &parent,
        json!({"action":"reactivate"}),
    );
    store.save_local(parent_reactivated, |_| Ok(())).unwrap();
    let child_reactivated = reference_command_for(
        &json!({"sequence": store.sequence().unwrap(), "categories": archived_parent["categories"].clone()}),
        "category",
        &child,
        json!({"action":"reactivate"}),
    );
    store.save_local(child_reactivated, |_| Ok(())).unwrap();
    assert!(
        serde_json::to_value(store.local_book().unwrap()).unwrap()["categories"]
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["archived"] == false)
    );
}

#[test]
fn h04_same_names_keep_stable_parent_ids_and_receipts() {
    let (_directory, _key, mut store) = schema4();
    let parent = id(1);
    let child = id(2);
    store.add_category(&parent, "expense", "同名").unwrap();
    store
        .add_category_with_parent(&child, "expense", "同名", Some(&parent))
        .unwrap();
    let view = serde_json::to_value(store.local_book().unwrap()).unwrap();
    let mut receipt = [0_u8; 32];
    let command = reference_command_for(
        &view,
        "category",
        &child,
        json!({"action":"rename", "name":"子级改名"}),
    );
    store
        .save_local(command, |attempt| {
            receipt = attempt.encode();
            Ok(())
        })
        .unwrap();
    let after = serde_json::to_value(store.local_book().unwrap()).unwrap();
    let child_row = after["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == child)
        .unwrap();
    assert_eq!(child_row["parentId"], parent);
    assert!(store.local_save_committed(receipt).unwrap());
}

#[test]
fn h05_exact_category_totals_do_not_include_child_rows() {
    let (_directory, _key, mut store) = schema4();
    let account = id(1);
    let parent = id(2);
    let child = id(3);
    store.add_account(&account, "cash", "现金").unwrap();
    store.add_category(&parent, "expense", "父").unwrap();
    store
        .add_category_with_parent(&child, "expense", "子", Some(&parent))
        .unwrap();
    entry(&mut store, &account, &parent, "1", 10, "2026-02-01");
    entry(&mut store, &account, &child, "3", 11, "2026-02-01");
    let summary = store
        .month_summary("2026-02".into(), store.sequence().unwrap())
        .unwrap();
    assert_eq!(summary.report.expense_categories_minor[&parent], "100");
    assert_eq!(summary.report.expense_categories_minor[&child], "300");
}

#[test]
fn h06_refund_and_month_shift_keep_leaf_category_identity() {
    let (_directory, _key, mut store) = schema4();
    let account = id(1);
    let parent = id(2);
    let child = id(3);
    store.add_account(&account, "cash", "现金").unwrap();
    store.add_category(&parent, "expense", "父").unwrap();
    store
        .add_category_with_parent(&child, "expense", "子", Some(&parent))
        .unwrap();
    entry(&mut store, &account, &child, "5", 10, "2026-02-28");
    store
        .save_local(
            LedgerCommand::Entry {
                direction: Direction::Refund,
                amount_yuan: "2".into(),
                business_date: "2026-03-01".into(),
                account_id: account,
                category_id: child.clone(),
                identity: WriteIdentity {
                    event_id: id(11),
                    revision_id: id(1011),
                    operation_id: id(2011),
                },
            },
            |_| Ok(()),
        )
        .unwrap();
    let feb = store
        .month_summary("2026-02".into(), store.sequence().unwrap())
        .unwrap();
    let mar = store
        .month_summary("2026-03".into(), store.sequence().unwrap())
        .unwrap();
    assert_eq!(feb.report.expense_categories_minor[&child], "500");
    assert_eq!(mar.report.expense_categories_minor[&child], "-200");
}

#[test]
fn h07_schema_one_two_three_migrate_to_four_without_parent_facts() {
    for version in 1..=3 {
        let directory = tempfile::tempdir().unwrap();
        let key = DbKey::random().unwrap();
        let path = directory.path().join(format!("v{version}.db"));
        let mut store = match version {
            1 => Store::create(&path, &key).unwrap(),
            2 => Store::create_csv_experiment(&path, &key).unwrap(),
            _ => Store::create_csv_undo_experiment(&path, &key).unwrap(),
        };
        let account = id(1);
        let category = id(2);
        store.add_account(&account, "cash", "现金").unwrap();
        store.add_category(&category, "expense", "旧分类").unwrap();
        entry(&mut store, &account, &category, "1", 10, "2026-01-01");
        let before = store.snapshot(&["2026-01".into()]).unwrap();
        store.upgrade_category_schema().unwrap();
        assert_eq!(store.schema_version().unwrap(), 4);
        let snapshot = store
            .logical_snapshot(
                Limits {
                    rows: MAX_ROWS,
                    bytes: MAX_BYTES,
                },
                &["2026-01".into()],
                &AtomicBool::new(false),
            )
            .unwrap();
        assert!(snapshot.contents().facts.categories[0].parent_id.is_none());
        assert_eq!(
            snapshot.contents().verification.projection,
            before.projection
        );
        store.upgrade_category_schema().unwrap();
        drop(store);
        assert_eq!(
            Store::open(&path, &key).unwrap().schema_version().unwrap(),
            4
        );
    }
}

#[test]
fn h08_snapshot_rejects_missing_parent_and_cycle_after_authenticated_read() {
    let (_directory, _key, mut store) = schema4();
    let parent = id(1);
    let child = id(2);
    store.add_category(&parent, "expense", "父").unwrap();
    store
        .add_category_with_parent(&child, "expense", "子", Some(&parent))
        .unwrap();
    store
        .connection
        .execute(
            "UPDATE categories SET parent_id=?1 WHERE id=?2",
            [&id(99), &child],
        )
        .unwrap();
    let error = store
        .logical_snapshot(
            Limits {
                rows: MAX_ROWS,
                bytes: MAX_BYTES,
            },
            &[],
            &AtomicBool::new(false),
        )
        .err()
        .unwrap();
    assert_eq!(error.code, "snapshot_corrupt");
    store
        .connection
        .execute(
            "UPDATE categories SET parent_id=?1 WHERE id=?2",
            [&parent, &child],
        )
        .unwrap();
    store
        .connection
        .execute(
            "UPDATE categories SET parent_id=?1 WHERE id=?2",
            [&child, &parent],
        )
        .unwrap();
    let error = store
        .logical_snapshot(
            Limits {
                rows: MAX_ROWS,
                bytes: MAX_BYTES,
            },
            &[],
            &AtomicBool::new(false),
        )
        .err()
        .unwrap();
    assert_eq!(error.code, "snapshot_corrupt");
}

#[test]
fn h09_interrupted_reference_change_replays_without_partial_parent_state() {
    let (_directory, _key, mut store) = schema4();
    let parent = id(1);
    store.add_category(&parent, "expense", "父").unwrap();
    let view = serde_json::to_value(store.local_book().unwrap()).unwrap();
    let command = reference_command(
        &json!({"sequence": view["sequence"], "categories": [view["categories"][0]], "accounts": []}),
        "category",
        json!({"action":"rename", "name":"新父"}),
    );
    let before = store.content_digest().unwrap();
    assert_eq!(
        store
            .save_local(command, |_| Err(CoreError::new("interrupted", "合成中断")))
            .err()
            .unwrap()
            .code,
        "interrupted"
    );
    assert_eq!(store.content_digest().unwrap(), before);
    let view = serde_json::to_value(store.local_book().unwrap()).unwrap();
    let retry = reference_command(
        &json!({"sequence": view["sequence"], "categories": [view["categories"][0]], "accounts": []}),
        "category",
        json!({"action":"rename", "name":"新父"}),
    );
    store.save_local(retry, |_| Ok(())).unwrap();
    assert_eq!(
        serde_json::to_value(store.local_book().unwrap()).unwrap()["categories"][0]["name"],
        "新父"
    );
}
