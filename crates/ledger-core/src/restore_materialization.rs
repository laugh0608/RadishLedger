//! 已核对暂存到独立 SQLCipher 候选。活动选择由独立入口负责。
use super::*;
use crate::archive_container::restored::{RestoredContents, RestoredSegment};
use crate::bootstrap_files as io;
use crate::store::Store;
use crate::store::snapshot_store::materialized;
use std::fs::File;
#[cfg(all(test, unix))]
use std::path::PathBuf;

pub(crate) struct StageInput<'a> {
    pub task: &'a Task,
    pub parent: &'a Path,
    pub archive: &'a [u8],
    pub password: &'a [u8],
}

pub(crate) struct Candidate {
    pub ticket: Ticket,
    pub device: String,
    pub key: DbKey,
    allow_create: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Point {
    Registered,
    BeforeCommit,
    Written,
    Reopened,
}

fn fingerprint(ticket: &Ticket) -> Result<String> {
    let bytes = serde_json::to_vec(ticket).map_err(|_| materialized::mismatch())?;
    Ok(crate::crypto::hex(&Sha256::digest(bytes)))
}

#[cfg(all(test, unix))]
pub(super) fn directory(parent: &Path, ticket: &Ticket) -> PathBuf {
    parent.join(format!("restore-{}", ticket.task_id()))
}

pub(super) fn sync_database(path: &Path) -> Result<()> {
    for name in ["stage.db", "stage.db-wal"] {
        let file = path.join(name);
        if name == "stage.db" || io::exists(&file).map_err(files::file_error)? {
            File::open(file)
                .and_then(|f| f.sync_all())
                .map_err(io::io_error)
                .map_err(files::file_error)?;
        }
    }
    io::sync(path).map_err(files::file_error)
}

impl Candidate {
    pub(crate) fn new_ticket(source: &Ticket) -> Result<Ticket> {
        Ok(Ticket {
            task_id: crate::random_id()?,
            target_id: crate::random_id()?,
            archive_id: source.archive_id,
            input_sha256: fingerprint(source)?,
            version: source.version,
        })
    }

    #[cfg(all(test, unix))]
    pub fn new(stage: &Task) -> Result<Self> {
        Ok(Self {
            ticket: Self::new_ticket(stage.ticket())?,
            device: crate::random_id()?,
            key: DbKey::random()?,
            allow_create: true,
        })
    }

    pub fn resume(ticket: Ticket, device: String, key: DbKey) -> Result<Self> {
        ticket.validate()?;
        io::identity(&device)?;
        Ok(Self {
            ticket,
            device,
            key,
            allow_create: false,
        })
    }

    #[cfg(all(test, unix))]
    pub fn prepare(
        &mut self,
        input: &StageInput<'_>,
        parent: &Path,
        limits: Limits,
        cancel: &AtomicBool,
        observe: impl FnMut(Point) -> Result<()>,
    ) -> Result<Contents> {
        self.prepare_bound(input, input.task.ticket(), parent, limits, cancel, observe)
    }

    pub(crate) fn reserve(parent: &Path, ticket: &Ticket) -> Result<()> {
        let files = files::Files::acquire(parent, ticket, true)?;
        files.require_preparing()?;
        if !files.can_initialize() || files.database_exists()? {
            return Err(materialized::mismatch());
        }
        Ok(())
    }

    pub(crate) fn reopen(
        &self,
        source: &Ticket,
        parent: &Path,
        limits: Limits,
    ) -> Result<Contents> {
        self.with_store(source, parent, false, |store| {
            materialized::inspect_ready(&store, limits, &AtomicBool::new(false))
        })
    }

    pub(crate) fn with_store<T>(
        &self,
        source: &Ticket,
        parent: &Path,
        writable: bool,
        use_store: impl FnOnce(Store) -> Result<T>,
    ) -> Result<T> {
        self.check_stage(source)?;
        let target = files::Files::acquire(parent, &self.ticket, false)?;
        target.require_preparing()?;
        if target.can_initialize() || !target.database_exists()? {
            return Err(materialized::mismatch());
        }
        let path = target.path.join("stage.db");
        let store = materialized::open(&path, &self.key, &self.ticket, &self.device, true)?;
        materialized::verify_stage(&store, source)?;
        if writable {
            drop(store);
            return use_store(materialized::open(
                &path,
                &self.key,
                &self.ticket,
                &self.device,
                false,
            )?);
        }
        use_store(store)
    }

