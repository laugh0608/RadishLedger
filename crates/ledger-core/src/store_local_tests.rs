use super::*;
use crate::store::DbKey;

#[test]
fn month_category_pages_filter_by_month_and_category_and_reject_stale_reads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("month-category.db");
    let key = DbKey::random().unwrap();
    let mut store = Store::create(&path, &key).unwrap();
    let id = |n: u32| format!("{n:032x}");
    let account = id(1);
    let category = id(2);
    let other_category = id(3);
    let empty_category = id(4);
    store.add_account(&account, "cash", "现金").unwrap();
    store.add_category(&category, "expense", "餐饮").unwrap();
    store
        .add_category(&other_category, "expense", "交通")
        .unwrap();
    store
        .add_category(&empty_category, "expense", "其他")
        .unwrap();
    for n in 1..=21 {
        store
            .save_local(
                LedgerCommand::Entry {
                    direction: Direction::Expense,
                    amount_yuan: "1".into(),
                    business_date: "2026-02-01".into(),
                    account_id: account.clone(),
                    category_id: category.clone(),
                    identity: WriteIdentity {
                        event_id: id(100 + n),
                        revision_id: id(200 + n),
                        operation_id: id(300 + n),
                    },
                },
                |_| Ok(()),
            )
            .unwrap();
    }
    store
        .save_local(
            LedgerCommand::Entry {
                direction: Direction::Refund,
                amount_yuan: "0.50".into(),
                business_date: "2026-02-02".into(),
                account_id: account.clone(),
                category_id: category.clone(),
                identity: WriteIdentity {
                    event_id: id(400),
                    revision_id: id(500),
                    operation_id: id(600),
                },
            },
            |_| Ok(()),
        )
        .unwrap();
    store
        .save_local(
            LedgerCommand::Entry {
                direction: Direction::Expense,
                amount_yuan: "9".into(),
                business_date: "2026-01-31".into(),
                account_id: account.clone(),
                category_id: category.clone(),
                identity: WriteIdentity {
                    event_id: id(700),
                    revision_id: id(701),
                    operation_id: id(702),
                },
            },
            |_| Ok(()),
        )
        .unwrap();
    store
        .save_local(
            LedgerCommand::Entry {
                direction: Direction::Expense,
                amount_yuan: "3".into(),
                business_date: "2026-02-03".into(),
                account_id: account.clone(),
                category_id: other_category,
                identity: WriteIdentity {
                    event_id: id(800),
                    revision_id: id(801),
                    operation_id: id(802),
                },
            },
            |_| Ok(()),
        )
        .unwrap();
    drop(store);

    let reader = Store::open_readonly(&path, &key).unwrap();
    let sequence = reader.sequence().unwrap();
    let first = reader
        .month_category_page("2026-02".into(), category.clone(), 0, sequence)
        .unwrap();
    assert_eq!(first.category_name, "餐饮");
    assert_eq!(first.net_expense_minor, "2050");
    assert_eq!(first.recent_entries.len(), 20);
    assert!(first.has_more);
    assert_eq!(first.recent_entries[0].kind, EventKind::Refund);
    assert!(
        first
            .recent_entries
            .iter()
            .all(|entry| entry.business_date.starts_with("2026-02"))
    );
    let second = reader
        .month_category_page("2026-02".into(), category.clone(), 1, sequence)
        .unwrap();
    assert_eq!(second.recent_entries.len(), 2);
    assert!(!second.has_more);
    assert_eq!(
        first
            .recent_entries
            .iter()
            .chain(second.recent_entries.iter())
            .filter(|entry| entry.kind == EventKind::Expense)
            .count(),
        21
    );
    assert_eq!(
        reader
            .month_category_page("2026-01".into(), category.clone(), 0, sequence)
            .unwrap()
            .recent_entries
            .len(),
        1
    );
    let empty = reader
        .month_category_page("2026-02".into(), empty_category, 0, sequence)
        .unwrap();
    assert_eq!(empty.net_expense_minor, "0");
    assert!(empty.recent_entries.is_empty() && !empty.has_more);
    assert_eq!(
        reader
            .month_category_page("2026-02".into(), id(999), 0, sequence)
            .err()
            .unwrap()
            .code,
        "invalid_category_detail"
    );

    let mut writer = Store::open(&path, &key).unwrap();
    writer
        .save_local(
            LedgerCommand::Entry {
                direction: Direction::Expense,
                amount_yuan: "1".into(),
                business_date: "2026-02-04".into(),
                account_id: account,
                category_id: category.clone(),
                identity: WriteIdentity {
                    event_id: id(900),
                    revision_id: id(901),
                    operation_id: id(902),
                },
            },
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(
        reader
            .month_category_page("2026-02".into(), category, 1, sequence)
            .err()
            .unwrap()
            .code,
        "stale_month_category_page"
    );
}

