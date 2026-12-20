use super::{Store, Write, WriteIdentity, book_version, db_error, read_snapshot, valid_id};
use crate::domain::{Event, EventKind, minor, parse_yuan, validate_date};
use crate::{CoreError, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdjustmentInput {
    account_id: String,
    sequence: i64,
    target_yuan: String,
    business_date: String,
    reason: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Adjustment {
    account_id: String,
    sequence: i64,
    observed_balance_minor: String,
    target_balance_minor: String,
    delta_minor: String,
    business_date: String,
    reason: String,
}

fn supported(connection: &Connection) -> Result<()> {
    if !matches!(book_version(connection)?, 2..=4) {
        return Err(CoreError::new(
            "adjustment_unavailable",
            "对账原因仅能保存在普通账簿版本 2 和 3 中",
        ));
    }
    Ok(())
}

fn validate_reason(reason: &str) -> Result<()> {
    if reason.is_empty()
        || reason.len() > 512
        || reason.trim() != reason
        || reason.contains(char::is_control)
    {
        return Err(CoreError::new(
            "invalid_reason",
            "请输入单行对账原因，最多 512 个 UTF-8 字节",
        ));
    }
    Ok(())
}

// 不让尚未解决的账户变动被一笔新的差额掩盖。候选与当前所选版本可能涉及不同账户。
pub(in crate::store) fn check_candidates(connection: &Connection, account: &str) -> Result<()> {
    let pending: bool = connection
        .query_row(
            "SELECT EXISTS(
            SELECT 1 FROM candidates c JOIN selected s ON s.event_id=c.event_id
            JOIN revisions r ON r.id IN (s.revision_id,c.revision_id)
            WHERE ?1 IN (json_extract(r.payload,'$.accountId'),
                         json_extract(r.payload,'$.fromAccountId'),
                         json_extract(r.payload,'$.toAccountId')))",
            [account],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if pending {
        return Err(CoreError::new(
            "adjustment_conflict",
            "账户存在未解决的流水冲突，请先核对",
        ));
    }
    Ok(())
}

impl Store {
    pub(crate) fn preview_adjustment(&self, input: AdjustmentInput) -> Result<Adjustment> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        supported(&tx)?;
        valid_id(&input.account_id)?;
        if super::super::read_sequence(&tx)? != input.sequence {
            return Err(CoreError::new("stale_observation", "对账观察已过期"));
        }
        validate_date(&input.business_date)?;
        let reason = input.reason.trim();
        validate_reason(reason)?;
        let target = parse_yuan(&input.target_yuan, true)?;
        let mut snapshot = read_snapshot(&tx, &[])?;
        if snapshot.archived_account_ids.contains(&input.account_id) {
            return Err(CoreError::new("archived_reference", "对账账户已归档"));
        }
        let observed = snapshot
            .projection
            .balances_minor
            .remove(&input.account_id)
            .ok_or_else(|| CoreError::new("missing_account", "对账账户不存在"))?;
        check_candidates(&tx, &input.account_id)?;
        let delta = target
            .checked_sub(minor(&observed)?)
            .ok_or_else(|| CoreError::new("out_of_range", "对账差额超出范围"))?;
        tx.commit().map_err(db_error)?;
        Ok(Adjustment {
            account_id: input.account_id,
            sequence: input.sequence,
            observed_balance_minor: observed,
            target_balance_minor: target.to_string(),
            delta_minor: delta.to_string(),
            business_date: input.business_date,
            reason: reason.to_owned(),
        })
    }
}

impl Adjustment {
    pub(super) fn into_write(self, tx: &Connection, identity: WriteIdentity) -> Result<Write> {
        supported(tx)?;
        valid_id(&self.account_id)?;
        validate_reason(&self.reason)?;
        if minor(&self.delta_minor)? == 0 {
            return Err(CoreError::new("no_adjustment", "余额一致，无需调整"));
        }
        let event = Event {
            kind: EventKind::Adjustment,
            account_id: Some(self.account_id),
            category_id: None,
            from_account_id: None,
            to_account_id: None,
            amount_minor: self.delta_minor,
            business_date: self.business_date,
            note: self.reason,
        };
        // 复用 apply_write，先处理同一操作重放，再核对观察序号、余额与固定差额。
        let mut write = identity.write(Some(event), None);
        write.expected_sequence = Some(self.sequence);
        write.observed_balance_minor = Some(self.observed_balance_minor);
        write.target_balance_minor = Some(self.target_balance_minor);
        Ok(write)
    }
}

// 按每个账户最后一次有效的本机对账展示目标。普通流水列表不混入调整。
pub(super) fn latest(
    connection: &Connection,
    version: i64,
) -> Result<Option<BTreeMap<String, Adjustment>>> {
    if !matches!(version, 2..=4) {
        return Ok(None);
    }
    let mut statement = connection
        .prepare(
            "SELECT o.intent,r.payload,r.event_id,r.id FROM selected s JOIN revisions r ON r.id=s.revision_id
         JOIN outbox o ON o.revision_id=r.id WHERE json_extract(r.payload,'$.kind')='adjustment'
         ORDER BY json_extract(o.intent,'$.expectedSequence') DESC",
        )
        .map_err(db_error)?;
    let corrupt = || CoreError::new("corrupt_fact", "对账记录无法解释");
    let mut records = BTreeMap::new();
    let mut rows = statement.query([]).map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        let intent: String = row.get(0).map_err(db_error)?;
        let write: Write = serde_json::from_str(&intent).map_err(|_| corrupt())?;
        let payload: String = row.get(1).map_err(db_error)?;
        let event: Event = serde_json::from_str(&payload).map_err(|_| corrupt())?;
        let observed = write.observed_balance_minor.ok_or_else(corrupt)?;
        let target = write.target_balance_minor.ok_or_else(corrupt)?;
        if write.revision_id != row.get::<_, String>(3).map_err(db_error)?
            || write.event_id != row.get::<_, String>(2).map_err(db_error)?
            || write.event.as_ref() != Some(&event)
            || minor(&target)?.checked_sub(minor(&observed)?) != Some(event.validate()?)
        {
            return Err(corrupt());
        }
        let account = event.account_id.ok_or_else(corrupt)?;
        if records.contains_key(&account) {
            continue;
        }
        records.insert(
            account.clone(),
            Adjustment {
                account_id: account,
                sequence: write.expected_sequence.ok_or_else(corrupt)?,
                observed_balance_minor: observed,
                target_balance_minor: target,
                delta_minor: event.amount_minor,
                business_date: event.business_date,
                reason: event.note,
            },
        );
    }
    Ok(Some(records))
}
