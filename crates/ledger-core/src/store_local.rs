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

#[path = "store_adjustment.rs"]
pub(super) mod adjustment;
pub use adjustment::{Adjustment, AdjustmentInput};
#[path = "store_opening.rs"]
mod opening;
pub use opening::{OpeningInput, OpeningPreview};
#[path = "store_reference.rs"]
mod reference;
pub use reference::{ReferenceChange, ReferenceTarget};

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
    ChangeReference {
        target: ReferenceTarget,
        sequence: i64,
        original: Reference,
        change: ReferenceChange,
    },
    ReviseOpening {
        identity: WriteIdentity,
        preview: OpeningPreview,
    },
    Adjustment {
        identity: WriteIdentity,
        preview: Adjustment,
    },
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
        #[serde(default)]
        parent_id: Option<String>,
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
    RestoreEntry {
        previous_revision_id: String,
        identity: WriteIdentity,
        sequence: i64,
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

pub(crate) enum SaveAttempt {
    Operation(String),
    Category(String),
    Reference([u8; 32]),
}

impl SaveAttempt {
    pub(crate) fn encode(&self) -> [u8; 32] {
        let (id, category) = match self {
            Self::Operation(id) => (id, false),
            Self::Category(id) => (id, true),
            Self::Reference(receipt) => return *receipt,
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
    #[serde(skip)]
    pub(crate) can_adjust: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    adjustments: Option<BTreeMap<String, Adjustment>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    openings: BTreeMap<String, opening::Opening>,
    accounts: Vec<Reference>,
    categories: Vec<Reference>,
    balances_minor: BTreeMap<String, String>,
    #[serde(flatten)]
    page: EntryPage,
    #[serde(skip_serializing_if = "Option::is_none")]
    deleted_transfers: Option<EntryPage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deleted_entries: Option<EntryPage>,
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
pub(crate) struct MonthCategoryPage {
    month: String,
    category_id: String,
    category_name: String,
    net_expense_minor: String,
    sequence: i64,
    page_index: u32,
    has_more: bool,
    recent_entries: Vec<LocalEntry>,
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryList {
    Active,
    DeletedTransfers,
    DeletedEntries,
}

fn book_version(connection: &Connection) -> Result<i64> {
    connection
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(db_error)
}

// 只认本机提交的删除修订。CSV 撤销同样会写 outbox，按删除身份排除，不能按交易的导入来源排除。
fn manual_deletion(version: i64) -> Result<&'static str> {
    match version {
        1 | 2 => Ok("cur.id IN (SELECT revision_id FROM outbox)"),
        3 | 4 => {
            Ok("cur.id IN (SELECT revision_id FROM outbox)
                 AND cur.id NOT IN (SELECT json_extract(intent,'$.revisionId') FROM csv_undo_rows)")
        }
        _ => Err(CoreError::new(
            "invalid_entry_kind",
            "仅普通账簿可恢复已删除收支",
        )),
    }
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
                parent_id: row.get(4)?,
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
    Ok((
        ReferenceTarget::Account.list(connection)?,
        ReferenceTarget::Category.list(connection)?,
    ))
}

#[derive(Serialize)]
pub(crate) struct CsvReferences {
    sequence: i64,
    accounts: Vec<Reference>,
    categories: Vec<Reference>,
}

fn read_book(connection: &Connection) -> Result<BookView> {
    let (accounts, categories) = read_references(connection)?;
    let version = book_version(connection)?;
    let ordinary = matches!(version, 1..=4);
    let (balances_minor, openings) = if ordinary {
        let (snapshot, openings) = opening::snapshot(connection)?;
        (snapshot.projection.balances_minor, openings)
    } else {
        (
            read_snapshot(connection, &[])?.projection.balances_minor,
            BTreeMap::new(),
        )
    };
    let page = read_entries(connection, 0, None, version, EntryList::Active)?;
    let first_deleted = |list| -> Result<Option<EntryPage>> {
        if !ordinary {
            return Ok(None);
        }
        let deleted = read_entries(connection, 0, Some(page.sequence), version, list)?;
        Ok((!deleted.recent_entries.is_empty()).then_some(deleted))
    };
    let deleted_transfers = first_deleted(EntryList::DeletedTransfers)?;
    let deleted_entries = first_deleted(EntryList::DeletedEntries)?;
    // 能否对账取决于布局，不能把这个差异当成升级前后的账务变化。
    let adjustments = adjustment::latest(connection, version)?;
    Ok(BookView {
        ordinary,
        can_adjust: adjustments.is_some(),
        adjustments: adjustments.filter(|items| !items.is_empty()),
        accounts,
        categories,
        balances_minor,
        openings,
        page,
        deleted_transfers,
        deleted_entries,
    })
}

const ENTRIES_PER_PAGE: i64 = 20;

fn read_entries(
    connection: &Connection,
    index: u32,
    expected: Option<i64>,
    version: i64,
    list: EntryList,
) -> Result<EntryPage> {
    let sequence = super::read_sequence(connection)?;
    if expected.is_some_and(|value| value != sequence) {
        return Err(CoreError::new(
            "stale_entry_page",
            "流水已变化，请重新打开账簿",
        ));
    }
    // 回收站按当前删除修订定位同一事件的直接前身，返回的 revisionId 始终是当前所选版本。
    let deleted = list != EntryList::Active;
    let filter = match list {
        EntryList::Active if matches!(version, 1..=4) => {
            "json_extract(r.payload,'$.kind') IN ('income','expense','transfer','refund')"
                .to_owned()
        }
        EntryList::Active => "json_extract(r.payload,'$.kind') IN ('income','expense')".to_owned(),
        EntryList::DeletedTransfers if matches!(version, 1..=4) => {
            format!(
                "json_extract(r.payload,'$.kind')='transfer' AND {}",
                manual_deletion(version)?
            )
        }
        EntryList::DeletedTransfers => {
            return Err(CoreError::new(
                "invalid_entry_kind",
                "仅普通账簿可查看已删除转账",
            ));
        }
        EntryList::DeletedEntries => format!(
            "json_extract(r.payload,'$.kind') IN ('income','expense','refund') AND {}",
            manual_deletion(version)?
        ),
    };
    let mut statement = connection.prepare(&format!(
        "SELECT s.event_id,s.revision_id,r.payload,a.id,b.id,c.id
         FROM selected s JOIN revisions cur ON cur.id=s.revision_id AND cur.event_id=s.event_id
         JOIN revisions r ON r.id=CASE WHEN ?3 THEN cur.predecessor ELSE cur.id END AND r.event_id=s.event_id
         LEFT JOIN accounts a ON a.id=coalesce(json_extract(r.payload,'$.accountId'),json_extract(r.payload,'$.fromAccountId'))
         LEFT JOIN accounts b ON b.id=json_extract(r.payload,'$.toAccountId')
         LEFT JOIN categories c ON c.id=json_extract(r.payload,'$.categoryId')
         WHERE (cur.payload IS NULL)=?3 AND {filter}
         ORDER BY json_extract(r.payload,'$.businessDate') DESC,s.event_id DESC
         LIMIT ?1 OFFSET ?2",
    )).map_err(db_error)?;
    let mut rows = statement
        .query(rusqlite::params![
            ENTRIES_PER_PAGE + 1,
            i64::from(index) * ENTRIES_PER_PAGE,
            deleted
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
fn revision_event(connection: &Connection, event_id: &str, revision_id: &str) -> Result<Event> {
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
    event.validate()?;
    Ok(event)
}

fn entry_revision(
    connection: &Connection,
    event_id: &str,
    revision_id: &str,
    transfer: bool,
) -> Result<Event> {
    let event = revision_event(connection, event_id, revision_id)?;
    let allowed = match event.kind {
        EventKind::Transfer => transfer,
        EventKind::Income | EventKind::Expense => !transfer,
        EventKind::Refund => !transfer && matches!(book_version(connection)?, 1..=4),
        _ => false,
    };
    if !allowed {
        return Err(CoreError::new(
            "invalid_entry_kind",
            "原流水类型与操作不一致",
        ));
    }
    Ok(event)
}

// 删除修订本身不携带账务内容。只沿同一事件的直接前身恢复，所选版本由 apply_write 在重放检查后核对。
fn deleted_event(
    tx: &Connection,
    event_id: &str,
    deleted_id: &str,
    transfer: bool,
) -> Result<Event> {
    valid_id(deleted_id)?;
    let eligibility = manual_deletion(book_version(tx)?)?;
    let predecessor: String = tx
        .query_row(
            &format!(
                "SELECT cur.predecessor FROM revisions cur
                  WHERE cur.id=?1 AND cur.event_id=?2 AND cur.payload IS NULL
                    AND cur.predecessor IS NOT NULL AND {eligibility}"
            ),
            [deleted_id, event_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?
        .ok_or_else(|| CoreError::new("stale_revision", "请重新核对已删除流水"))?;
    entry_revision(tx, event_id, &predecessor, transfer)
}

impl TransferChange {
    fn into_write(self, tx: &Connection, identity: WriteIdentity, sequence: i64) -> Result<Write> {
        if !matches!(book_version(tx)?, 1..=4) {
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
                let event = deleted_event(tx, &identity.event_id, &previous_revision_id, true)?;
                (Some(event), Some(previous_revision_id))
            }
        };
        let mut write = identity.write(event, previous);
        // 确认时核对双方余额所在的读点。apply_write 优先按原意图处理丢答复重放。
        write.expected_sequence = Some(sequence);
        Ok(write)
    }
}

fn operation_recorded(connection: &Connection, id: &str) -> Result<bool> {
    connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM outbox WHERE operation_id=?1)",
            [id],
            |row| row.get(0),
        )
        .map_err(db_error)
}

fn checked_name(name: &str) -> Result<&str> {
    let name = name.trim();
    if name.is_empty() || name.contains('\0') {
        return Err(CoreError::new("invalid_name", "请输入有效的名称"));
    }
    Ok(name)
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

    pub(crate) fn entry_page(
        &self,
        index: u32,
        sequence: i64,
        list: EntryList,
    ) -> Result<EntryPage> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        let page = read_entries(&tx, index, Some(sequence), book_version(&tx)?, list)?;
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
            "SELECT id,kind,name,archived,NULL FROM categories WHERE kind='expense' ORDER BY id LIMIT 257",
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

    pub(crate) fn month_category_page(
        &self,
        month: String,
        category_id: String,
        index: u32,
        sequence: i64,
    ) -> Result<MonthCategoryPage> {
        valid_id(&category_id)?;
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        if !matches!(book_version(&tx)?, 1..=4) {
            return Err(CoreError::new(
                "invalid_entry_kind",
                "仅普通账簿可查看支出分类明细",
            ));
        }
        let current = super::read_sequence(&tx)?;
        if current != sequence {
            return Err(CoreError::new(
                "stale_month_category_page",
                "账务已变化，请重新打开账簿核对分类明细",
            ));
        }
        let category_name: String = tx
            .query_row(
                "SELECT name FROM categories WHERE id=?1 AND kind='expense'",
                [&category_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?
            .ok_or_else(|| CoreError::new("invalid_category_detail", "支出分类不存在"))?;
        let mut projection = read_snapshot(&tx, std::slice::from_ref(&month))?.projection;
        let report = projection
            .monthly_reports
            .remove(&month)
            .ok_or_else(|| CoreError::new("invalid_report", "未能取得所选业务月份的汇总"))?;
        let mut statement = tx
            .prepare(
                "SELECT s.event_id,s.revision_id,r.payload,a.id,c.id
                 FROM selected s
                 JOIN revisions cur ON cur.id=s.revision_id AND cur.event_id=s.event_id
                 JOIN revisions r ON r.id=cur.id AND r.event_id=s.event_id
                 LEFT JOIN accounts a ON a.id=json_extract(r.payload,'$.accountId')
                 LEFT JOIN categories c ON c.id=json_extract(r.payload,'$.categoryId')
                 WHERE cur.payload IS NOT NULL
                   AND json_extract(r.payload,'$.kind') IN ('expense','refund')
                   AND json_extract(r.payload,'$.businessDate') LIKE ?1
                   AND json_extract(r.payload,'$.categoryId')=?2
                 ORDER BY json_extract(r.payload,'$.businessDate') DESC,s.event_id DESC
                 LIMIT ?3 OFFSET ?4",
            )
            .map_err(db_error)?;
        let mut rows = statement
            .query(rusqlite::params![
                format!("{month}%"),
                &category_id,
                ENTRIES_PER_PAGE + 1,
                i64::from(index) * ENTRIES_PER_PAGE,
            ])
            .map_err(db_error)?;
        let mut recent_entries = Vec::new();
        while let Some(row) = rows.next().map_err(db_error)? {
            let payload: String = row.get(2).map_err(db_error)?;
            let event: Event = serde_json::from_str(&payload)
                .map_err(|_| CoreError::new("corrupt_fact", "账务事实无法解释"))?;
            event.validate()?;
            if !matches!(event.kind, EventKind::Expense | EventKind::Refund) {
                return Err(CoreError::new("corrupt_fact", "分类明细包含无效流水"));
            }
            let account_id = row
                .get::<_, Option<String>>(3)
                .map_err(db_error)?
                .ok_or_else(|| CoreError::new("missing_account", "无法解释流水的原账户"))?;
            let row_category = row
                .get::<_, Option<String>>(4)
                .map_err(db_error)?
                .ok_or_else(|| CoreError::new("missing_category", "无法解释流水的原分类"))?;
            recent_entries.push(LocalEntry {
                id: row.get(0).map_err(db_error)?,
                revision_id: row.get(1).map_err(db_error)?,
                kind: event.kind,
                business_date: event.business_date,
                references: EntryReferences::Classified {
                    account_id,
                    category_id: row_category,
                },
                amount_minor: event.amount_minor,
            });
        }
        if index > 0 && recent_entries.is_empty() {
            return Err(CoreError::new(
                "invalid_month_category_page",
                "分类明细页超出范围",
            ));
        }
        let has_more = recent_entries.len() > ENTRIES_PER_PAGE as usize;
        recent_entries.truncate(ENTRIES_PER_PAGE as usize);
        let net_expense_minor = report
            .expense_categories_minor
            .get(&category_id)
            .cloned()
            .unwrap_or_else(|| "0".into());
        drop(rows);
        drop(statement);
        tx.commit().map_err(db_error)?;
        Ok(MonthCategoryPage {
            month,
            category_id,
            category_name,
            net_expense_minor,
            sequence,
            page_index: index,
            has_more,
            recent_entries,
        })
    }

    pub(crate) fn local_save_committed(&self, mut receipt: [u8; 32]) -> Result<bool> {
        if let Some(target) = ReferenceTarget::from_receipt(receipt[0]) {
            return target.committed(&self.connection, &receipt);
        }
        let category = receipt[0] & 0x80 != 0;
        receipt[0] &= 0x7f;
        let id = std::str::from_utf8(&receipt)
            .map_err(|_| CoreError::new("invalid_save_receipt", "无法核对上次保存"))?;
        valid_id(id)?;
        if !category {
            return operation_recorded(&self.connection, id);
        }
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM categories WHERE id=?1)",
                [id],
                |row| row.get(0),
            )
            .map_err(db_error)
    }

    pub(crate) fn save_local(
        &mut self,
        command: LedgerCommand,
        before_commit: impl FnOnce(SaveAttempt) -> Result<()>,
    ) -> Result<BookView> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let attempt = match command {
            LedgerCommand::ChangeReference {
                target,
                sequence,
                original,
                change,
            } => {
                let updated = target.change(&tx, sequence, original, change)?;
                SaveAttempt::Reference(target.receipt(&updated))
            }
            LedgerCommand::ReviseOpening { identity, preview } => {
                let write = preview.into_write(&tx, identity)?;
                apply_write(&tx, &write, &mut |_| Ok(()))?;
                SaveAttempt::Operation(write.operation_id)
            }
            LedgerCommand::Adjustment { identity, preview } => {
                let write = preview.into_write(&tx, identity)?;
                apply_write(&tx, &write, &mut |_| Ok(()))?;
                SaveAttempt::Operation(write.operation_id)
            }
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
                let existed = ReferenceTarget::Account.already_created(
                    &tx,
                    &id,
                    &account_kind,
                    name,
                    None,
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
                SaveAttempt::Operation(write.operation_id)
            }
            LedgerCommand::Category {
                id,
                category_kind,
                name,
                parent_id,
            } => {
                let name = checked_name(&name)?;
                if !ReferenceTarget::Category.already_created(
                    &tx,
                    &id,
                    &category_kind,
                    name,
                    parent_id.as_deref(),
                )? {
                    insert_category(&tx, &id, &category_kind, name, parent_id.as_deref())?;
                }
                SaveAttempt::Category(id)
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
                        Direction::Refund if matches!(book_version(&tx)?, 1..=4) => {
                            EventKind::Refund
                        }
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
                SaveAttempt::Operation(write.operation_id)
            }
            LedgerCommand::Transfer {
                identity,
                sequence,
                change,
            } => {
                let write = change.into_write(&tx, identity, sequence)?;
                apply_write(&tx, &write, &mut |_| Ok(()))?;
                SaveAttempt::Operation(write.operation_id)
            }
            LedgerCommand::DeleteEntry {
                identity,
                previous_revision_id,
            } => {
                entry_revision(&tx, &identity.event_id, &previous_revision_id, false)?;
                let write = identity.write(None, Some(previous_revision_id));
                apply_write(&tx, &write, &mut |_| Ok(()))?;
                SaveAttempt::Operation(write.operation_id)
            }
            LedgerCommand::RestoreEntry {
                identity,
                previous_revision_id,
                sequence,
            } => {
                let event = deleted_event(&tx, &identity.event_id, &previous_revision_id, false)?;
                let mut write = identity.write(Some(event), Some(previous_revision_id));
                write.expected_sequence = Some(sequence);
                apply_write(&tx, &write, &mut |_| Ok(()))?;
                SaveAttempt::Operation(write.operation_id)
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
                SaveAttempt::Operation(write.operation_id)
            }
        };
        let book = read_book(&tx)?;
        super::snapshot_store::materialized::check_local_save(&tx)?;
        before_commit(attempt)?;
        tx.commit().map_err(db_error)?;
        Ok(book)
    }
}

#[cfg(test)]
#[path = "store_local_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "store_opening_tests.rs"]
mod opening_tests;

#[cfg(test)]
#[path = "category_hierarchy_tests.rs"]
mod category_hierarchy_tests;
#[cfg(test)]
#[path = "store_reference_tests.rs"]
mod reference_tests;