fn delete(event_id: &str, previous: &str, operation: &str, revision: &str) -> LedgerCommand {
    LedgerCommand::DeleteEntry {
        previous_revision_id: previous.into(),
        identity: WriteIdentity {
            event_id: event_id.into(),
            operation_id: operation.into(),
            revision_id: revision.into(),
        },
    }
}

#[test]
fn entry_pages_cover_ties_boundaries_and_reject_stale_reads() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let key = DbKey::random().unwrap();
    let mut store = Store::create(&path, &key).unwrap();
    let id = |n: u32| format!("{n:032x}");
    let account = id(1);
    let category = id(2);
    store.add_account(&account, "cash", "现金").unwrap();
    store.add_category(&category, "income", "收入").unwrap();
    let empty = store.local_book().unwrap().page;
    assert!(empty.recent_entries.is_empty() && !empty.has_more);
    for n in 1..=41 {
        let command = LedgerCommand::Entry {
            direction: Direction::Income,
            amount_yuan: n.to_string(),
            business_date: if n > 20 { "2026-02-01" } else { "2026-01-31" }.into(),
            account_id: account.clone(),
            category_id: category.clone(),
            identity: WriteIdentity {
                event_id: id(100 + n),
                revision_id: id(200 + n),
                operation_id: id(300 + n),
            },
        };
        let view = store.save_local(command, |_| Ok(())).unwrap();
        if n == 20 || n == 21 {
            assert_eq!(view.page.recent_entries.len(), 20);
            assert_eq!(view.page.has_more, n == 21);
        }
    }
    drop(store);
    let reader = Store::open_readonly(&path, &key).unwrap();
    let first = reader.local_book().unwrap().page;
    let sequence = first.sequence;
    let digest = reader.content_digest().unwrap();
    let mut all = Vec::new();
    for (index, page) in [
        first,
        reader.entry_page(1, sequence, EntryList::Active).unwrap(),
        reader.entry_page(2, sequence, EntryList::Active).unwrap(),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(page.page_index, index as u32);
        assert_eq!(page.has_more, index < 2);
        all.extend(page.recent_entries.into_iter().map(|row| row.id));
    }
    assert_eq!(all, (1..=41).rev().map(|n| id(100 + n)).collect::<Vec<_>>());
    assert_eq!(
        reader
            .entry_page(3, sequence, EntryList::Active)
            .err()
            .unwrap()
            .code,
        "invalid_entry_page"
    );
    assert_eq!(reader.content_digest().unwrap(), digest);

    let mut writer = Store::open(&path, &key).unwrap();
    writer
        .save_local(delete(&id(141), &id(241), &id(400), &id(401)), |_| Ok(()))
        .unwrap();
    assert_eq!(
        reader
            .entry_page(1, sequence, EntryList::Active)
            .err()
            .unwrap()
            .code,
        "stale_entry_page"
    );
    let fresh = reader.local_book().unwrap().page;
    assert_eq!(fresh.recent_entries[0].id, id(140));
    let last = reader
        .entry_page(1, fresh.sequence, EntryList::Active)
        .unwrap();
    assert_eq!(last.recent_entries.len(), 20);
    assert_eq!(last.recent_entries[19].id, id(101));
    assert!(!last.has_more);
}

