use crate::domain::{Event, EventKind, Projection, minor, project};
use crate::{CoreError, Result};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use zeroize::Zeroizing;

#[cfg(test)]
#[path = "store_file_tests.rs"]
mod file_tests;

#[cfg(unix)]
#[path = "store_boundary.rs"]
pub(crate) mod boundary;

#[cfg(all(test, unix))]
#[path = "store_pager_tests.rs"]
mod pager_tests;

#[path = "csv_store.rs"]
mod csv_store;
pub(crate) use csv_store::{CsvStorageUpgrade, ImportPoint};

#[path = "csv_undo_store.rs"]
mod csv_undo_store;

#[path = "snapshot_store.rs"]
pub(crate) mod snapshot_store;

#[path = "restore_store.rs"]
pub(crate) mod restore_store;

#[path = "store_local.rs"]
pub(crate) mod local_ledger;

pub struct DbKey(Zeroizing<[u8; 32]>);

impl DbKey {
    pub(crate) fn into_secret(self) -> Zeroizing<[u8; 32]> {
        self.0
    }

    pub(crate) fn from_secret(bytes: &[u8]) -> Result<Self> {
        Ok(Self(crate::crypto::secret(bytes)?))
    }
    // 公开合成材料，仅供 M0 跨进程故障实验；不是用户密钥或恢复方案。
    pub(crate) fn public_recovery_fixture() -> Self {
        Self(Zeroizing::new([0xA7; 32]))
    }

    pub fn random() -> Result<Self> {
        let mut bytes = Zeroizing::new([0_u8; 32]);
        getrandom::fill(bytes.as_mut())
            .map_err(|_| CoreError::new("random_unavailable", "系统随机源不可用"))?;
        Ok(Self(bytes))
    }
}

fn db_error(error: rusqlite::Error) -> CoreError {
    // SQL / 绑定值不进入错误通道；不泄露账务或解密材料。
    let mut result = CoreError::new("storage_error", "加密存储操作失败，原有数据保留");
    if let rusqlite::Error::SqliteFailure(code, _) = error {
        result.sqlite_code = Some(code.extended_code);
    }
    result
}

fn read_cipher_version(connection: &Connection) -> Result<String> {
    // SQLCipher 扩展不在 SQLite pragma_list 中；rusqlite 0.41 的名称校验会拒绝它。
    // 使用固定 SQL 直接读取，缺失、错误或空结果仍拒绝，不回退到普通 SQLite。
    let version: String = connection
        .query_row("PRAGMA cipher_version", [], |row| row.get(0))
        .map_err(db_error)?;
    if version.is_empty() {
        return Err(CoreError::new("cipher_unavailable", "实际构建未启用加密库"));
    }
    Ok(version)
}

pub struct Store {
    connection: Connection,
}

