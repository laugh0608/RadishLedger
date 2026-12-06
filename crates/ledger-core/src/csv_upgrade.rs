//! 普通账簿的显式升级。活动身份与归档由 bootstrap 验证，布局与事实在写事务内重检。
use super::*;
use crate::archive_container::OpenedArchive;
use crate::logical_snapshot::{self, Facts, Limits, MAX_BYTES, MAX_ROWS};
use sha2::{Digest, Sha256};

fn layout_error() -> CoreError {
    CoreError::new("csv_upgrade_layout", "普通账簿布局与已知版本不符，升级停止")
}

fn check_layout(tx: &Transaction<'_>, version: i64) -> Result<()> {
    // 只接受当前建库入口实际产生的 DDL，包括约束。额外的索引、触发器和视图也须拒绝。
    let mut expected: BTreeSet<_> = [LEDGER_SCHEMA, BOOTSTRAP_SCHEMA]
        .into_iter()
        .chain((version == 2).then_some(TASK_SCHEMA))
        .chain((version == 2).then_some(SOURCE_SCHEMA))
        .flat_map(|schema| schema.split(';').map(str::trim))
        .filter(|sql| sql.starts_with("CREATE "))
        .collect();
    let mut statement = tx
        .prepare("SELECT sql FROM main.sqlite_schema WHERE sql IS NOT NULL")
        .map_err(db_error)?;
    let mut rows = statement.query([]).map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        let sql = row
            .get_ref(0)
            .map_err(db_error)?
            .as_str()
            .map_err(|_| layout_error())?;
        if !expected.remove(sql) {
            return Err(layout_error());
        }
    }
    if !expected.is_empty() {
        return Err(layout_error());
    }
    Ok(())
}

fn facts_digest(facts: &Facts, cancel: &AtomicBool) -> Result<[u8; 32]> {
    let bytes = Zeroizing::new(logical_snapshot::encode_contents(facts, MAX_BYTES, cancel)?);
    Ok(Sha256::digest(bytes.as_slice()).into())
}