#[test]
fn deleted_transfers_page_by_tombstone_and_leave_active_entries_alone() {
    let dir = tempfile::tempdir().unwrap();
    let mut store =
        Store::create(&dir.path().join("deleted.db"), &DbKey::random().unwrap()).unwrap();
    let id = |n: u32| format!("{n:032x}");
    store.add_account(&id(1), "bank", "银行").unwrap();
    store.add_account(&id(2), "cash", "现金").unwrap();
    for n in 1..=22 {
        let save = |store: &mut Store, revision, change| {
            store
                .save_local(
                    LedgerCommand::Transfer {
                        sequence: store.sequence().unwrap(),
                        identity: WriteIdentity {
                            operation_id: crate::random_id().unwrap(),
                            event_id: id(100 + n),
                            revision_id: id(revision),
                        },
                        change,
                    },
                    |_| Ok(()),
                )
                .unwrap()
        };
        save(
            &mut store,
            200 + n,
            TransferChange::Record {
                from_account_id: id(1),
                to_account_id: id(2),
                amount_yuan: "1".into(),
                business_date: "2026-01-05".into(),
            },
        );
        if n != 22 {
            save(
                &mut store,
                300 + n,
                TransferChange::Delete {
                    previous_revision_id: id(200 + n),
                },
            );
        }
    }
    let view = store.local_book().unwrap();
    let first = view.deleted_transfers.unwrap();
    assert!(view.deleted_entries.is_none());
    assert_eq!(view.page.recent_entries.len(), 1);
    assert_eq!(view.page.recent_entries[0].id, id(122));
    assert!(first.has_more && first.deleted);
    assert_eq!(first.recent_entries.len(), 20);
    let sequence = first.sequence;
    let second = store
        .entry_page(1, sequence, EntryList::DeletedTransfers)
        .unwrap();
    assert!(second.deleted && !second.has_more);
    assert_eq!(second.recent_entries.len(), 1);
    let row = &second.recent_entries[0];
    assert_eq!(row.id, id(101));
    assert_eq!(row.revision_id, id(301));
    let before = store.content_digest().unwrap();
    let wrong_kind = LedgerCommand::RestoreEntry {
        sequence,
        identity: WriteIdentity {
            operation_id: crate::random_id().unwrap(),
            event_id: row.id.clone(),
            revision_id: id(400),
        },
        previous_revision_id: row.revision_id.clone(),
    };
    let result = store.save_local(wrong_kind, |_| panic!("restored transfer as income"));
    assert_eq!(result.err().unwrap().code, "invalid_entry_kind");
    assert_eq!(store.content_digest().unwrap(), before);
    let restored = store
        .save_local(
            LedgerCommand::Transfer {
                sequence,
                identity: WriteIdentity {
                    operation_id: crate::random_id().unwrap(),
                    event_id: row.id.clone(),
                    revision_id: id(400),
                },
                change: TransferChange::Restore {
                    previous_revision_id: row.revision_id.clone(),
                },
            },
            |_| Ok(()),
        )
        .unwrap();
    assert_eq!(restored.page.recent_entries.len(), 2);
    assert!(!restored.deleted_transfers.unwrap().has_more);
    assert_eq!(
        store
            .entry_page(1, sequence, EntryList::DeletedTransfers)
            .err()
            .unwrap()
            .code,
        "stale_entry_page"
    );
}

#[test]
fn ordinary_delete_reopens_with_tombstone_and_replays_after_restore() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("delete.db");
    let key = DbKey::random().unwrap();
    let mut store = Store::create(&path, &key).unwrap();
    crate::probe::populate_snapshot_fixture(&mut store, "A08", "edit-date").unwrap();
    let entry = store.local_book().unwrap().page.recent_entries.remove(0);
    let original = store.revision_event(&entry.revision_id).unwrap().unwrap();
    let EntryReferences::Classified {
        account_id,
        category_id,
    } = &entry.references
    else {
        panic!("expected expense")
    };
    let operation = crate::random_id().unwrap();
    let tombstone = crate::random_id().unwrap();
    let command = || delete(&entry.id, &entry.revision_id, &operation, &tombstone);
    let view = store.save_local(command(), |_| Ok(())).unwrap();
    assert!(view.page.recent_entries.is_empty());
    assert_eq!(view.balances_minor[account_id], "10000");
    drop(store);
    let mut store = Store::open(&path, &key).unwrap();
    let snapshot = store
        .snapshot(&["2026-01".into(), "2026-02".into()])
        .unwrap();
    assert_eq!(snapshot.deleted_event_ids, [entry.id.clone()].into());
    assert_eq!(snapshot.selected_revision_ids[&entry.id], tombstone);
    assert_eq!(snapshot.projection.balances_minor[account_id], "10000");
    for month in ["2026-01", "2026-02"] {
        let report = &snapshot.projection.monthly_reports[month];
        assert_eq!(report.net_expense_minor, "0");
        assert_eq!(report.expense_categories_minor[category_id], "0");
    }
    assert_eq!(store.revision_event(&tombstone).unwrap(), None);
    assert_eq!(
        store.revision_event(&entry.revision_id).unwrap(),
        Some(original.clone())
    );
    let digest = store.content_digest().unwrap();
    store.save_local(command(), |_| Ok(())).unwrap();
    let duplicate = delete(
        &entry.id,
        &tombstone,
        &crate::random_id().unwrap(),
        &crate::random_id().unwrap(),
    );
    assert_eq!(
        store.save_local(duplicate, |_| Ok(())).err().unwrap().code,
        "stale_revision"
    );
    assert_eq!(store.content_digest().unwrap(), digest);

    let deleted = store.local_book().unwrap().deleted_entries.unwrap();
    assert_eq!(deleted.recent_entries[0].revision_id, tombstone);
    assert_eq!(deleted.recent_entries[0].amount_minor, "2500");
    let restored = crate::random_id().unwrap();
    let operation = crate::random_id().unwrap();
    let restore = || LedgerCommand::RestoreEntry {
        identity: WriteIdentity {
            operation_id: operation.clone(),
            event_id: entry.id.clone(),
            revision_id: restored.clone(),
        },
        previous_revision_id: tombstone.clone(),
        sequence: deleted.sequence,
    };
    let view = store.save_local(restore(), |_| Ok(())).unwrap();
    assert!(view.deleted_entries.is_none());
    drop(store);
    let mut store = Store::open(&path, &key).unwrap();
    assert_eq!(store.revision_event(&restored).unwrap(), Some(original));
    assert_eq!(store.revision_event(&tombstone).unwrap(), None);
    let after = store
        .snapshot(&["2026-01".into(), "2026-02".into()])
        .unwrap();
    assert_eq!(
        after.projection.monthly_reports["2026-01"].net_expense_minor,
        "0"
    );
    let feb = &after.projection.monthly_reports["2026-02"];
    assert_eq!(feb.net_expense_minor, "2500");
    assert_eq!(feb.expense_categories_minor[category_id], "2500");
    let digest = store.content_digest().unwrap();
    store.save_local(restore(), |_| Ok(())).unwrap();
    let view = store.save_local(command(), |_| Ok(())).unwrap();
    assert_eq!(view.page.recent_entries[0].revision_id, restored);
    assert_eq!(view.balances_minor[account_id], "7500");
    assert_eq!(store.content_digest().unwrap(), digest);
}