    pub(crate) fn prepare_bound(
        &mut self,
        input: &StageInput<'_>,
        source: &Ticket,
        parent: &Path,
        limits: Limits,
        cancel: &AtomicBool,
        mut observe: impl FnMut(Point) -> Result<()>,
    ) -> Result<Contents> {
        self.check_stage(source)?;
        if !source.same_archive(input.task.ticket()) {
            return Err(materialized::mismatch());
        }
        // inspect_locked 在整个闭包期间持有暂存锁，先暂存后目标。
        input.task.inspect_locked(
            input.parent,
            input.archive,
            input.password,
            limits,
            cancel,
            |verified| {
                let mut target = self.claim_target(parent)?;
                let path = target.path.join("stage.db");
                let mut store = materialized::prepare(
                    &path,
                    &self.key,
                    &self.ticket,
                    &self.device,
                    source,
                    target.can_initialize(),
                )?;
                target.mark_initialized()?;
                observe(Point::Registered)?;
                check_cancel(cancel)?;
                if materialized::write(&mut store, verified.contents(), limits, cancel, || {
                    observe(Point::BeforeCommit)
                })? {
                    observe(Point::Written)?;
                }
                check_cancel(cancel)?;
                drop(store);
                let store = materialized::open(&path, &self.key, &self.ticket, &self.device, true)?;
                let contents = materialized::inspect_ready(&store, limits, cancel)?;
                if materialized::digest(&contents, limits, cancel)?
                    != materialized::digest(verified.contents(), limits, cancel)?
                {
                    return Err(materialized::mismatch());
                }
                drop(store);
                observe(Point::Reopened)?;
                check_cancel(cancel)?;
                sync_database(&target.path)?;
                Ok(contents)
            },
        )
    }

    #[cfg(all(test, unix))]
    pub fn prepare_restored(
        &mut self,
        input: &StageInput<'_>,
        parent: &Path,
        limits: Limits,
        cancel: &AtomicBool,
        observe: impl FnMut(Point) -> Result<()>,
    ) -> Result<RestoredContents> {
        self.prepare_restored_bound(input, input.task.ticket(), parent, limits, cancel, observe)
    }

    pub(crate) fn prepare_restored_bound<R: RestoredSegment>(
        &mut self,
        input: &StageInput<'_>,
        source: &Ticket,
        parent: &Path,
        limits: Limits,
        cancel: &AtomicBool,
        mut observe: impl FnMut(Point) -> Result<()>,
    ) -> Result<RestoredContents<R>> {
        self.check_stage(source)?;
        if !source.same_archive(input.task.ticket()) {
            return Err(materialized::mismatch());
        }
        input.task.inspect_restored_locked::<R, _>(
            input.parent,
            input.archive,
            input.password,
            limits,
            cancel,
            |contents, expected| {
                let mut target = self.claim_target(parent)?;
                let path = target.path.join("stage.db");
                let mut store = materialized::prepare_restored(
                    &path,
                    &self.key,
                    &self.ticket,
                    &self.device,
                    source,
                    target.can_initialize(),
                )?;
                target.mark_initialized()?;
                observe(Point::Registered)?;
                check_cancel(cancel)?;
                if materialized::write_restored(&mut store, &contents, limits, cancel, || {
                    observe(Point::BeforeCommit)
                })? {
                    observe(Point::Written)?;
                }
                check_cancel(cancel)?;
                drop(store);
                drop(contents);
                let store = materialized::open(&path, &self.key, &self.ticket, &self.device, true)?;
                let (contents, actual) =
                    materialized::inspect_restored_ready(&store, limits, cancel)?;
                if expected != actual {
                    return Err(materialized::mismatch());
                }
                drop(store);
                observe(Point::Reopened)?;
                check_cancel(cancel)?;
                sync_database(&target.path)?;
                Ok(contents)
            },
        )
    }

    fn check_stage(&self, stage: &Ticket) -> Result<()> {
        if self.ticket.version != stage.version
            || self.ticket.input_sha256 != fingerprint(stage)?
            || self.ticket.archive_id != stage.archive_id
        {
            return Err(materialized::mismatch());
        }
        Ok(())
    }

    fn claim_target(&mut self, parent: &Path) -> Result<files::Files> {
        let target = files::Files::acquire(parent, &self.ticket, self.allow_create)?;
        self.allow_create = false;
        target.require_preparing()?;
        if !target.database_exists()? {
            target.create_database()?;
        }
        Ok(target)
    }
}
