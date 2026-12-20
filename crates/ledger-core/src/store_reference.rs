use super::{Store, db_error, valid_id};
use crate::logical_snapshot::Reference;
use crate::{CoreError, Result};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReferenceTarget {
    Account,
    Category,
}

impl ReferenceTarget {
    fn current(self, connection: &Connection, id: &str) -> Result<Option<Reference>> {
        valid_id(id)?;
        let sql = match self {
            Self::Account => "SELECT kind,name,archived,NULL FROM accounts WHERE id=?1",
            Self::Category => {
                if super::book_version(connection)? == 4 {
                    "SELECT kind,name,archived,parent_id FROM categories WHERE id=?1"
                } else {
                    "SELECT kind,name,archived,NULL FROM categories WHERE id=?1"
                }
            }
        };
        connection
            .query_row(sql, [id], |row| {
                Ok(Reference {
                    id: id.to_owned(),
                    kind: row.get(0)?,
                    name: row.get(1)?,
                    archived: row.get(2)?,
                    parent_id: row.get(3)?,
                })
            })
            .optional()
            .map_err(db_error)
    }

    pub(super) fn already_created(
        self,
        connection: &Connection,
        id: &str,
        kind: &str,
        name: &str,
        parent_id: Option<&str>,
    ) -> Result<bool> {
        match self.current(connection, id)? {
            None => Ok(false),
            Some(prior)
                if !prior.archived
                    && prior.kind == kind
                    && prior.name == name
                    && prior.parent_id.as_deref() == parent_id =>
            {
                Ok(true)
            }
            Some(_) => Err(CoreError::new(
                "operation_reused",
                "引用身份已经用于其他意图",
            )),
        }
    }

    fn set_archived(self, tx: &Transaction<'_>, id: &str, archived: bool) -> Result<()> {
        if archived
            && matches!(self, ReferenceTarget::Category)
            && super::book_version(tx)? == 4
            && tx
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM categories WHERE parent_id=?1 AND archived=0)",
                    [id],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(db_error)?
        {
            return Err(CoreError::new("active_children", "父分类仍有活动子分类"));
        }
        let (sql, missing) = match self {
            Self::Account => (
                "UPDATE accounts SET archived=?2 WHERE id=?1",
                CoreError::new("missing_account", "资金账户不存在"),
            ),
            Self::Category => (
                "UPDATE categories SET archived=?2 WHERE id=?1",
                CoreError::new("missing_category", "分类不存在"),
            ),
        };
        if tx.execute(sql, params![id, archived]).map_err(db_error)? != 1 {
            return Err(missing);
        }
        Ok(())
    }

    fn rename(self, tx: &Transaction<'_>, id: &str, name: &str) -> Result<()> {
        let (sql, invalid) = match self {
            Self::Account => (
                "UPDATE accounts SET name=?2 WHERE id=?1",
                CoreError::new("invalid_account", "账户改名失败"),
            ),
            Self::Category => (
                "UPDATE categories SET name=?2 WHERE id=?1",
                CoreError::new("invalid_category", "分类改名失败"),
            ),
        };
        if name.len() > 256 || tx.execute(sql, params![id, name]).map_err(db_error)? != 1 {
            return Err(invalid);
        }
        Ok(())
    }
}

fn advance(tx: &Transaction<'_>) -> Result<()> {
    tx.execute("UPDATE metadata SET sequence=sequence+1 WHERE id=1", [])
        .map_err(db_error)?;
    Ok(())
}

// 共同账务案例的一步可同时变更多个引用，全批只推进一次观察序号。
impl Store {
    pub fn archive(&mut self, accounts: &[String], categories: &[String]) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        for (target, ids) in [
            (ReferenceTarget::Account, accounts),
            (ReferenceTarget::Category, categories),
        ] {
            for id in ids {
                target.set_archived(&tx, id, true)?;
            }
        }
        advance(&tx)?;
        tx.commit().map_err(db_error)
    }

    pub fn rename(
        &mut self,
        accounts: &BTreeMap<String, String>,
        categories: &BTreeMap<String, String>,
    ) -> Result<()> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        for (target, changes) in [
            (ReferenceTarget::Account, accounts),
            (ReferenceTarget::Category, categories),
        ] {
            for (id, name) in changes {
                target.rename(&tx, id, name)?;
            }
        }
        advance(&tx)?;
        tx.commit().map_err(db_error)
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum ReferenceChange {
    Rename { name: String },
    Archive {},
    Reactivate {},
}