#[test]
fn ordinary_delete_rejects_stale_conflicted_and_non_entry_targets() {
    let dir = tempfile::tempdir().unwrap();
    let mut store =
        Store::create(&dir.path().join("refused.db"), &DbKey::random().unwrap()).unwrap();
    let aliases = crate::probe::populate_snapshot_fixture(&mut store, "A08", "edit-date").unwrap();
    let id = |name| {
        aliases
            .iter()
            .find(|(_, label)| label.as_str() == name)
            .unwrap()
            .0
    };
    let event = id("expense");
    let older = id("expense-v1");
    let current = id("expense-v2");
    let candidate = store.revision_event(older).unwrap().unwrap();
    store
        .receive_candidate(event, &crate::random_id().unwrap(), older, &candidate)
        .unwrap();
    let digest = store.content_digest().unwrap();
    for (target, previous, code) in [
        (event, older, "stale_revision"),
        (event, current, "stale_candidates"),
        (id("open-cash"), id("open-cash-v1"), "invalid_entry_kind"),
        (id("open-cash"), current, "stale_revision"),
    ] {
        let command = delete(
            target,
            previous,
            &crate::random_id().unwrap(),
            &crate::random_id().unwrap(),
        );
        assert_eq!(
            store
                .save_local(command, |_| panic!("rejected delete registered"))
                .err()
                .unwrap()
                .code,
            code
        );
    }
    assert_eq!(store.content_digest().unwrap(), digest);
}

#[test]
fn restore_entry_rejects_stale_or_forged_inputs_conflicts_and_archived_references() {
    for blocker in ["candidate", "account", "category"] {
        let dir = tempfile::tempdir().unwrap();
        let mut store =
            Store::create(&dir.path().join("entry.db"), &DbKey::random().unwrap()).unwrap();
        crate::probe::populate_snapshot_fixture(&mut store, "A08", "edit-date").unwrap();
        let row = store.local_book().unwrap().page.recent_entries.remove(0);
        let original = store.revision_event(&row.revision_id).unwrap().unwrap();
        let id = |n: u32| format!("{n:032x}");
        let deleted = store
            .save_local(
                delete(&row.id, &row.revision_id, &id(1), &id(2)),
                |_| Ok(()),
            )
            .unwrap();
        let sequence = deleted.page.sequence;
        let command = |previous: &str, seq| {
            serde_json::json!({
                "kind":"restoreEntry", "sequence":seq, "previousRevisionId":previous,
                "identity":{"operationId":id(3),"revisionId":id(4),"eventId":row.id}
            })
        };
        let reject = |store: &mut Store, input, code: &str| {
            let before = store.content_digest().unwrap();
            let result = store.save_local(serde_json::from_value(input).unwrap(), |_| {
                panic!("rejected restore registered")
            });
            assert_eq!(result.err().unwrap().code, code);
            assert_eq!(store.content_digest().unwrap(), before);
        };
        let mut invalid = command(&id(2), sequence);
        invalid["amountYuan"] = "0.01".into();
        assert!(serde_json::from_value::<LedgerCommand>(invalid).is_err());
        reject(
            &mut store,
            command(&row.revision_id, sequence),
            "stale_revision",
        );
        reject(
            &mut store,
            command(&id(2), sequence - 1),
            "stale_observation",
        );
        let mut other = command(&id(2), sequence);
        other["identity"]["eventId"] = id(55).into();
        reject(&mut store, other, "stale_revision");
        let code = match blocker {
            "candidate" => {
                store
                    .receive_candidate(&row.id, &id(7), &row.revision_id, &original)
                    .unwrap();
                "stale_candidates"
            }
            "account" => {
                store.archive(&[original.account_id.unwrap()], &[]).unwrap();
                "archived_reference"
            }
            _ => {
                store
                    .archive(&[], &[original.category_id.unwrap()])
                    .unwrap();
                "archived_reference"
            }
        };
        let latest = store.sequence().unwrap();
        reject(&mut store, command(&id(2), latest), code);
    }
}

