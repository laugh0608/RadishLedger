use super::{
    Store, Write, WriteIdentity, adjustment, book_version, db_error, operation_recorded,
    revision_event, valid_id,
};
use crate::domain::{EventKind, minor, parse_yuan, project_balances};
use crate::store::{Snapshot, read_sequence, read_snapshot_with};
use crate::{CoreError, Result};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Opening {
    event_id: String,
    revision_id: String,
    business_date: String,
    amount_minor: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpeningInput {
    account_id: String,
    sequence: i64,
    amount_yuan: String,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpeningPreview {
    account_id: String,
    sequence: i64,
    original: Opening,
    observed_balance_minor: String,
    amount_minor: String,
    resulting_balance_minor: String,
}

// 旧账簿可能缺少期初或有多笔期初。全部参与余额投影，但只允许修改唯一的有效期初。
pub(super) fn snapshot(connection: &Connection) -> Result<(Snapshot, BTreeMap<String, Opening>)> {
    let mut items = BTreeMap::new();
    let snapshot = read_snapshot_with(connection, &[], |id, revision, event| {
        if event.kind == EventKind::Opening
            && let Some(account) = &event.account_id
        {
            items
                .entry(account.clone())
                .and_modify(|item| *item = None)
                .or_insert_with(|| {
                    Some(Opening {
                        event_id: id.to_owned(),
                        revision_id: revision.to_owned(),
                        business_date: event.business_date.clone(),
                        amount_minor: event.amount_minor.clone(),
                    })
                });
        }
    })?;
    Ok((
        snapshot,
        items
            .into_iter()
            .filter_map(|(id, item)| item.map(|item| (id, item)))
            .collect(),
    ))
}

fn supported(tx: &Connection) -> Result<()> {
    if !matches!(book_version(tx)?, 1..=3) {
        return Err(CoreError::new(
            "invalid_entry_kind",
            "修改期初仅支持普通账簿",
        ));
    }
    Ok(())
}

fn revised_balance(observed: &str, original: &Opening, amount: i64) -> Result<i128> {
    Ok(
        i128::from(minor(observed)?) - i128::from(minor(&original.amount_minor)?)
            + i128::from(amount),
    )
}

fn preview(tx: &Connection, account: &str, sequence: i64, amount: i64) -> Result<OpeningPreview> {
    valid_id(account)?;
    if read_sequence(tx)? != sequence {
        return Err(CoreError::new("stale_observation", "期初修改预览已过期"));
    }
    let (snapshot, mut openings) = snapshot(tx)?;
    if snapshot.archived_account_ids.contains(account) {
        return Err(CoreError::new("archived_reference", "账户已归档"));
    }
    let mut balances = snapshot.projection.balances_minor;
    let observed = balances
        .remove(account)
        .ok_or_else(|| CoreError::new("missing_account", "账户不存在"))?;
    let original = openings
        .remove(account)
        .ok_or_else(|| CoreError::new("opening_unavailable", "无法确定唯一有效的期初记录"))?;
    adjustment::check_candidates(tx, account)?;
    // 与保存共用投影的范围检查，含跨账户资产、负债、净资产。中间差额允许超出 i64。
    let mut totals = balances
        .into_iter()
        .map(|(id, value)| Ok((id, i128::from(minor(&value)?))))
        .collect::<Result<BTreeMap<_, _>>>()?;
    totals.insert(
        account.to_owned(),
        revised_balance(&observed, &original, amount)?,
    );
    let result = project_balances(totals, BTreeMap::new())?;
    Ok(OpeningPreview {
        account_id: account.to_owned(),
        sequence,
        original,
        observed_balance_minor: observed,
        amount_minor: amount.to_string(),
        resulting_balance_minor: result.balances_minor[account].clone(),
    })
}

impl Store {
    pub(crate) fn preview_opening(&self, input: OpeningInput) -> Result<OpeningPreview> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        supported(&tx)?;
        let result = preview(
            &tx,
            &input.account_id,
            input.sequence,
            parse_yuan(&input.amount_yuan, true)?,
        )?;
        tx.commit().map_err(db_error)?;
        Ok(result)
    }
}

impl OpeningPreview {
    pub(super) fn into_write(self, tx: &Connection, identity: WriteIdentity) -> Result<Write> {
        supported(tx)?;
        let invalid = || CoreError::new("invalid_opening", "期初与预览不一致，请重新核对");
        let prior = &self.original;
        let mut event = revision_event(tx, &identity.event_id, &prior.revision_id)?;
        if event.kind != EventKind::Opening
            || identity.event_id != prior.event_id
            || event.account_id.as_ref() != Some(&self.account_id)
            || event.business_date != prior.business_date
            || event.amount_minor != prior.amount_minor
        {
            return Err(invalid());
        }
        let amount = minor(&self.amount_minor)?;
        if self.amount_minor == prior.amount_minor {
            return Err(CoreError::new("no_opening_change", "期初金额未变化"));
        }
        // 只对新操作重算当前预览。丢答复重放必须按原修订构造意图，交给 apply_write 逐字核对。
        let recorded = operation_recorded(tx, &identity.operation_id)?;
        if !recorded && preview(tx, &self.account_id, self.sequence, amount)? != self {
            return Err(invalid());
        }
        if recorded
            && revised_balance(&self.observed_balance_minor, prior, amount)?
                != i128::from(minor(&self.resulting_balance_minor)?)
        {
            return Err(invalid());
        }
        event.amount_minor = self.amount_minor;
        let mut write = identity.write(Some(event), Some(self.original.revision_id));
        write.expected_sequence = Some(self.sequence);
        write.observed_balance_minor = Some(self.observed_balance_minor);
        Ok(write)
    }
}
