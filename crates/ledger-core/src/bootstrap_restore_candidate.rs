//! 私有恢复候选登记及系统钥封装。活动账簿仍由原 bootstrap 入口管理。
use super::{Reply, archive, decode, encode};
use crate::archive_container::CANDIDATE_LIMITS;
use crate::bootstrap_files as files;
use crate::crypto::{self, Envelope};
use crate::restore_stage::{
    Task, Ticket,
    materialization::{Candidate, StageInput},
};
use crate::store::DbKey;
use crate::{CoreError, Result, random_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Registration {
    format: u32,
    source: Ticket,
    target: Ticket,
    device: String,
    pub(super) generation: String,
    state: State,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "camelCase", deny_unknown_fields)]
enum State {
    Registered,
    Protected { database: Envelope },
    Ready { database: Envelope },
}

fn mismatch() -> CoreError {
    CoreError::new(
        "restore_candidate_mismatch",
        "恢复候选身份、封装或来源不一致，保留原材料",
    )
}

impl Registration {
    pub(super) fn ready(&self) -> bool {
        matches!(self.state, State::Ready { .. })
    }

    pub(super) fn report(&self) -> Value {
        json!({"candidate":self.target.task_id(), "generation":self.generation,
            "ready":self.ready(), "canProvision":matches!(self.state, State::Registered)})
    }

    fn aad(&self) -> Result<Vec<u8>> {
        let mut bytes = b"RadishLedger/M0E/restore-candidate/database/v1\0".to_vec();
        bytes.extend(encode(&(
            &self.source,
            &self.target,
            &self.device,
            &self.generation,
        ))?);
        Ok(bytes)
    }

    fn open(&self, secret: &[u8], database: &Envelope) -> Result<Candidate> {
        let key = crypto::unseal(secret, database, &self.aad()?)?;
        Candidate::resume(
            self.target.clone(),
            self.device.clone(),
            DbKey::from_secret(key.as_ref())?,
        )
    }

    pub(super) fn verify_ready(
        &self,
        directory: &Path,
        secret: &[u8],
    ) -> Result<(Reply, [u8; 32])> {
        let State::Ready { database } = &self.state else {
            return Err(CoreError::new(
                "restore_candidate_pending",
                "先准备并核对候选账簿",
            ));
        };
        let contents =
            self.open(secret, database)?
                .reopen(&self.source, directory, CANDIDATE_LIMITS)?;
        let digest = crate::store::snapshot_store::materialized::digest(
            &contents,
            CANDIDATE_LIMITS,
            &AtomicBool::new(false),
        )?;
        Ok((report(self, &contents), digest))
    }
}

pub(super) struct Registry {
    path: PathBuf,
    _lock: File,
}

impl Registry {
    pub(super) fn lock(directory: &Path) -> Result<Self> {
        if !directory.is_absolute() || !directory.is_dir() || directory.as_os_str().len() > 3072 {
            return Err(CoreError::new("invalid_directory", "实验私有目录不可用"));
        }
        #[cfg(unix)]
        // 私有根目录不参与账簿替换或清理。直接锁住目录可以覆盖空活动槽且保持空槽检查无写入。
        let lock = File::open(directory).map_err(files::io_error)?;
        #[cfg(not(unix))]
        let lock = {
            let path = directory.join("restore-candidate.lock");
            files::exists(&path)?;
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)
                .map_err(files::io_error)?
        };
        files::exclusive_lock(&lock)?;
        Ok(Self {
            path: directory.join("restore-candidate.json"),
            _lock: lock,
        })
    }

    fn load(&self) -> Result<Option<Registration>> {
        if !files::exists(&self.path)? {
            return Ok(None);
        }
        let record: Registration = decode(&files::read(&self.path, files::MAX_BOOTSTRAP)?)?;
        if record.format != 1 {
            return Err(mismatch());
        }
        record.source.validate()?;
        record.target.validate()?;
        files::identity(&record.device)?;
        files::identity(&record.generation)?;
        Ok(Some(record))
    }

    pub(super) fn require(&self, expected: &str) -> Result<Registration> {
        files::identity(expected)?;
        let record = self.load()?.ok_or_else(mismatch)?;
        if record.target.task_id() != expected {
            return Err(mismatch());
        }
        Ok(record)
    }

    fn save(&self, record: &Registration, replace: bool) -> Result<()> {
        files::publish(&self.path, &encode(record)?, replace)
    }
}