impl Store {
    /// 已提交但未收到回执时，通过普通解锁查询持久状态，无需再次取得备份文件。
    pub(crate) fn local_csv_storage(&self) -> Result<(i64, Option<String>)> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        let version: i64 = tx
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(db_error)?;
        let id = match version {
            2 => {
                check_layout(&tx, version)?;
                Some(target(&tx)?)
            }
            3 => Some(target(&tx)?),
            _ => None,
        };
        tx.commit().map_err(db_error)?;
        Ok((version, id))
    }

    pub(crate) fn upgrade_csv_storage(
        &mut self,
        vault: &str,
        device: &str,
        backup: &OpenedArchive,
        cancel: &AtomicBool,
        before_commit: impl FnOnce() -> Result<()>,
    ) -> Result<String> {
        logical_snapshot::cancelled(cancel)?;
        let saved = &backup.contents().facts;
        if saved.source_schema != 1 {
            return Err(CoreError::new(
                "csv_upgrade_backup",
                "升级需要普通账簿版本 1 的完整归档",
            ));
        }
        let expected = facts_digest(saved, cancel)?;
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let version: i64 = tx
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(db_error)?;
        if !matches!(version, 1 | 2) {
            return Err(CoreError::new(
                "unsupported_schema",
                "仅支持普通账簿从版本 1 升到 2",
            ));
        }
        check_layout(&tx, version)?;
        Self::verify_bootstrap_on(&tx, vault, device)?;
        let fixture: bool = tx
            .query_row("SELECT EXISTS(SELECT 1 FROM bootstrap_fixture)", [], |r| {
                r.get(0)
            })
            .map_err(db_error)?;
        if fixture {
            return Err(CoreError::new("fixture_read_only", "固定验收账簿仅供查看"));
        }
        if version == 2 {
            return target(&tx);
        }

        let current = Self::snapshot_in_transaction(
            &tx,
            Limits {
                rows: MAX_ROWS,
                bytes: MAX_BYTES,
            },
            &[],
            cancel,
            |_| Ok(()),
        )?;
        if facts_digest(&current.contents().facts, cancel)? != expected {
            return Err(CoreError::new(
                "csv_upgrade_backup",
                "备份与当前账务事实不同，请重新备份并核对",
            ));
        }
        let id = install_csv_schema(&tx)?;
        before_commit()?;
        logical_snapshot::cancelled(cancel)?;
        tx.commit().map_err(|error| CoreError {
            code: "csv_upgrade_uncertain",
            message: "升级提交结果待核对，请重新解锁原账簿查看版本和导入目标",
            ..db_error(error)
        })?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive_container::{self, CANDIDATE_LIMITS};
    use std::sync::atomic::Ordering;

    #[test]
    fn csv_upgrade_checks_layout_identity_cancellation_and_atomic_visibility() {
        let _guard = crate::crypto::KDF_TESTS.lock().unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ledger.db");
        let key = DbKey::random().unwrap();
        let mut store = Store::create(&path, &key).unwrap();
        let vault = crate::random_id().unwrap();
        let device = crate::random_id().unwrap();
        store.bind_bootstrap(&vault, &device).unwrap();
        let cancel = AtomicBool::new(false);
        let snapshot = store
            .logical_snapshot(
                Limits {
                    rows: MAX_ROWS,
                    bytes: MAX_BYTES,
                },
                &[],
                &cancel,
            )
            .unwrap();
        let password = b"public synthetic upgrade test";
        let sealed =
            archive_container::seal(&snapshot, password, CANDIDATE_LIMITS, &cancel).unwrap();
        let backup =
            archive_container::open(sealed.as_bytes(), password, CANDIDATE_LIMITS, &cancel)
                .unwrap();

        let upgrade = |store: &mut Store| {
            store.upgrade_csv_storage(&vault, &device, &backup, &cancel, || Ok(()))
        };
        assert!(Store::open_readonly(&path, &DbKey::random().unwrap()).is_err());
        assert_eq!(
            store
                .upgrade_csv_storage(&device, &vault, &backup, &cancel, || Ok(()))
                .unwrap_err()
                .code,
            "identity_mismatch"
        );
        for (change, restore, code) in [
            (
                "CREATE TRIGGER extra AFTER UPDATE ON metadata BEGIN SELECT 1; END",
                "DROP TRIGGER extra",
                "csv_upgrade_layout",
            ),
            (
                "CREATE TABLE csv_tasks(id TEXT)",
                "DROP TABLE csv_tasks",
                "csv_upgrade_layout",
            ),
            (
                "INSERT INTO bootstrap_fixture VALUES(1,'synthetic')",
                "DELETE FROM bootstrap_fixture",
                "fixture_read_only",
            ),
            (
                "PRAGMA user_version=3",
                "PRAGMA user_version=1",
                "unsupported_schema",
            ),
            (
                "PRAGMA user_version=47",
                "PRAGMA user_version=1",
                "unsupported_schema",
            ),
        ] {
            store.connection.execute_batch(change).unwrap();
            let before = store.schema_version().unwrap();
            assert_eq!(upgrade(&mut store).unwrap_err().code, code);
            assert_eq!(store.schema_version().unwrap(), before);
            store.connection.execute_batch(restore).unwrap();
        }

        // 第二连接在建表完成但提交前只见 v1。取消后的重开也没有任何部分 CSV 表。
        let check_old = || {
            let other = Store::open_readonly(&path, &key).unwrap();
            assert_eq!(other.schema_version().unwrap(), 1);
            let count: i64 = other
                .connection
                .query_row(
                    "SELECT count(*) FROM sqlite_schema WHERE name GLOB 'csv_*'",
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(count, 0);
        };
        let result = store.upgrade_csv_storage(&vault, &device, &backup, &cancel, || {
            check_old();
            cancel.store(true, Ordering::Relaxed);
            Ok(())
        });
        assert_eq!(result.unwrap_err().code, "cancelled");
        check_old();
        cancel.store(false, Ordering::Relaxed);
        let id = upgrade(&mut store).unwrap();
        drop(store);
        let mut reopened = Store::open(&path, &key).unwrap();
        assert_eq!(target(&reopened.connection).unwrap(), id);
        assert_eq!(upgrade(&mut reopened).unwrap(), id);
        reopened
            .connection
            .execute_batch("DROP TABLE csv_batches")
            .unwrap();
        assert_eq!(
            upgrade(&mut reopened).unwrap_err().code,
            "csv_upgrade_layout"
        );
    }
}