#[test]
fn restore_entry_paginates_income_and_rejects_a_second_deletion_with_old_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let mut store =
        Store::create_csv_experiment(&dir.path().join("income.db"), &DbKey::random().unwrap())
            .unwrap();
    let id = |n: u32| format!("{n:032x}");
    store.add_account(&id(1), "bank", "银行").unwrap();
    store.add_category(&id(2), "income", "工资").unwrap();
    for n in 1..=21 {
        store
            .save_local(
                LedgerCommand::Entry {
                    direction: Direction::Income,
                    amount_yuan: n.to_string(),
                    business_date: "2026-02-01".into(),
                    account_id: id(1),
                    category_id: id(2),
                    identity: WriteIdentity {
                        event_id: id(100 + n),
                        operation_id: id(200 + n),
                        revision_id: id(300 + n),
                    },
                },
                |_| Ok(()),
            )
            .unwrap();
        store
            .save_local(
                delete(&id(100 + n), &id(300 + n), &id(400 + n), &id(500 + n)),
                |_| Ok(()),
            )
            .unwrap();
    }
    let view = store.local_book().unwrap();
    assert!(view.page.recent_entries.is_empty() && view.deleted_transfers.is_none());
    let first = view.deleted_entries.unwrap();
    assert!(first.deleted && first.has_more);
    assert_eq!(first.recent_entries.len(), 20);
    let page = store
        .entry_page(1, first.sequence, EntryList::DeletedEntries)
        .unwrap();
    assert!(page.deleted && !page.has_more);
    assert_eq!(page.recent_entries.len(), 1);
    let row = &page.recent_entries[0];
    assert_eq!(row.id, id(101));
    assert_eq!(row.revision_id, id(501));
    let restore = |n, sequence| LedgerCommand::RestoreEntry {
        identity: WriteIdentity {
            event_id: row.id.clone(),
            operation_id: id(n),
            revision_id: id(n + 1),
        },
        previous_revision_id: row.revision_id.clone(),
        sequence,
    };
    let restored = store
        .save_local(restore(700, first.sequence), |_| Ok(()))
        .unwrap();
    assert_eq!(restored.balances_minor[&id(1)], "100");
    assert!(!restored.deleted_entries.unwrap().has_more);
    assert_eq!(
        store
            .entry_page(1, first.sequence, EntryList::DeletedEntries)
            .err()
            .unwrap()
            .code,
        "stale_entry_page"
    );
    let second = store
        .save_local(delete(&row.id, &id(701), &id(710), &id(711)), |_| Ok(()))
        .unwrap();
    let digest = store.content_digest().unwrap();
    let result = store.save_local(restore(720, second.page.sequence), |_| {
        panic!("stale restore")
    });
    assert_eq!(result.err().unwrap().code, "stale_revision");
    let replayed = store
        .save_local(restore(700, first.sequence), |_| Ok(()))
        .unwrap();
    assert_eq!(replayed.balances_minor[&id(1)], "0");
    assert_eq!(store.content_digest().unwrap(), digest);
}

