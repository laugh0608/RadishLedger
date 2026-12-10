//! 普通版本 3 的撤销任务操作，复用认证归档预算与本机删除事务。
use super::{Observation, Selection};
use crate::archive_container::CANDIDATE_LIMITS;
use crate::store::Store;
use crate::{CoreError, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::atomic::AtomicBool;

const MAX_CREDENTIAL_BYTES: usize = 1104;
const MAX_SELECTED_BYTES: usize = 4096;
pub(crate) const MAX_INPUT_BYTES: usize = MAX_CREDENTIAL_BYTES + MAX_SELECTED_BYTES;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Operation {
    Tasks {
        after: Option<String>,
    },
    Progress {
        undo: String,
    },
    Register {
        undo: String,
        batch_size: usize,
        observed: Observation,
        credential_bytes: usize,
    },
    Pause {
        undo: String,
        paused: bool,
    },
    Publish {
        undo: String,
        first_ordinal: usize,
    },
    Receipt {
        undo: String,
        first_ordinal: usize,
    },
}

impl Operation {
    pub(crate) fn input_limit(&self) -> usize {
        if matches!(self, Self::Register { .. }) {
            MAX_INPUT_BYTES
        } else {
            MAX_CREDENTIAL_BYTES
        }
    }

    pub(crate) fn credential<'a>(&self, input: &'a [u8]) -> Result<&'a [u8]> {
        if let Self::Register {
            credential_bytes, ..
        } = self
        {
            if *credential_bytes > MAX_CREDENTIAL_BYTES
                || input.len().saturating_sub(*credential_bytes) > MAX_SELECTED_BYTES
            {
                return Err(CoreError::new("invalid_argument", "撤销确认输入超出范围"));
            }
            return input
                .get(..*credential_bytes)
                .ok_or_else(|| CoreError::new("invalid_argument", "撤销确认凭据长度无效"));
        }
        Ok(input)
    }

    pub(crate) fn writable(&self) -> bool {
        matches!(
            self,
            Self::Register { .. } | Self::Pause { .. } | Self::Publish { .. }
        )
    }

    pub(crate) fn run(
        &self,
        store: &mut Store,
        target: &str,
        import: &str,
        input: &[u8],
    ) -> Result<Value> {
        let cancel = AtomicBool::new(false);
        let check = |tx: &rusqlite::Transaction<'_>| {
            Store::check_csv_archive(tx, CANDIDATE_LIMITS, &cancel)
        };
        match self {
            Self::Tasks { after } => {
                let (tasks, more) = store.csv_undo_tasks_page(target, import, after.as_deref())?;
                Ok(json!({"tasks": tasks, "more": more}))
            }
            Self::Progress { undo } => progress(store, target, import, undo),
            Self::Register {
                undo,
                batch_size,
                observed,
                credential_bytes,
            } => {
                let records: Vec<usize> = serde_json::from_slice(&input[*credential_bytes..])
                    .map_err(|_| CoreError::new("csv_undo_plan", "撤销确认记录无效"))?;
                let task = store.register_csv_undo(
                    Selection {
                        target,
                        import,
                        id: undo,
                        records: &records,
                        batch_size: *batch_size,
                        observed: *observed,
                    },
                    &cancel,
                    check,
                )?;
                progress(store, target, import, &task.id)
            }
            Self::Pause { undo, paused } => {
                progress(store, target, import, undo)?;
                store.set_csv_undo_cancelled_checked(target, undo, *paused, check)?;
                progress(store, target, import, undo)
            }
            Self::Publish {
                undo,
                first_ordinal,
            } => {
                progress(store, target, import, undo)?;
                let published =
                    store.publish_csv_undo_checked(target, undo, *first_ordinal, &cancel, check)?;
                let (_, records) = store.csv_undo_receipt(target, import, undo, *first_ordinal)?;
                let mut status = progress(store, target, import, undo)?;
                status["receipt"] = json!({"batch": published, "records": records});
                Ok(status)
            }
            Self::Receipt {
                undo,
                first_ordinal,
            } => {
                let (batch, records) =
                    store.csv_undo_receipt(target, import, undo, *first_ordinal)?;
                Ok(json!({"receipt": {"batch": batch, "records": records}}))
            }
        }
    }
}

fn progress(store: &Store, target: &str, import: &str, undo: &str) -> Result<Value> {
    let (task, next) = store.csv_undo_progress(target, import, undo)?;
    Ok(json!({"task": task, "nextRecords": next}))
}