pub(super) fn locate(directory: &Path) -> Result<Reply> {
    let registry = Registry::lock(directory)?;
    Ok(Reply::public(
        json!({"restoreCandidate":registry.load()?.map(|entry| entry.report())}),
    ))
}

fn stage_materials(input: &[u8]) -> Result<(&[u8], &[u8])> {
    input
        .split_at_checked(32)
        .filter(|(_, password)| !password.is_empty())
        .ok_or_else(|| CoreError::new("invalid_password", "请输入归档口令"))
}

pub(super) fn register(
    directory: &Path,
    input_directory: &Path,
    stage: &str,
    ticket: Ticket,
    input: &[u8],
) -> Result<Reply> {
    let registry = Registry::lock(directory)?;
    let (key, password) = stage_materials(input)?;
    let parent = archive::stage_path(input_directory, stage)?;
    let task = Task::resume(ticket, DbKey::from_secret(key)?)?;
    let record = registry.load()?;
    if record
        .as_ref()
        .is_some_and(|record| !record.source.same_archive(task.ticket()) || record.ready())
    {
        return Err(mismatch());
    }
    task.inspect(
        &parent,
        &archive::restore_input(&parent)?,
        password,
        CANDIDATE_LIMITS,
        &AtomicBool::new(false),
    )?;
    if let Some(record) = record {
        files::sync(directory)?;
        return Ok(Reply::public(record.report()));
    }
    let record = Registration {
        format: 1,
        source: task.ticket().clone(),
        target: Candidate::new_ticket(task.ticket())?,
        device: random_id()?,
        generation: random_id()?,
        state: State::Registered,
    };
    registry.save(&record, false)?;
    Ok(Reply::public(record.report()))
}

pub(super) fn new_protection(directory: &Path, expected: &str) -> Result<Reply> {
    let registry = Registry::lock(directory)?;
    let record = registry.require(expected)?;
    if !matches!(record.state, State::Registered) {
        return Err(mismatch());
    }
    Ok(Reply::secret(
        record.report(),
        crypto::random::<32>()?.as_ref(),
    ))
}

pub(super) fn prepare(
    directory: &Path,
    expected: &str,
    input_directory: &Path,
    stage: &str,
    ticket: Ticket,
    input: &[u8],
) -> Result<Reply> {
    let registry = Registry::lock(directory)?;
    let mut record = registry.require(expected)?;
    let (secret, remaining) = input.split_at_checked(32).ok_or_else(crypto::error)?;
    let (key, password) = stage_materials(remaining)?;
    let parent = archive::stage_path(input_directory, stage)?;
    let task = Task::resume(ticket, DbKey::from_secret(key)?)?;
    if !record.source.same_archive(task.ticket()) {
        return Err(mismatch());
    }
    let bytes = archive::restore_input(&parent)?;
    let database = match &record.state {
        State::Ready { .. } => return Err(mismatch()),
        State::Protected { database } => {
            files::sync(directory)?;
            database.clone()
        }
        State::Registered => {
            Candidate::reserve(directory, &record.target)?;
            let db_key = DbKey::random()?.into_secret();
            let database = crypto::seal(secret, &db_key, &record.aad()?)?;
            record.state = State::Protected {
                database: database.clone(),
            };
            registry.save(&record, true)?;
            database
        }
    };
    let contents = record.open(secret, &database)?.prepare_bound(
        &StageInput {
            task: &task,
            parent: &parent,
            archive: &bytes,
            password,
        },
        &record.source,
        directory,
        CANDIDATE_LIMITS,
        &AtomicBool::new(false),
        |_| Ok(()),
    )?;
    record.state = State::Ready { database };
    registry.save(&record, true)?;
    Ok(report(&record, &contents))
}

pub(super) fn reopen(directory: &Path, expected: &str, input: &[u8]) -> Result<Reply> {
    let registry = Registry::lock(directory)?;
    registry
        .require(expected)?
        .verify_ready(directory, input)
        .map(|(reply, _)| reply)
}

fn report(record: &Registration, contents: &crate::logical_snapshot::Contents) -> Reply {
    let mut report = archive::restored_report(contents, &record.target);
    report["candidate"] = json!(record.target.task_id());
    report["activeQueueCount"] = json!(0); // 只有实际读取并确认队列为空后才返回核对结果。
    Reply::public(report)
}