#[test]
fn local_refund_a02_revises_deletes_and_restores_only_the_refund() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("refund.db");
    let key = DbKey::random().unwrap();
    let mut store = Store::create(&path, &key).unwrap();
    let aliases = crate::probe::populate_snapshot_fixture(&mut store, "A02", "refund").unwrap();
    let id = |name| aliases.iter().find(|(_, v)| v.as_str() == name).unwrap().0;
    let refund = id("refund");
    let original = id("refund-v1");
    let expense = id("expense");
    let expense_revision = id("expense-v1");
    let before = store.revision_event(original).unwrap().unwrap();
    let expense_payload = store.revision_event(expense_revision).unwrap();
    let bank = before.account_id.as_ref().unwrap();
    let category = before.category_id.as_ref().unwrap();
    let identity = || {
        serde_json::json!({"operationId": crate::random_id().unwrap(),
        "revisionId": crate::random_id().unwrap(),"eventId":refund})
    };
    let revise = serde_json::json!({"kind":"reviseEntry","identity":identity(),
        "previousRevisionId":original,"amountYuan":"90.00","businessDate":"2026-01-31"});
    let revised = revise["identity"]["revisionId"].as_str().unwrap();
    let remove = serde_json::json!({"kind":"deleteEntry","identity":identity(),"previousRevisionId":revised});
    let tombstone = remove["identity"]["revisionId"].as_str().unwrap();
    let mut forged = revise.clone();
    forged["categoryId"] = serde_json::json!(crate::random_id().unwrap());
    assert!(serde_json::from_value::<LedgerCommand>(forged).is_err());
    let save = |store: &mut Store, v: &serde_json::Value| {
        store.save_local(serde_json::from_value(v.clone()).unwrap(), |_| Ok(()))
    };
    let reject = |store: &mut Store, v: &serde_json::Value, code: &str| {
        let digest = store.content_digest().unwrap();
        assert_eq!(save(store, v).err().unwrap().code, code);
        assert_eq!(store.content_digest().unwrap(), digest);
    };
    for (field, bad, code) in [
        ("amountYuan", "0", "non_positive"),
        ("amountYuan", "90.001", "excess_precision"),
        ("businessDate", "2026-02-29", "invalid_calendar_date"),
    ] {
        let mut invalid = revise.clone();
        invalid[field] = bad.into();
        reject(&mut store, &invalid, code);
    }
    let check = |s: &Store, selected: &str, deleted: bool| {
        let snapshot = s.snapshot(&["2026-01".into(), "2026-02".into()]).unwrap();
        assert_eq!(snapshot.selected_revision_ids[expense], *expense_revision);
        assert_eq!(s.revision_event(expense_revision).unwrap(), expense_payload);
        assert_eq!(snapshot.selected_revision_ids[refund], selected);
        assert_eq!(snapshot.deleted_event_ids.contains(refund), deleted);
        assert_eq!(snapshot.active_event_ids.len(), if deleted { 2 } else { 3 });
        let projection = snapshot.projection;
        assert_eq!(
            projection.balances_minor[bank],
            if deleted { "88000" } else { "97000" }
        );
        let jan = &projection.monthly_reports["2026-01"];
        let feb = &projection.monthly_reports["2026-02"];
        assert_eq!(jan.income_minor, "0");
        assert_eq!(jan.gross_expense_minor, "12000");
        assert_eq!(jan.refund_minor, if deleted { "0" } else { "9000" });
        assert_eq!(
            jan.net_expense_minor,
            if deleted { "12000" } else { "3000" }
        );
        assert_eq!(
            jan.expense_categories_minor[category],
            jan.net_expense_minor
        );
        assert_eq!(jan.surplus_minor, if deleted { "-12000" } else { "-3000" });
        assert_eq!(feb.gross_expense_minor, "0");
        assert_eq!(feb.refund_minor, "0");
        assert_eq!(feb.net_expense_minor, "0");
        assert_eq!(feb.expense_categories_minor[category], "0");
        let view = s.local_book().unwrap();
        assert_eq!(view.page.recent_entries.len(), if deleted { 1 } else { 2 });
        let rows = if deleted {
            view.deleted_entries.unwrap()
        } else {
            assert!(view.deleted_entries.is_none());
            view.page
        };
        let row = rows
            .recent_entries
            .iter()
            .find(|r| &r.id == refund)
            .unwrap();
        assert_eq!(row.revision_id, selected);
        assert_eq!(row.kind, EventKind::Refund);
        assert_eq!(row.business_date, "2026-01-31");
        assert_eq!(row.amount_minor, "9000");
    };
    save(&mut store, &revise).unwrap();
    drop(store);
    let mut store = Store::open(&path, &key).unwrap();
    check(&store, revised, false);
    let mut stale = revise.clone();
    stale["identity"] = identity();
    reject(&mut store, &stale, "stale_revision");
    let mut changed = revise.clone();
    changed["amountYuan"] = "99".into();
    reject(&mut store, &changed, "operation_reused");
    save(&mut store, &remove).unwrap();
    drop(store);
    let mut store = Store::open(&path, &key).unwrap();
    check(&store, tombstone, true);
    let restore = serde_json::json!({"kind":"restoreEntry","identity":identity(),
        "previousRevisionId":tombstone,"sequence":store.sequence().unwrap()});
    let restored = restore["identity"]["revisionId"].as_str().unwrap();
    save(&mut store, &restore).unwrap();
    drop(store);
    let mut store = Store::open(&path, &key).unwrap();
    check(&store, restored, false);
    let mut expected = before.clone();
    expected.business_date = "2026-01-31".into();
    expected.amount_minor = "9000".into();
    assert_eq!(
        store.revision_event(original).unwrap(),
        Some(before.clone())
    );
    assert_eq!(store.revision_event(tombstone).unwrap(), None);
    assert_eq!(
        store.revision_event(revised).unwrap(),
        Some(expected.clone())
    );
    assert_eq!(store.revision_event(restored).unwrap(), Some(expected));
    let digest = store.content_digest().unwrap();
    for prior in [&revise, &remove, &restore] {
        save(&mut store, prior).unwrap();
    }
    assert_eq!(store.content_digest().unwrap(), digest);
    store
        .receive_candidate(refund, &crate::random_id().unwrap(), original, &before)
        .unwrap();
    let conflict = serde_json::json!({"kind":"deleteEntry","identity":identity(),"previousRevisionId":restored});
    reject(&mut store, &conflict, "stale_candidates");
}

