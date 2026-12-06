//! 已选恢复账簿的宿主升级。用原归档事实核对当前写事务，继承历史与来源索引原样保留。
use super::*;
use crate::archive_container::{
    CANDIDATE_LIMITS,
    restored::{OpenedRestored, RestoredWrites},
};

fn layout_error() -> CoreError {
    CoreError::new("csv_upgrade_layout", "已选账簿布局与登记版本不符，升级停止")
}

fn check_layout(connection: &Connection, upgraded: bool) -> Result<()> {
    // 让同一 SQLite 引擎对正式建表与 ALTER 语句进行规范化，只给内存库写入空表结构。
    let reference = Connection::open_in_memory().map_err(db_error)?;
    for ddl in [
        LEDGER_SCHEMA,
        BOOTSTRAP_SCHEMA,
        csv_store::SOURCE_SCHEMA,
        SCHEMA,
        CAPTURE_SCHEMA,
    ] {
        reference.execute_batch(ddl).map_err(db_error)?;
    }
    if upgraded {
        reference
            .execute_batch(csv_store::TASK_SCHEMA)
            .map_err(db_error)?;
    }
    let query = "SELECT sql FROM main.sqlite_schema WHERE sql IS NOT NULL ORDER BY type, name";
    let mut expected = reference.prepare(query).map_err(db_error)?;
    let mut actual = connection.prepare(query).map_err(db_error)?;
    let mut left = expected.query([]).map_err(db_error)?;
    let mut right = actual.query([]).map_err(db_error)?;
    loop {
        match (
            left.next().map_err(db_error)?,
            right.next().map_err(db_error)?,
        ) {
            (Some(a), Some(b))
                if a.get_ref(0).map_err(db_error)? == b.get_ref(0).map_err(db_error)? => {}
            (None, None) => return Ok(()),
            _ => return Err(layout_error()),
        }
    }
}

pub(crate) fn upgrade(
    store: &mut Store,
    opened: &OpenedRestored<RestoredWrites>,
    cancel: &AtomicBool,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<String> {
    cancelled(cancel)?;
    let backup = &opened.contents;
    let months = backup
        .verification
        .projection
        .monthly_reports
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    let expected = Sha256::digest(backup.encode(CANDIDATE_LIMITS, cancel)?);
    let tx = store
        .connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let layout = version(&tx)?;
    if !matches!(
        layout,
        CAPTURE_VERSION | RESTORED_VERSION | SELECTED_CSV_VERSION
    ) {
        return Err(CoreError::new(
            "unsupported_schema",
            "该布局不具备已选账簿升级所需的历史核对材料",
        ));
    }
    check_layout(&tx, layout == SELECTED_CSV_VERSION)?;
    let current =
        restored_snapshot::read_capture(&tx, &months, CANDIDATE_LIMITS, cancel, |_| Ok(()))?
            .into_writes()?;
    if Sha256::digest(current.encode(CANDIDATE_LIMITS, cancel)?) != expected {
        return Err(CoreError::new(
            "csv_upgrade_backup",
            "备份与已选账簿当前事实或历史不同，请重新备份并核对",
        ));
    }
    if layout == SELECTED_CSV_VERSION {
        return selected_csv_target(&tx);
    }
    let target = csv_store::install_csv_tasks(&tx)?;
    if current
        .facts
        .history
        .iter()
        .filter_map(|s| s.view().imports)
        .any(|i| i.source_target_id == target)
    {
        return Err(mismatch());
    }
    tx.pragma_update(None, "user_version", SELECTED_CSV_VERSION)
        .map_err(db_error)?;
    before_commit()?;
    cancelled(cancel)?;
    tx.commit().map_err(|error| CoreError {
        code: "csv_upgrade_uncertain",
        message: "升级提交结果待核对，请重开已选账簿查看布局和导入目标",
        ..db_error(error)
    })?;
    Ok(target)
}