impl ReferenceTarget {
    pub(super) fn change(
        self,
        tx: &Transaction<'_>,
        sequence: i64,
        mut original: Reference,
        change: ReferenceChange,
    ) -> Result<Reference> {
        if !matches!(super::book_version(tx)?, 1..=4) {
            return Err(CoreError::new(
                "invalid_entry_kind",
                "仅普通账簿可管理账户和分类",
            ));
        }
        let stale = || CoreError::new("stale_reference", "账户或分类已变化，请重新核对");
        if crate::store::read_sequence(tx)? != sequence {
            return Err(stale());
        }
        let current = self.current(tx, &original.id)?.ok_or_else(stale)?;
        if current.kind != original.kind
            || current.name != original.name
            || current.archived != original.archived
            || current.parent_id != original.parent_id
        {
            return Err(stale());
        }
        let unchanged = || CoreError::new("reference_unchanged", "名称或归档状态没有变化");
        match change {
            ReferenceChange::Rename { name } => {
                let name = super::checked_name(&name)?;
                if name.len() > 256 || name.chars().any(char::is_control) {
                    return Err(CoreError::new(
                        "invalid_name",
                        "请输入单行名称，最多 256 个 UTF-8 字节",
                    ));
                }
                if name == original.name {
                    return Err(unchanged());
                }
                self.rename(tx, &original.id, name)?;
                original.name = name.to_owned();
            }
            ReferenceChange::Archive {} | ReferenceChange::Reactivate {} => {
                let archived = matches!(change, ReferenceChange::Archive {});
                if archived == original.archived {
                    return Err(unchanged());
                }
                if archived
                    && matches!(self, ReferenceTarget::Category)
                    && super::book_version(tx)? == 4
                {
                    let active_child: bool = tx
                        .query_row(
                            "SELECT EXISTS(SELECT 1 FROM categories WHERE parent_id=?1 AND archived=0)",
                            [&original.id],
                            |row| row.get(0),
                        )
                        .map_err(db_error)?;
                    if active_child {
                        return Err(CoreError::new("active_children", "父分类仍有活动子分类"));
                    }
                }
                self.set_archived(tx, &original.id, archived)?;
                original.archived = archived;
            }
        }
        advance(tx)?;
        Ok(original)
    }
}

// 旧回执首字节为十六进制字符或设置了最高位的十六进制字符。
// 新类型只用于普通账簿的最近保存尝试，沿用原来的 32 字节加密封装。
const ACCOUNT_STATE: u8 = 1;
const CATEGORY_STATE: u8 = 2;

impl ReferenceTarget {
    pub(super) fn list(self, connection: &Connection) -> Result<Vec<Reference>> {
        let sql = match self {
            Self::Account => {
                "SELECT id,kind,name,archived,NULL FROM accounts ORDER BY name,id LIMIT 257"
            }
            Self::Category if super::book_version(connection)? == 4 => {
                "SELECT id,kind,name,archived,parent_id FROM categories ORDER BY name,id LIMIT 257"
            }
            Self::Category => {
                "SELECT id,kind,name,archived,NULL FROM categories ORDER BY name,id LIMIT 257"
            }
        };
        super::references(connection, sql)
    }

    pub(super) fn from_receipt(tag: u8) -> Option<Self> {
        match tag {
            ACCOUNT_STATE => Some(Self::Account),
            CATEGORY_STATE => Some(Self::Category),
            _ => None,
        }
    }

    pub(super) fn receipt(self, row: &Reference) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let tag = match self {
            Self::Account => ACCOUNT_STATE,
            Self::Category => CATEGORY_STATE,
        };
        let mut digest = Sha256::new();
        digest.update(b"radishledger/m0c/v1/reference-state");
        digest.update([tag, u8::from(row.archived)]);
        digest.update([u8::from(row.parent_id.is_some())]);
        if let Some(parent_id) = &row.parent_id {
            digest.update((parent_id.len() as u64).to_be_bytes());
            digest.update(parent_id.as_bytes());
        }
        for field in [&row.id, &row.kind, &row.name] {
            digest.update((field.len() as u64).to_be_bytes());
            digest.update(field.as_bytes());
        }
        let mut receipt = [0; 32];
        receipt[0] = tag;
        receipt[1..].copy_from_slice(&digest.finalize()[..31]);
        receipt
    }

    pub(super) fn committed(self, connection: &Connection, receipt: &[u8; 32]) -> Result<bool> {
        if !matches!(super::book_version(connection)?, 1..=4) {
            return Err(CoreError::new(
                "invalid_save_receipt",
                "此账簿不支持引用变更回执",
            ));
        }
        // 改名前后对象都存在。只核对该对象的目标状态，后续 CSV 发布可能独立推进序号。
        Ok(self
            .list(connection)?
            .iter()
            .any(|row| self.receipt(row) == *receipt))
    }
}