#[test]
fn local_adjustment_a05_is_fixed_signed_and_replayable() {
    use serde_json::{Value, json};
    let dir = tempfile::tempdir().unwrap();
    let key = DbKey::random().unwrap();
    let path = dir.path().join("a05.db");
    let mut store = Store::create_csv_experiment(&path, &key).unwrap();
    let aliases = crate::probe::populate_snapshot_fixture(&mut store, "A05", "initial").unwrap();
    let alias = |name| aliases.iter().find(|(_, v)| v.as_str() == name).unwrap().0;
    let account = alias("cash");
    let ids = || {
        json!({"eventId":crate::random_id().unwrap(),"revisionId":crate::random_id().unwrap(),
        "operationId":crate::random_id().unwrap()})
    };
    let preview = |s: &Store, target: &str| {
        let input = serde_json::from_value(json!({"accountId":account,"targetYuan":target,
            "businessDate":"2026-01-12","sequence":s.sequence().unwrap(),"reason":" 合成对账差额 "})).unwrap();
        s.preview_adjustment(input)
            .map(|a| serde_json::to_value(a).unwrap())
    };
    let save = |s: &mut Store, cmd: &Value| {
        s.save_local(serde_json::from_value(cmd.clone()).unwrap(), |_| Ok(()))
            .map(|b| serde_json::to_value(b).unwrap())
    };
    let before = store.content_digest().unwrap();
    let planned = preview(&store, "130").unwrap();
    assert_eq!(
        planned,
        json!({"accountId":account,"sequence":1,"observedBalanceMinor":"10000",
        "targetBalanceMinor":"13000","deltaMinor":"3000","businessDate":"2026-01-12","reason":"合成对账差额"})
    );
    let command = json!({"kind":"adjustment","identity":ids(),"preview":planned});
    for (field, bad, code) in [
        ("deltaMinor", "2999", "invalid_adjustment"),
        ("deltaMinor", "0", "no_adjustment"),
        ("targetBalanceMinor", "-0", "invalid_amount"),
        ("reason", " ", "invalid_reason"),
        ("businessDate", "2026-02-29", "invalid_calendar_date"),
    ] {
        let mut invalid = command.clone();
        invalid["preview"][field] = bad.into();
        assert_eq!(save(&mut store, &invalid).unwrap_err().code, code);
    }
    let mut forged = command.clone();
    forged["preview"]["observedBalanceMinor"] = "9000".into();
    forged["preview"]["deltaMinor"] = "4000".into();
    assert_eq!(
        save(&mut store, &forged).unwrap_err().code,
        "invalid_adjustment"
    );
    assert_eq!(
        preview(&store, "-92233720368547758.08").unwrap_err().code,
        "out_of_range"
    );
    assert_eq!(preview(&store, "100.00").unwrap()["deltaMinor"], "0");
    assert_eq!(store.content_digest().unwrap(), before);
    let after = save(&mut store, &command).unwrap();
    assert_eq!(after["balancesMinor"][account], "13000");
    assert_eq!(after["recentEntries"], json!([]));
    assert_eq!(after["adjustments"][account], planned);
    let month = |s: &Store| {
        s.snapshot(&["2026-01".into()])
            .unwrap()
            .projection
            .monthly_reports
            .remove("2026-01")
            .unwrap()
    };
    let report = month(&store);
    assert_eq!(report.net_expense_minor, "0");
    assert_eq!(report.income_minor, "0");
    assert_eq!(report.surplus_minor, "0");
    let old = preview(&store, "120").unwrap();
    save(&mut store,&json!({"kind":"entry","identity":ids(),"direction":"expense",
        "amountYuan":"10","businessDate":"2026-01-11","accountId":account,"categoryId":alias("dining")})).unwrap();
    drop(store);
    let mut store = Store::open(&path, &key).unwrap();
    let digest = store.content_digest().unwrap();
    let stale = json!({"kind":"adjustment","identity":ids(),"preview":old});
    assert_eq!(
        save(&mut store, &stale).unwrap_err().code,
        "stale_observation"
    );
    let mut changed = command.clone();
    changed["preview"]["reason"] = "另一原因".into();
    assert_eq!(
        save(&mut store, &changed).unwrap_err().code,
        "operation_reused"
    );
    let replay = save(&mut store, &command).unwrap();
    assert_eq!(replay["balancesMinor"][account], "12000");
    assert_eq!(replay["adjustments"][account], planned);
    assert_eq!(replay["recentEntries"].as_array().unwrap().len(), 1);
    assert_eq!(store.content_digest().unwrap(), digest);
    let report = month(&store);
    assert_eq!(report.net_expense_minor, "1000");
    assert_eq!(report.expense_categories_minor[alias("dining")], "1000");
    assert_eq!(report.surplus_minor, "-1000");
    let negative = preview(&store, "-0.01").unwrap();
    assert_eq!(negative["deltaMinor"], "-12001");
    let latest = save(
        &mut store,
        &json!({"kind":"adjustment","identity":ids(),"preview":negative}),
    )
    .unwrap();
    assert_eq!(latest["balancesMinor"][account], "-1");
    assert_eq!(latest["adjustments"][account], negative);
    assert_eq!(month(&store), report);
    store.archive(std::slice::from_ref(account), &[]).unwrap();
    assert_eq!(preview(&store, "0").unwrap_err().code, "archived_reference");
}