const LEDGER_SCHEMA: &str = "
    CREATE TABLE accounts (id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, archived INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE categories (id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, archived INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE revisions (id TEXT PRIMARY KEY, event_id TEXT NOT NULL, predecessor TEXT, payload TEXT);
    CREATE TABLE selected (event_id TEXT PRIMARY KEY, revision_id TEXT NOT NULL REFERENCES revisions(id));
    CREATE TABLE outbox (operation_id TEXT PRIMARY KEY, intent TEXT NOT NULL, revision_id TEXT NOT NULL REFERENCES revisions(id));
    CREATE TABLE candidates (revision_id TEXT PRIMARY KEY REFERENCES revisions(id), event_id TEXT NOT NULL);
    CREATE TABLE metadata (id INTEGER PRIMARY KEY CHECK(id = 1), sequence INTEGER NOT NULL CHECK(typeof(sequence)='integer' AND sequence >= 0));
    INSERT INTO metadata VALUES (1, 0);";

const LEDGER_SCHEMA_V4: &str = "
    CREATE TABLE accounts (id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, archived INTEGER NOT NULL DEFAULT 0);
    CREATE TABLE categories (id TEXT PRIMARY KEY, kind TEXT NOT NULL, name TEXT NOT NULL, archived INTEGER NOT NULL DEFAULT 0, parent_id TEXT);
    CREATE TABLE revisions (id TEXT PRIMARY KEY, event_id TEXT NOT NULL, predecessor TEXT, payload TEXT);
    CREATE TABLE selected (event_id TEXT PRIMARY KEY, revision_id TEXT NOT NULL REFERENCES revisions(id));
    CREATE TABLE outbox (operation_id TEXT PRIMARY KEY, intent TEXT NOT NULL, revision_id TEXT NOT NULL REFERENCES revisions(id));
    CREATE TABLE candidates (revision_id TEXT PRIMARY KEY REFERENCES revisions(id), event_id TEXT NOT NULL);
    CREATE TABLE metadata (id INTEGER PRIMARY KEY CHECK(id = 1), sequence INTEGER NOT NULL CHECK(typeof(sequence)='integer' AND sequence >= 0));
    INSERT INTO metadata VALUES (1, 0);";

const BOOTSTRAP_SCHEMA: &str = "CREATE TABLE bootstrap_identity (id INTEGER PRIMARY KEY CHECK(id=1), vault TEXT NOT NULL, device TEXT NOT NULL); CREATE TABLE bootstrap_fixture (id INTEGER PRIMARY KEY CHECK(id=1), digest TEXT NOT NULL);";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Write {
    pub operation_id: String,
    pub event_id: String,
    pub revision_id: String,
    pub previous_revision_id: Option<String>,
    pub event: Option<Event>,
    pub expected_sequence: Option<i64>,
    pub observed_balance_minor: Option<String>,
    pub target_balance_minor: Option<String>,
    pub resolve_candidates: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteEffect {
    Committed,
    Replayed,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    #[serde(flatten)]
    pub projection: Projection,
    pub active_event_ids: BTreeSet<String>,
    pub selected_revision_ids: BTreeMap<String, String>,
    pub deleted_event_ids: BTreeSet<String>,
    pub unresolved_candidate_revision_ids: BTreeSet<String>,
    pub archived_account_ids: BTreeSet<String>,
    pub archived_category_ids: BTreeSet<String>,
}

pub(crate) fn valid_id(id: &str) -> Result<()> {
    if id.len() != 32
        || !id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(CoreError::new("invalid_identity", "对象身份无效"));
    }
    Ok(())
}

impl Store {
    pub fn create(path: &Path, key: &DbKey) -> Result<Self> {
        // 仅创建全新实验 DB，不能把既有打不开的库当作空白覆盖。
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|_| CoreError::new("create_failed", "无法创建新的隔离账库"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|_| CoreError::new("permissions_failed", "账库文件权限设置失败"))?;
        }
        drop(file);
        let mut store = Self::connect(path, key, false)?;
        let tx = store
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        tx.execute_batch(LEDGER_SCHEMA).map_err(db_error)?;
        tx.pragma_update(None, "user_version", 1)
            .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        Ok(store)
    }

    pub fn open(path: &Path, key: &DbKey) -> Result<Self> {
        Self::open_mode(path, key, false)
    }

    pub(crate) fn open_readonly(path: &Path, key: &DbKey) -> Result<Self> {
        Self::open_mode(path, key, true)
    }

    fn open_mode(path: &Path, key: &DbKey, readonly: bool) -> Result<Self> {
        if !path.is_file() {
            return Err(CoreError::new("missing_database", "原账库文件不存在"));
        }
        let store = Self::connect(path, key, readonly)?;
        let version = store.schema_version()?;
        if !matches!(version, 1..=4) {
            return Err(CoreError::new("unsupported_schema", "实验账库版本不兼容"));
        }
        validate_category_layout(&store.connection, version)?;
        Ok(store)
    }

    pub(crate) fn schema_version(&self) -> Result<i64> {
        self.connection
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(db_error)
    }

    fn connect(path: &Path, key: &DbKey, readonly: bool) -> Result<Self> {
        let flags = if readonly {
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
        };
        let connection = Connection::open_with_flags(path, flags).map_err(db_error)?;
        Self::configure(connection, key, readonly)
    }

    fn configure(connection: Connection, key: &DbKey, readonly: bool) -> Result<Self> {
        // SAFETY: 连接归本函数所有；32 字节密钥仅在调用期间借用，不通过 SQL / 日志传递。
        let status =
            unsafe { rusqlite::ffi::sqlite3_key(connection.handle(), key.0.as_ptr().cast(), 32) };
        if status != rusqlite::ffi::SQLITE_OK {
            return Err(CoreError::new("key_failed", "本机密钥不可用"));
        }
        read_cipher_version(&connection)?;
        connection
            .execute_batch(
                "PRAGMA foreign_keys=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;",
            )
            .map_err(db_error)?;
        if !readonly {
            connection
                .execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")
                .map_err(db_error)?;
        }
        connection
            .busy_timeout(std::time::Duration::from_secs(2))
            .map_err(db_error)?;
        Ok(Self { connection })
    }

    pub(crate) fn bind_bootstrap(&self, vault: &str, device: &str) -> Result<()> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        Self::insert_bootstrap(&tx, vault, device)?;
        tx.commit().map_err(db_error)
    }

    fn insert_bootstrap(tx: &Transaction<'_>, vault: &str, device: &str) -> Result<()> {
        tx.execute_batch(BOOTSTRAP_SCHEMA).map_err(db_error)?;
        tx.execute(
            "INSERT INTO bootstrap_identity VALUES (1, ?1, ?2)",
            params![vault, device],
        )
        .map_err(db_error)?;
        Ok(())
    }

    pub(crate) fn verify_bootstrap(&self, vault: &str, device: &str) -> Result<()> {
        Self::verify_bootstrap_on(&self.connection, vault, device)
    }

    fn verify_bootstrap_on(connection: &Connection, vault: &str, device: &str) -> Result<()> {
        let identity: (String, String) = connection
            .query_row(
                "SELECT vault, device FROM bootstrap_identity WHERE id=1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(db_error)?;
        if identity != (vault.into(), device.into()) {
            return Err(CoreError::new(
                "identity_mismatch",
                "封装与原账库身份不一致",
            ));
        }
        Ok(())
    }

    pub(crate) fn content_digest(&self) -> Result<String> {
        use rusqlite::types::ValueRef;
        use sha2::{Digest, Sha256};
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        let mut digest = Sha256::new();
        // 固定内部表名；完整业务内容，而非只比较余额或行数。
        let mut tables = vec![
            ("accounts", "id"),
            ("categories", "id"),
            ("revisions", "id"),
            ("selected", "event_id"),
            ("outbox", "operation_id"),
            ("candidates", "revision_id"),
            ("metadata", "id"),
        ];
        let version: i64 = tx
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(db_error)?;
        if matches!(version, 2..=4) {
            tables.extend([
                ("csv_context", "id"),
                ("csv_tasks", "id"),
                ("csv_rows", "task_id,record"),
                ("csv_sources", "namespace,source_id"),
                ("csv_batches", "task_id,first_record"),
            ]);
        }
        if matches!(version, 3 | 4) {
            tables.extend([
                ("csv_undo_tasks", "id"),
                ("csv_undo_rows", "undo_id,ordinal"),
                ("csv_undo_batches", "undo_id,first_ordinal"),
            ]);
        }
        for (table, key) in tables {
            digest.update((table.len() as u64).to_be_bytes());
            digest.update(table.as_bytes());
            let mut statement = tx
                .prepare(&format!("SELECT * FROM {table} ORDER BY {key}"))
                .map_err(db_error)?;
            let count = statement.column_count();
            let mut rows = statement.query([]).map_err(db_error)?;
            while let Some(row) = rows.next().map_err(db_error)? {
                digest.update([0xff]);
                for column in 0..count {
                    match row.get_ref(column).map_err(db_error)? {
                        ValueRef::Null => digest.update([0]),
                        ValueRef::Integer(n) => {
                            digest.update([1]);
                            digest.update(n.to_be_bytes());
                        }
                        ValueRef::Text(bytes) => {
                            digest.update([2]);
                            digest.update((bytes.len() as u64).to_be_bytes());
                            digest.update(bytes);
                        }
                        ValueRef::Blob(bytes) if table == "csv_tasks" && column == 3 => {
                            digest.update([3]);
                            digest.update((bytes.len() as u64).to_be_bytes());
                            digest.update(bytes);
                        }
                        _ => {
                            return Err(CoreError::new(
                                "invalid_storage_type",
                                "账务内容存在非预期存储类型",
                            ));
                        }
                    }
                }
            }
            digest.update([0xfe]);
        }
        tx.commit().map_err(db_error)?;
        Ok(crate::crypto::hex(&digest.finalize()))
    }

    pub(crate) fn fixture_digest(&self) -> Result<Option<String>> {
        self.connection
            .query_row("SELECT digest FROM bootstrap_fixture WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(db_error)
    }

    pub(crate) fn save_fixture_digest(&self, digest: &str) -> Result<()> {
        self.connection
            .execute("INSERT INTO bootstrap_fixture VALUES (1, ?1)", [digest])
            .map_err(db_error)?;
        Ok(())
    }

    /// 仅重放本隔离合成账库内已提交的原意图，不生成新 operation identity。
    pub(crate) fn replay_fixture_outbox(&mut self) -> Result<()> {
        let writes = {
            let mut statement = self
                .connection
                .prepare("SELECT intent FROM outbox ORDER BY operation_id")
                .map_err(db_error)?;
            statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(db_error)?
                .map(|row| {
                    serde_json::from_str::<Write>(&row.map_err(db_error)?)
                        .map_err(|_| CoreError::new("corrupt_fact", "合成原意图无法解释"))
                })
                .collect::<Result<Vec<_>>>()?
        };
        for write in writes {
            if self.commit(&write)? != WriteEffect::Replayed {
                return Err(CoreError::new(
                    "fixture_mismatch",
                    "已提交的合成意图不应重复入队",
                ));
            }
        }
        Ok(())
    }

    pub fn cipher_version(&self) -> Result<String> {
        read_cipher_version(&self.connection)
    }

    pub(crate) fn verify_atomic_rejection(&mut self, write: &Write) -> Result<()> {
        // 仅由固定合成 probe 使用：在 selected / revisions 写入后真实拒绝 outbox。
        let before = serde_json::to_value(self.snapshot(&[])?)
            .map_err(|_| CoreError::new("encoding_error", "实验快照无法编码"))?;
        let count = self.outbox_count()?;
        let sequence = self.sequence()?;
        let revisions: i64 = self
            .connection
            .query_row("SELECT count(*) FROM revisions", [], |row| row.get(0))
            .map_err(db_error)?;
        self.connection.execute_batch("CREATE TRIGGER m0_reject_outbox BEFORE INSERT ON outbox BEGIN SELECT RAISE(ABORT, 'synthetic_outbox_failure'); END;").map_err(db_error)?;
        let result = self.commit(write);
        self.connection
            .execute_batch("DROP TRIGGER m0_reject_outbox;")
            .map_err(db_error)?;
        if result.err().and_then(|error| error.sqlite_code)
            != Some(rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER)
        {
            return Err(CoreError::new(
                "atomic_probe_failed",
                "未在预期持久化边界拒绝写入",
            ));
        }
        let after = serde_json::to_value(self.snapshot(&[])?)
            .map_err(|_| CoreError::new("encoding_error", "实验快照无法编码"))?;
        let after_revisions: i64 = self
            .connection
            .query_row("SELECT count(*) FROM revisions", [], |row| row.get(0))
            .map_err(db_error)?;
        if before != after
            || count != self.outbox_count()?
            || sequence != self.sequence()?
            || revisions != after_revisions
        {
            return Err(CoreError::new(
                "atomic_probe_failed",
                "事务拒绝后出现部分账务或队列",
            ));
        }
        Ok(())
    }

    pub fn add_account(&mut self, id: &str, kind: &str, name: &str) -> Result<()> {
        insert_account(&self.connection, id, kind, name)
    }

    pub fn add_category(&mut self, id: &str, kind: &str, name: &str) -> Result<()> {
        insert_category(&self.connection, id, kind, name, None)
    }

    pub fn add_category_with_parent(
        &mut self,
        id: &str,
        kind: &str,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<()> {
        insert_category(&self.connection, id, kind, name, parent_id)
    }

    /// 显式把普通 schema 1、2 或 3 账簿迁移到 schema 4。
    ///
    /// 由调用方选择迁移时机，打开旧账簿不会隐式改变其布局。
    pub fn upgrade_category_schema(&mut self) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let version: i64 = tx
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(db_error)?;
        match version {
            1 => {
                csv_store::install_csv_schema(&tx)?;
                tx.execute_batch(csv_undo_store::UNDO_SCHEMA)
                    .map_err(db_error)?;
            }
            2 => tx
                .execute_batch(csv_undo_store::UNDO_SCHEMA)
                .map_err(db_error)?,
            3 => {}
            4 => return Ok(()),
            _ => {
                return Err(CoreError::new(
                    "unsupported_schema",
                    "仅支持普通账簿从 schema 1、2 或 3 升级到 4",
                ));
            }
        }
        tx.execute_batch("ALTER TABLE categories ADD COLUMN parent_id TEXT;")
            .map_err(db_error)?;
        tx.pragma_update(None, "user_version", 4)
            .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    pub fn sequence(&self) -> Result<i64> {
        read_sequence(&self.connection)
    }

    pub fn outbox_count(&self) -> Result<usize> {
        let count: i64 = self
            .connection
            .query_row("SELECT count(*) FROM outbox", [], |row| row.get(0))
            .map_err(db_error)?;
        usize::try_from(count).map_err(|_| CoreError::new("corrupt_metadata", "队列数量无效"))
    }

    pub fn commit(&mut self, write: &Write) -> Result<WriteEffect> {
        self.commit_observed(write, |_| Ok(()))
    }

    // 同一只读快照核对全部 CSV 候选，复用正常提交的领域 / 引用检查。
    // sequence 只是预览证据，不授予稍后写入许可；确认发布时仍需重新校验。
    pub(crate) fn check_import_references(
        &self,
        events: &[&Event],
        check_cancelled: &mut impl FnMut() -> Result<()>,
    ) -> Result<(i64, Vec<Option<CoreError>>)> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        let sequence = tx
            .query_row("SELECT sequence FROM metadata WHERE id=1", [], |row| {
                row.get(0)
            })
            .map_err(db_error)?;
        let mut errors = Vec::with_capacity(events.len());
        for event in events {
            check_cancelled()?;
            let error = validate_references(&tx, event).err();
            if let Some(error) = &error
                && error.code == "storage_error"
            {
                return Err(error.clone());
            }
            errors.push(error);
        }
        check_cancelled()?;
        tx.commit().map_err(db_error)?;
        Ok((sequence, errors))
    }

    // 实验观测点与正常提交共用唯一事务路径；不提供第二套保存实现。
    pub(crate) fn commit_observed(
        &mut self,
        write: &Write,
        mut observe: impl FnMut(crate::validation::CommitPoint) -> Result<()>,
    ) -> Result<WriteEffect> {
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let effect = apply_write(&tx, write, &mut observe)?;
        if effect == WriteEffect::Replayed {
            return Ok(effect);
        }
        observe(crate::validation::CommitPoint::BeforeCommit)?;
        tx.commit().map_err(db_error)?;
        observe(crate::validation::CommitPoint::AfterCommit)?;
        Ok(effect)
    }

    pub fn receive_candidate(
        &mut self,
        event_id: &str,
        revision_id: &str,
        predecessor: &str,
        event: &Event,
    ) -> Result<()> {
        for id in [event_id, revision_id, predecessor] {
            valid_id(id)?;
        }
        let tx = self
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        validate_references(&tx, event)?;
        validate_note_schema(&tx, event)?;
        let parent: Option<String> = tx
            .query_row(
                "SELECT event_id FROM revisions WHERE id=?1",
                [predecessor],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?;
        if parent.as_deref() != Some(event_id) {
            return Err(CoreError::new("missing_predecessor", "候选前置修订不存在"));
        }
        let current: String = tx
            .query_row(
                "SELECT revision_id FROM selected WHERE event_id=?1",
                [event_id],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        if current == predecessor {
            return Err(CoreError::new("not_concurrent", "该修订不是并发候选"));
        }
        let payload = serde_json::to_string(event)
            .map_err(|_| CoreError::new("encoding_error", "候选无法编码"))?;
        tx.execute(
            "INSERT INTO revisions(id,event_id,predecessor,payload) VALUES (?1,?2,?3,?4)",
            params![revision_id, event_id, predecessor, payload],
        )
        .map_err(db_error)?;
        for id in [current.as_str(), revision_id] {
            tx.execute(
                "INSERT OR IGNORE INTO candidates(revision_id,event_id) VALUES (?1,?2)",
                params![id, event_id],
            )
            .map_err(db_error)?;
        }
        tx.execute("UPDATE metadata SET sequence=sequence+1 WHERE id=1", [])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    pub fn revision_event(&self, revision: &str) -> Result<Option<Event>> {
        let payload: Option<String> = self
            .connection
            .query_row(
                "SELECT payload FROM revisions WHERE id=?1",
                [revision],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        payload
            .map(|value| {
                serde_json::from_str(&value)
                    .map_err(|_| CoreError::new("corrupt_fact", "账务事实无法解释"))
            })
            .transpose()
    }

    pub(crate) fn validation_audit(&self) -> Result<crate::validation::Audit> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        let snapshot = read_snapshot(&tx, &[])?;
        let sequence = tx
            .query_row("SELECT sequence FROM metadata WHERE id=1", [], |r| r.get(0))
            .map_err(db_error)?;
        let revisions = tx
            .query_row("SELECT count(*) FROM revisions", [], |r| r.get(0))
            .map_err(db_error)?;
        let operations = {
            let mut stmt = tx
                .prepare("SELECT operation_id FROM outbox ORDER BY operation_id")
                .map_err(db_error)?;
            stmt.query_map([], |r| r.get(0))
                .map_err(db_error)?
                .collect::<std::result::Result<Vec<String>, _>>()
                .map_err(db_error)?
        };
        tx.commit().map_err(db_error)?;
        Ok(crate::validation::Audit {
            snapshot,
            sequence,
            revisions,
            operations,
        })
    }

    pub fn snapshot(&self, months: &[String]) -> Result<Snapshot> {
        let tx = self.connection.unchecked_transaction().map_err(db_error)?;
        let snapshot = read_snapshot(&tx, months)?;
        tx.commit().map_err(db_error)?;
        Ok(snapshot)
    }
}

fn insert_account(connection: &Connection, id: &str, kind: &str, name: &str) -> Result<()> {
    valid_id(id)?;
    if !matches!(kind, "cash" | "bank" | "wallet" | "credit_card") || name.len() > 256 {
        return Err(CoreError::new("invalid_account", "账户类型或名称无效"));
    }
    connection
        .execute(
            "INSERT INTO accounts(id,kind,name) VALUES (?1,?2,?3)",
            params![id, kind, name],
        )
        .map_err(db_error)?;
    Ok(())
}

fn insert_category(
    connection: &Connection,
    id: &str,
    kind: &str,
    name: &str,
    parent_id: Option<&str>,
) -> Result<()> {
    valid_id(id)?;
    if !matches!(kind, "income" | "expense") || name.len() > 256 {
        return Err(CoreError::new("invalid_category", "分类类型或名称无效"));
    }
    validate_category_parent(connection, id, kind, parent_id)?;
    let sql = if supports_category_parent(connection)? {
        "INSERT INTO categories(id,kind,name,parent_id) VALUES (?1,?2,?3,?4)"
    } else if parent_id.is_none() {
        "INSERT INTO categories(id,kind,name) VALUES (?1,?2,?3)"
    } else {
        return Err(CoreError::new(
            "unsupported_schema",
            "当前账簿未升级到两级分类 schema",
        ));
    };
    if supports_category_parent(connection)? {
        connection
            .execute(sql, params![id, kind, name, parent_id])
            .map_err(db_error)?;
    } else {
        connection
            .execute(sql, params![id, kind, name])
            .map_err(db_error)?;
    }
    Ok(())
}

fn supports_category_parent(connection: &Connection) -> Result<bool> {
    connection
        .pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))
        .map(|version| version == 4)
        .map_err(db_error)
}

fn validate_category_parent(
    connection: &Connection,
    id: &str,
    kind: &str,
    parent_id: Option<&str>,
) -> Result<()> {
    let Some(parent_id) = parent_id else {
        return Ok(());
    };
    if !supports_category_parent(connection)? {
        return Err(CoreError::new(
            "unsupported_schema",
            "当前账簿未升级到两级分类 schema",
        ));
    }
    valid_id(parent_id)?;
    if id == parent_id {
        return Err(CoreError::new("category_cycle", "分类不能引用自身"));
    }
    let parent: Option<(String, Option<String>)> = connection
        .query_row(
            "SELECT kind,parent_id FROM categories WHERE id=?1",
            [parent_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(db_error)?;
    let (parent_kind, parent_parent) =
        parent.ok_or_else(|| CoreError::new("missing_category_parent", "分类父级不存在"))?;
    if parent_kind != kind {
        return Err(CoreError::new(
            "category_type_mismatch",
            "分类父子类型不匹配",
        ));
    }
    if parent_parent.is_some() {
        return Err(CoreError::new("category_depth", "分类最多支持两级"));
    }
    Ok(())
}

fn validate_category_layout(connection: &Connection, version: i64) -> Result<()> {
    if version != 4 {
        return Ok(());
    }
    let categories = connection
        .prepare("SELECT id,kind,name,archived,parent_id FROM categories ORDER BY id")
        .map_err(db_error)?
        .query_map([], |row| {
            Ok(crate::logical_snapshot::Reference {
                id: row.get(0)?,
                kind: row.get(1)?,
                name: row.get(2)?,
                archived: row.get(3)?,
                parent_id: row.get(4)?,
            })
        })
        .map_err(db_error)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(db_error)?;
    crate::logical_snapshot::validate_category_hierarchy(&categories)
}

fn read_sequence(connection: &Connection) -> Result<i64> {
    connection
        .query_row("SELECT sequence FROM metadata WHERE id=1", [], |row| {
            row.get(0)
        })
        .map_err(db_error)
}

fn read_snapshot(connection: &Connection, months: &[String]) -> Result<Snapshot> {
    read_snapshot_with(connection, months, |_, _, _| {})
}

// 从投影使用的同一批所选事实提取显示信息，避免按账户再次扫描账簿。
fn read_snapshot_with(
    connection: &Connection,
    months: &[String],
    mut visit: impl FnMut(&str, &str, &Event),
) -> Result<Snapshot> {
    let ids = |sql: &str| -> Result<Vec<String>> {
        connection
            .prepare(sql)
            .map_err(db_error)?
            .query_map([], |row| row.get(0))
            .map_err(db_error)?
            .collect::<std::result::Result<_, _>>()
            .map_err(db_error)
    };
    let accounts = ids("SELECT id FROM accounts ORDER BY id")?;
    let categories = ids("SELECT id FROM categories WHERE kind='expense' ORDER BY id")?;
    let mut selected = BTreeMap::new();
    let mut events = Vec::new();
    let mut active = BTreeSet::new();
    let mut deleted = BTreeSet::new();
    let mut stmt = connection.prepare("SELECT s.event_id,s.revision_id,r.payload FROM selected s JOIN revisions r ON r.id=s.revision_id ORDER BY s.event_id").map_err(db_error)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .map_err(db_error)?;
    for row in rows {
        let (event, revision, payload) = row.map_err(db_error)?;
        if let Some(payload) = payload {
            let fact = serde_json::from_str::<Event>(&payload)
                .map_err(|_| CoreError::new("corrupt_fact", "账务事实无法解释"))?;
            visit(&event, &revision, &fact);
            events.push(fact);
            active.insert(event.clone());
        } else {
            deleted.insert(event.clone());
        }
        selected.insert(event, revision);
    }
    Ok(Snapshot {
        projection: project(&accounts, &categories, &events, months)?,
        active_event_ids: active,
        selected_revision_ids: selected,
        deleted_event_ids: deleted,
        unresolved_candidate_revision_ids: ids(
            "SELECT revision_id FROM candidates ORDER BY revision_id",
        )?
        .into_iter()
        .collect(),
        archived_account_ids: ids("SELECT id FROM accounts WHERE archived=1 ORDER BY id")?
            .into_iter()
            .collect(),
        archived_category_ids: ids("SELECT id FROM categories WHERE archived=1 ORDER BY id")?
            .into_iter()
            .collect(),
    })
}

fn candidate_ids(tx: &Transaction<'_>, event: &str) -> Result<BTreeSet<String>> {
    tx.prepare("SELECT revision_id FROM candidates WHERE event_id=?1")
        .map_err(db_error)?
        .query_map([event], |row| row.get(0))
        .map_err(db_error)?
        .collect::<std::result::Result<_, _>>()
        .map_err(db_error)
}

fn validate_references(tx: &Transaction<'_>, event: &Event) -> Result<()> {
    event.validate()?;
    for account in [
        &event.account_id,
        &event.from_account_id,
        &event.to_account_id,
    ]
    .into_iter()
    .flatten()
    {
        let archived: Option<bool> = tx
            .query_row(
                "SELECT archived FROM accounts WHERE id=?1",
                [account],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?;
        match archived {
            None => return Err(CoreError::new("missing_account", "资金账户不存在")),
            Some(true) => return Err(CoreError::new("archived_reference", "引用账户已经归档")),
            _ => {}
        }
    }
    if let Some(category) = &event.category_id {
        let row: Option<(String, bool)> = tx
            .query_row(
                "SELECT kind,archived FROM categories WHERE id=?1",
                [category],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(db_error)?;
        let (kind, archived) =
            row.ok_or_else(|| CoreError::new("missing_category", "分类不存在"))?;
        if archived {
            return Err(CoreError::new("archived_reference", "引用分类已经归档"));
        }
        let expected = if event.kind == EventKind::Income {
            "income"
        } else {
            "expense"
        };
        if kind != expected {
            return Err(CoreError::new("category_type_mismatch", "分类类型不匹配"));
        }
    }
    Ok(())
}

fn validate_note_schema(tx: &Transaction<'_>, event: &Event) -> Result<()> {
    let version: i64 = tx
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(db_error)?;
    let supports_notes = matches!(version, 2..=4);
    let supports_notes = supports_notes || snapshot_store::materialized::supports_version(version);
    if !event.note.is_empty() && !supports_notes {
        return Err(CoreError::new(
            "unsupported_schema",
            "备注写入需要 v2 或 v3 导入实验库，原库未升级",
        ));
    }
    Ok(())
}

// 单笔与 CSV 批次共用写入路径；提交边界由调用方拥有。
fn apply_write(
    tx: &Transaction<'_>,
    write: &Write,
    observe: &mut impl FnMut(crate::validation::CommitPoint) -> Result<()>,
) -> Result<WriteEffect> {
    for id in [&write.operation_id, &write.event_id, &write.revision_id] {
        valid_id(id)?;
    }
    snapshot_store::materialized::check_new_write(tx, write)?;
    let intent = serde_json::to_string(write)
        .map_err(|_| CoreError::new("encoding_error", "账务意图无法编码"))?;
    let prior: Option<String> = tx
        .query_row(
            "SELECT intent FROM outbox WHERE operation_id=?1",
            [&write.operation_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    if let Some(prior) = prior {
        return if prior == intent {
            Ok(WriteEffect::Replayed)
        } else {
            Err(CoreError::new(
                "operation_reused",
                "同一操作身份不能用于不同账务意图",
            ))
        };
    }
    let selected: Option<String> = tx
        .query_row(
            "SELECT revision_id FROM selected WHERE event_id=?1",
            [&write.event_id],
            |row| row.get(0),
        )
        .optional()
        .map_err(db_error)?;
    if selected != write.previous_revision_id {
        return Err(CoreError::new("stale_revision", "原修订已变化，请重新核对"));
    }
    let candidates = candidate_ids(tx, &write.event_id)?;
    if candidates != write.resolve_candidates {
        return Err(CoreError::new(
            "stale_candidates",
            "冲突候选已变化，请重新核对",
        ));
    }
    if let Some(sequence) = write.expected_sequence {
        let current: i64 = tx
            .query_row("SELECT sequence FROM metadata WHERE id=1", [], |row| {
                row.get(0)
            })
            .map_err(db_error)?;
        if current != sequence {
            return Err(CoreError::new("stale_observation", "对账观察已过期"));
        }
    }
    if let Some(event) = &write.event {
        validate_references(tx, event)?;
        validate_note_schema(tx, event)?;
        if event.kind == EventKind::Adjustment {
            let observed = write
                .observed_balance_minor
                .as_deref()
                .ok_or_else(|| CoreError::new("invalid_adjustment", "缺少观察余额"))?;
            let target = write
                .target_balance_minor
                .as_deref()
                .ok_or_else(|| CoreError::new("invalid_adjustment", "缺少目标余额"))?;
            if write.expected_sequence.is_none()
                || i128::from(minor(target)?) - i128::from(minor(observed)?)
                    != i128::from(event.validate()?)
            {
                return Err(CoreError::new(
                    "invalid_adjustment",
                    "对账差额或观察版本无效",
                ));
            }
            if let Some(account) = &event.account_id {
                local_ledger::adjustment::check_candidates(tx, account)?;
            }
            let actual = read_snapshot(tx, &[])?.projection.balances_minor;
            if event
                .account_id
                .as_ref()
                .and_then(|id| actual.get(id))
                .map(String::as_str)
                != Some(observed)
            {
                return Err(CoreError::new(
                    "invalid_adjustment",
                    "观察余额与当前事实不一致",
                ));
            }
        }
    } else if selected.is_none() {
        return Err(CoreError::new("missing_event", "待删除交易不存在"));
    }
    let payload = write
        .event
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|_| CoreError::new("encoding_error", "账务事实无法编码"))?;
    tx.execute(
        "INSERT INTO revisions(id,event_id,predecessor,payload) VALUES (?1,?2,?3,?4)",
        params![
            write.revision_id,
            write.event_id,
            write.previous_revision_id,
            payload
        ],
    )
    .map_err(db_error)?;
    tx.execute("INSERT INTO selected(event_id,revision_id) VALUES (?1,?2) ON CONFLICT(event_id) DO UPDATE SET revision_id=excluded.revision_id", params![write.event_id,write.revision_id]).map_err(db_error)?;
    observe(crate::validation::CommitPoint::BeforeOutbox)?;
    tx.execute(
        "INSERT INTO outbox(operation_id,intent,revision_id) VALUES (?1,?2,?3)",
        params![write.operation_id, intent, write.revision_id],
    )
    .map_err(db_error)?;
    tx.execute(
        "DELETE FROM candidates WHERE event_id=?1",
        [&write.event_id],
    )
    .map_err(db_error)?;
    tx.execute("UPDATE metadata SET sequence=sequence+1 WHERE id=1", [])
        .map_err(db_error)?;
    Ok(WriteEffect::Committed)
}
