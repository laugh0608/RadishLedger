use super::{
    Store, Write, WriteEffect, apply_write, db_error, insert_account, insert_category,
    read_snapshot, valid_id,
};
use crate::domain::{Event, EventKind, MonthlyReport, parse_yuan};
use crate::logical_snapshot::Reference;
use crate::{CoreError, Result};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WriteIdentity {
    operation_id: String,
    event_id: String,
    revision_id: String,
}

impl WriteIdentity {
    fn write(self, event: Option<Event>, previous_revision_id: Option<String>) -> Write {
        Write {
            operation_id: self.operation_id,
            event_id: self.event_id,
            revision_id: self.revision_id,
            previous_revision_id,
            event,
            expected_sequence: None,
            observed_balance_minor: None,
            target_balance_minor: None,
            resolve_candidates: Default::default(),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Income,
    Expense,
    Refund,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LedgerCommand {
    Account {
        id: String,
        account_kind: String,
        name: String,
        amount_yuan: String,
        business_date: String,
        identity: WriteIdentity,
    },
    Category {
        id: String,
        category_kind: String,
        name: String,
    },
    Entry {
        direction: Direction,
        amount_yuan: String,
        business_date: String,
        account_id: String,
        category_id: String,
        identity: WriteIdentity,
    },
    Transfer {
        identity: WriteIdentity,
        sequence: i64,
        change: TransferChange,
    },
    DeleteEntry {
        previous_revision_id: String,
        identity: WriteIdentity,
    },
    ReviseEntry {
        previous_revision_id: String,
        amount_yuan: String,
        business_date: String,
        identity: WriteIdentity,
    },
}

#[derive(Deserialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum TransferChange {
    Record {
        from_account_id: String,
        to_account_id: String,
        amount_yuan: String,
        business_date: String,
    },
    Revise {
        previous_revision_id: String,
        from_account_id: String,
        to_account_id: String,
        amount_yuan: String,
        business_date: String,
    },
    Delete {
        previous_revision_id: String,
    },
    Restore {
        previous_revision_id: String,
    },
}

pub(crate) enum SaveAttempt<'a> {
    Operation(&'a str),
    Category(&'a str),
}

impl SaveAttempt<'_> {
    pub(crate) fn encode(&self) -> [u8; 32] {
        let (id, category) = match self {
            Self::Operation(id) => (id, false),
            Self::Category(id) => (id, true),
        };
        // 调用方在事务中已经验证了固定长度的小写十六进制身份。
        let mut bytes = [0; 32];
        bytes.copy_from_slice(id.as_bytes());
        if category {
            bytes[0] |= 0x80;
        }
        bytes
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BookView {
    ordinary: bool,
    accounts: Vec<Reference>,
    categories: Vec<Reference>,
    balances_minor: BTreeMap<String, String>,
    #[serde(flatten)]
    page: EntryPage,
    #[serde(skip_serializing_if = "Option::is_none")]
    deleted_transfers: Option<EntryPage>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct EntryPage {
    sequence: i64,
    page_index: u32,
    has_more: bool,
    recent_entries: Vec<LocalEntry>,
    deleted: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MonthSummary {
    month: String,
    sequence: i64,
    #[serde(flatten)]
    report: MonthlyReport,
    category_names: BTreeMap<String, String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalEntry {
    id: String,
    revision_id: String,
    kind: EventKind,
    business_date: String,
    #[serde(flatten)]
    references: EntryReferences,
    amount_minor: String,
}

#[derive(Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
enum EntryReferences {
    Classified {
        account_id: String,
        category_id: String,
    },
    Transfer {
        from_account_id: String,
        to_account_id: String,
    },
}

fn ordinary_book(connection: &Connection) -> Result<bool> {
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(db_error)?;
    Ok(matches!(version, 1..=3))
}

fn references(connection: &Connection, sql: &str) -> Result<Vec<Reference>> {
    let rows: Vec<_> = connection
        .prepare(sql)
        .map_err(db_error)?
        .query_map([], |row| {
            Ok(Reference {
                id: row.get(0)?,
                kind: row.get(1)?,
                name: row.get(2)?,
                archived: row.get(3)?,
            })
        })
        .map_err(db_error)?
        .collect::<std::result::Result<_, _>>()
        .map_err(db_error)?;
    if rows.len() > 256 {
        return Err(CoreError::new(
            "local_reference_limit",
            "内部版本每类最多显示 256 个账户或分类",
        ));
    }
    Ok(rows)
}

fn read_references(connection: &Connection) -> Result<(Vec<Reference>, Vec<Reference>)> {
    let accounts = references(
        connection,
        "SELECT id,kind,name,archived FROM accounts ORDER BY name,id LIMIT 257",
    )?;
    let categories = references(
        connection,
        "SELECT id,kind,name,archived FROM categories ORDER BY name,id LIMIT 257",
    )?;
    Ok((accounts, categories))
}

#[derive(Serialize)]
pub(crate) struct CsvReferences {
    sequence: i64,
    accounts: Vec<Reference>,
    categories: Vec<Reference>,
}

fn read_book(connection: &Connection) -> Result<BookView> {
    let (accounts, categories) = read_references(connection)?;
    let balances_minor = read_snapshot(connection, &[])?.projection.balances_minor;
    let ordinary = ordinary_book(connection)?;
    let page = read_entries(connection, 0, None, ordinary, false)?;
    let deleted_transfers = if ordinary {
        let deleted = read_entries(connection, 0, Some(page.sequence), ordinary, true)?;
        (!deleted.recent_entries.is_empty()).then_some(deleted)
    } else {
        None
    };
    Ok(BookView {
        ordinary,
        accounts,
        categories,
        balances_minor,
        page,
        deleted_transfers,
    })
}

const ENTRIES_PER_PAGE: i64 = 20;

fn read_entries(
    connection: &Connection,
    index: u32,
    expected: Option<i64>,
    ordinary: bool,
    deleted: bool,
) -> Result<EntryPage> {
    let sequence = super::read_sequence(connection)?;
    if expected.is_some_and(|value| value != sequence) {
        return Err(CoreError::new(
            "stale_entry_page",
            "流水已变化，请重新打开账簿",
        ));
    }
    // 回收站按当前删除修订定位同一事件的直接前身，返回的 revisionId 始终是当前所选版本。
    let mut statement = connection.prepare(
        "SELECT s.event_id,s.revision_id,r.payload,a.id,b.id,c.id
         FROM selected s JOIN revisions cur ON cur.id=s.revision_id AND cur.event_id=s.event_id
         JOIN revisions r ON r.id=CASE WHEN ?3 THEN cur.predecessor ELSE cur.id END AND r.event_id=s.event_id
         LEFT JOIN accounts a ON a.id=coalesce(json_extract(r.payload,'$.accountId'),json_extract(r.payload,'$.fromAccountId'))
         LEFT JOIN accounts b ON b.id=json_extract(r.payload,'$.toAccountId')
         LEFT JOIN categories c ON c.id=json_extract(r.payload,'$.categoryId')
         WHERE (cur.payload IS NULL)=?3 AND (
           (NOT ?3 AND json_extract(r.payload,'$.kind') IN ('income','expense'))
           OR (?4 AND json_extract(r.payload,'$.kind')='transfer')
           OR (?4 AND NOT ?3 AND json_extract(r.payload,'$.kind')='refund'))
         ORDER BY json_extract(r.payload,'$.businessDate') DESC,s.event_id DESC
         LIMIT ?1 OFFSET ?2",
    ).map_err(db_error)?;
    let mut rows = statement
        .query(rusqlite::params![
            ENTRIES_PER_PAGE + 1,
            i64::from(index) * ENTRIES_PER_PAGE,
            deleted,
            ordinary
        ])
        .map_err(db_error)?;
    let mut recent_entries = Vec::new();
    while let Some(row) = rows.next().map_err(db_error)? {
        let payload: String = row.get(2).map_err(db_error)?;
        let event: Event = serde_json::from_str(&payload)
            .map_err(|_| CoreError::new("corrupt_fact", "账务事实无法解释"))?;
        event.validate()?;
        let account = |index: usize| {
            row.get::<_, Option<String>>(index)
                .map_err(db_error)?
                .ok_or_else(|| CoreError::new("missing_account", "无法解释流水的原账户"))
        };
        let references = if event.kind == EventKind::Transfer {
            EntryReferences::Transfer {
                from_account_id: account(3)?,
                to_account_id: account(4)?,
            }
        } else {
            EntryReferences::Classified {
                account_id: account(3)?,
                category_id: row
                    .get::<_, Option<String>>(5)
                    .map_err(db_error)?
                    .ok_or_else(|| CoreError::new("missing_category", "无法解释流水的原分类"))?,
            }
        };
        recent_entries.push(LocalEntry {
            id: row.get(0).map_err(db_error)?,
            revision_id: row.get(1).map_err(db_error)?,
            kind: event.kind,
            business_date: event.business_date,
            references,
            amount_minor: event.amount_minor,
        });
    }
    if index > 0 && recent_entries.is_empty() {
        return Err(CoreError::new("invalid_entry_page", "流水页超出范围"));
    }
    let has_more = recent_entries.len() > ENTRIES_PER_PAGE as usize;
    recent_entries.truncate(ENTRIES_PER_PAGE as usize);
    Ok(EntryPage {
        sequence,
        page_index: index,
        deleted,
        has_more,
        recent_entries,
    })
}

// 使用表单所见的不可变修订。apply_write 在同一事务内核对重放、当前所选版本和候选。
fn entry_revision(
    connection: &Connection,
    event_id: &str,
    revision_id: &str,
    transfer: bool,
) -> Result<Event> {
    valid_id(event_id)?;
    valid_id(revision_id)?;
    let payload: Option<String> = connection
        .query_row(
            "SELECT payload FROM revisions WHERE id=?1 AND event_id=?2 AND payload IS NOT NULL",
            [revision_id, event_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    let payload =
        payload.ok_or_else(|| CoreError::new("stale_revision", "原流水修订不存在，请重新核对"))?;
    let event: Event = serde_json::from_str(&payload)
        .map_err(|_| CoreError::new("corrupt_fact", "账务事实无法解释"))?;
    let allowed = match event.kind {
        EventKind::Transfer => transfer,
        EventKind::Income | EventKind::Expense => !transfer,
        _ => false,
    };
    if !allowed {
        return Err(CoreError::new(
            "invalid_entry_kind",
            "原流水类型与操作不一致",
        ));
    }
    event.validate()?;
    Ok(event)
}

impl TransferChange {
    fn into_write(self, tx: &Connection, identity: WriteIdentity, sequence: i64) -> Result<Write> {
        if !ordinary_book(tx)? {
            return Err(CoreError::new("invalid_entry_kind", "此操作仅支持普通账簿"));
        }
        let prior = |revision: &str| entry_revision(tx, &identity.event_id, revision, true);
        let (event, previous) = match self {
            Self::Record {
                from_account_id,
                to_account_id,
                amount_yuan,
                business_date,
            } => (
                Some(Event {
                    kind: EventKind::Transfer,
                    from_account_id: Some(from_account_id),
                    to_account_id: Some(to_account_id),
                    account_id: None,
                    category_id: None,
                    amount_minor: parse_yuan(&amount_yuan, false)?.to_string(),
                    business_date,
                    note: String::new(),
                }),
                None,
            ),
            Self::Revise {
                previous_revision_id,
                from_account_id,
                to_account_id,
                amount_yuan,
                business_date,
            } => {
                let mut event = prior(&previous_revision_id)?;
                event.from_account_id = Some(from_account_id);
                event.to_account_id = Some(to_account_id);
                event.amount_minor = parse_yuan(&amount_yuan, false)?.to_string();
                event.business_date = business_date;
                (Some(event), Some(previous_revision_id))
            }
            Self::Delete {
                previous_revision_id,
            } => {
                prior(&previous_revision_id)?;
                (None, Some(previous_revision_id))
            }
            Self::Restore {
                previous_revision_id,
            } => {
                valid_id(&previous_revision_id)?;
                let predecessor: String = tx.query_row(
                    "SELECT predecessor FROM revisions WHERE id=?1 AND event_id=?2 AND payload IS NULL AND predecessor IS NOT NULL",
                    [&previous_revision_id,&identity.event_id], |row|row.get(0)
                ).optional().map_err(db_error)?.ok_or_else(|| CoreError::new("stale_revision","请重新核对已删除转账"))?;
                (Some(prior(&predecessor)?), Some(previous_revision_id))
            }
        };
        let mut write = identity.write(event, previous);
        // 确认时核对双方余额所在的读点。apply_write 优先按原意图处理丢答复重放。
        write.expected_sequence = Some(sequence);
        Ok(write)
    }
}

fn checked_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.contains('\0') {
        return Err(CoreError::new("invalid_name", "请输入有效的名称"));
    }
    Ok(name)
}

fn existing_reference(
    connection: &Connection,
    sql: &str,
    id: &str,
    kind: &str,
    name: &str,
) -> Result<bool> {
    valid_id(id)?;
    let prior: Option<(String, String, bool)> = connection
        .query_row(sql, [id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()
        .map_err(db_error)?;
    match prior {
        None => Ok(false),
        Some((prior_kind, prior_name, false)) if prior_kind == kind && prior_name == name => {
            Ok(true)
        }
        Some(_) => Err(CoreError::new(
            "operation_reused",
            "引用身份已经用于其他意图",
        )),
    }
}

impl Store {
    pub(crate) fn csv_references(&self) -> Result<CsvReferences> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        let sequence = super::read_sequence(&tx)?;
        let (mut accounts, mut categories) = read_references(&tx)?;
        accounts.retain(|row| !row.archived);
        categories.retain(|row| !row.archived);
        tx.commit().map_err(db_error)?;
        Ok(CsvReferences {
            sequence,
            accounts,
            categories,
        })
    }

    pub(crate) fn local_book(&self) -> Result<BookView> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        let book = read_book(&tx)?;
        tx.commit().map_err(db_error)?;
        Ok(book)
    }

    pub(crate) fn entry_page(&self, index: u32, sequence: i64, deleted: bool) -> Result<EntryPage> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        let page = read_entries(&tx, index, Some(sequence), ordinary_book(&tx)?, deleted)?;
        tx.commit().map_err(db_error)?;
        Ok(page)
    }

    pub(crate) fn month_summary(&self, month: String, sequence: i64) -> Result<MonthSummary> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        if super::read_sequence(&tx)? != sequence {
            return Err(CoreError::new(
                "stale_month_summary",
                "账务已变化，请重新打开账簿核对月汇总",
            ));
        }
        let categories = references(
            &tx,
            "SELECT id,kind,name,archived FROM categories WHERE kind='expense' ORDER BY id LIMIT 257",
        )?;
        let mut projection = read_snapshot(&tx, std::slice::from_ref(&month))?.projection;
        let report = projection
            .monthly_reports
            .remove(&month)
            .ok_or_else(|| CoreError::new("invalid_report", "未能取得所选业务月份的汇总"))?;
        tx.commit().map_err(db_error)?;
        Ok(MonthSummary {
            sequence,
            month,
            report,
            category_names: categories
                .into_iter()
                .map(|category| (category.id, category.name))
                .collect(),
        })
    }

    pub(crate) fn local_save_committed(&self, mut receipt: [u8; 32]) -> Result<bool> {
        let category = receipt[0] & 0x80 != 0;
        receipt[0] &= 0x7f;
        let id = std::str::from_utf8(&receipt)
            .map_err(|_| CoreError::new("invalid_save_receipt", "无法核对上次保存"))?;
        valid_id(id)?;
        let sql = if category {
            "SELECT EXISTS(SELECT 1 FROM categories WHERE id=?1)"
        } else {
            "SELECT EXISTS(SELECT 1 FROM outbox WHERE operation_id=?1)"
        };
        self.connection
            .query_row(sql, [id], |row| row.get(0))
            .map_err(db_error)
    }

    pub(crate) fn save_local(
        &mut self,
        command: LedgerCommand,
        before_commit: impl FnOnce(SaveAttempt<'_>) -> Result<()>,
    ) -> Result<BookView> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let (is_category, receipt_id) = match command {
            LedgerCommand::Account {
                id,
                account_kind,
                name,
                amount_yuan,
                business_date,
                identity,
            } => {
                let name = checked_name(&name)?;
                let opening = Event {
                    kind: EventKind::Opening,
                    business_date,
                    account_id: Some(id.clone()),
                    category_id: None,
                    from_account_id: None,
                    to_account_id: None,
                    amount_minor: parse_yuan(&amount_yuan, true)?.to_string(),
                    note: String::new(),
                };
                let existed = existing_reference(
                    &tx,
                    "SELECT kind,name,archived FROM accounts WHERE id=?1",
                    &id,
                    &account_kind,
                    name,
                )?;
                if !existed {
                    insert_account(&tx, &id, &account_kind, name)?;
                }
                let write = identity.write(Some(opening), None);
                let effect = apply_write(&tx, &write, &mut |_| Ok(()))?;
                if existed != (effect == WriteEffect::Replayed) {
                    return Err(CoreError::new(
                        "operation_reused",
                        "已有账户须核对原期初操作",
                    ));
                }
                (false, write.operation_id)
            }
            LedgerCommand::Category {
                id,
                category_kind,
                name,
            } => {
                let name = checked_name(&name)?;
                if !existing_reference(
                    &tx,
                    "SELECT kind,name,archived FROM categories WHERE id=?1",
                    &id,
                    &category_kind,
                    name,
                )? {
                    insert_category(&tx, &id, &category_kind, name)?;
                }
                (true, id)
            }
            LedgerCommand::Entry {
                direction,
                amount_yuan,
                business_date,
                account_id,
                category_id,
                identity,
            } => {
                let event = Event {
                    kind: match direction {
                        Direction::Income => EventKind::Income,
                        Direction::Expense => EventKind::Expense,
                        Direction::Refund if ordinary_book(&tx)? => EventKind::Refund,
                        Direction::Refund => {
                            return Err(CoreError::new(
                                "invalid_entry_kind",
                                "退款录入仅支持普通账簿",
                            ));
                        }
                    },
                    business_date,
                    account_id: Some(account_id),
                    category_id: Some(category_id),
                    from_account_id: None,
                    to_account_id: None,
                    amount_minor: parse_yuan(&amount_yuan, false)?.to_string(),
                    note: String::new(),
                };
                let write = identity.write(Some(event), None);
                apply_write(&tx, &write, &mut |_| Ok(()))?;
                (false, write.operation_id)
            }
            LedgerCommand::Transfer {
                identity,
                sequence,
                change,
            } => {
                let write = change.into_write(&tx, identity, sequence)?;
                apply_write(&tx, &write, &mut |_| Ok(()))?;
                (false, write.operation_id)
            }
            LedgerCommand::DeleteEntry {
                identity,
                previous_revision_id,
            } => {
                entry_revision(&tx, &identity.event_id, &previous_revision_id, false)?;
                let write = identity.write(None, Some(previous_revision_id));
                apply_write(&tx, &write, &mut |_| Ok(()))?;
                (false, write.operation_id)
            }
            LedgerCommand::ReviseEntry {
                identity,
                previous_revision_id,
                amount_yuan,
                business_date,
            } => {
                let mut event =
                    entry_revision(&tx, &identity.event_id, &previous_revision_id, false)?;
                event.amount_minor = parse_yuan(&amount_yuan, false)?.to_string();
                event.business_date = business_date;
                let write = identity.write(Some(event), Some(previous_revision_id));
                apply_write(&tx, &write, &mut |_| Ok(()))?;
                (false, write.operation_id)
            }
        };
        let book = read_book(&tx)?;
        super::snapshot_store::materialized::check_local_save(&tx)?;
        before_commit(if is_category {
            SaveAttempt::Category(&receipt_id)
        } else {
            SaveAttempt::Operation(&receipt_id)
        })?;
        tx.commit().map_err(db_error)?;
        Ok(book)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::DbKey;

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
            reader.entry_page(1, sequence, false).unwrap(),
            reader.entry_page(2, sequence, false).unwrap(),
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
            reader.entry_page(3, sequence, false).err().unwrap().code,
            "invalid_entry_page"
        );
        assert_eq!(reader.content_digest().unwrap(), digest);

        let mut writer = Store::open(&path, &key).unwrap();
        writer
            .save_local(delete(&id(141), &id(241), &id(400), &id(401)), |_| Ok(()))
            .unwrap();
        assert_eq!(
            reader.entry_page(1, sequence, false).err().unwrap().code,
            "stale_entry_page"
        );
        let fresh = reader.local_book().unwrap().page;
        assert_eq!(fresh.recent_entries[0].id, id(140));
        let last = reader.entry_page(1, fresh.sequence, false).unwrap();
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
        assert_eq!(view.page.recent_entries.len(), 1);
        assert_eq!(view.page.recent_entries[0].id, id(122));
        assert!(first.has_more && first.deleted);
        assert_eq!(first.recent_entries.len(), 20);
        let sequence = first.sequence;
        let second = store.entry_page(1, sequence, true).unwrap();
        assert!(second.deleted && !second.has_more);
        assert_eq!(second.recent_entries.len(), 1);
        let row = &second.recent_entries[0];
        assert_eq!(row.id, id(101));
        assert_eq!(row.revision_id, id(301));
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
            store.entry_page(1, sequence, true).err().unwrap().code,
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

        let restored = crate::random_id().unwrap();
        let restore = WriteIdentity {
            operation_id: crate::random_id().unwrap(),
            event_id: entry.id.clone(),
            revision_id: restored.clone(),
        }
        .write(Some(original), Some(tombstone.clone()));
        store.commit(&restore).unwrap();
        let digest = store.content_digest().unwrap();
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
        let aliases =
            crate::probe::populate_snapshot_fixture(&mut store, "A08", "edit-date").unwrap();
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
}