#[test]
fn local_adjustment_rejects_conflicts_and_books_without_note_support() {
    use serde_json::json;
    let dir = tempfile::tempdir().unwrap();
    let key = DbKey::random().unwrap();
    for version in [1, 3] {
        let path = dir.path().join(format!("book-{version}.db"));
        let mut store = if version == 1 {
            Store::create(&path, &key)
        } else {
            Store::create_csv_undo_experiment(&path, &key)
        }
        .unwrap();
        let aliases =
            crate::probe::populate_snapshot_fixture(&mut store, "A05", "initial").unwrap();
        let alias = |name| aliases.iter().find(|(_, v)| v.as_str() == name).unwrap().0;
        let input = |sequence| {
            serde_json::from_value(json!({"accountId":alias("cash"),
            "targetYuan":"130","sequence":sequence,"reason":"合成原因","businessDate":"2026-01-12"})).unwrap()
        };
        let mut preview = json!({"sequence":1,"accountId":alias("cash"),"observedBalanceMinor":"10000",
            "targetBalanceMinor":"13000","deltaMinor":"3000","businessDate":"2026-01-12","reason":"合成原因"});
        let code = if version == 3 {
            assert_eq!(
                serde_json::to_value(store.preview_adjustment(input(1)).unwrap()).unwrap(),
                preview
            );
            let prior = alias("open-cash-v1");
            let mut event = store.revision_event(prior).unwrap().unwrap();
            let branch = WriteIdentity {
                operation_id: crate::random_id().unwrap(),
                event_id: alias("open-cash").clone(),
                revision_id: crate::random_id().unwrap(),
            };
            event.note = "已选修订".into();
            store
                .commit(&branch.write(Some(event.clone()), Some(prior.clone())))
                .unwrap();
            event.amount_minor = "10100".into();
            store
                .receive_candidate(
                    alias("open-cash"),
                    &crate::random_id().unwrap(),
                    prior,
                    &event,
                )
                .unwrap();
            preview["sequence"] = store.sequence().unwrap().into();
            "adjustment_conflict"
        } else {
            "adjustment_unavailable"
        };
        let digest = store.content_digest().unwrap();
        assert_eq!(
            store
                .preview_adjustment(input(store.sequence().unwrap()))
                .err()
                .unwrap()
                .code,
            code
        );
        let command = serde_json::from_value(json!({"kind":"adjustment","identity":{
            "operationId":crate::random_id().unwrap(),"eventId":crate::random_id().unwrap(),
            "revisionId":crate::random_id().unwrap()},"preview":preview}))
        .unwrap();
        let result = store.save_local(command, |_| panic!("unexpected adjustment write"));
        assert_eq!(result.err().unwrap().code, code);
        assert_eq!(store.content_digest().unwrap(), digest);
    }
}
