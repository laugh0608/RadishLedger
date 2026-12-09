//! 分段归档恢复复用任务归属、独占目录、持久阶段和清理规则。
use super::*;
use crate::archive_container::restored::{self, RestoredContents, RestoredSegment};
use crate::store::restore_store::roundtrip::RestoredStageDb;

impl Task {
    fn authenticate_restored<R: RestoredSegment>(
        &self,
        input: &[u8],
        password: &[u8],
        limits: Limits,
        cancel: &AtomicBool,
    ) -> Result<RestoredContents<R>> {
        self.check_input(input, cancel)?;
        if self.ticket.version != R::VERSION {
            return Err(mismatch());
        }
        restored::open_segmented(input, password, limits, cancel, &self.ticket.archive_id)
    }

    pub(crate) fn prepare_restored<R: RestoredSegment>(
        &self,
        parent: &Path,
        input: &[u8],
        password: &[u8],
        limits: Limits,
        cancel: &AtomicBool,
        mut observe: impl FnMut(Point) -> Result<()>,
    ) -> Result<RestoredContents<R>> {
        let contents = self.authenticate_restored::<R>(input, password, limits, cancel)?;
        let payload = contents.encode(limits, cancel)?;
        drop(contents);
        let digest = Sha256::digest(&payload).into();
        let mut files = self.claim(parent)?;
        files.require_preparing()?;
        observe(Point::Owned)?;
        check_cancel(cancel)?;
        if !files.database_exists()? {
            files.create_database()?;
        }
        let path = files.path.join("stage.db");
        let mut db = RestoredStageDb::prepare(
            &path,
            &self.key,
            &self.ticket,
            files.can_initialize(),
            cancel,
        )?;
        files.mark_initialized()?;
        observe(Point::Schema)?;
        db.write(&payload, cancel, || observe(Point::BeforeCommit))?;
        drop(db);
        drop(payload);
        observe(Point::Written)?;
        check_cancel(cancel)?;
        let contents = RestoredStageDb::open(&path, &self.key, &self.ticket)?
            .verify(&digest, limits, cancel)?;
        observe(Point::Verified)?;
        check_cancel(cancel)?;
        materialization::sync_database(&files.path)?;
        Ok(contents)
    }

    pub(crate) fn inspect_restored_locked<R: RestoredSegment, T>(
        &self,
        parent: &Path,
        input: &[u8],
        password: &[u8],
        limits: Limits,
        cancel: &AtomicBool,
        checked: impl FnOnce(RestoredContents<R>, [u8; 32]) -> Result<T>,
    ) -> Result<T> {
        let contents = self.authenticate_restored::<R>(input, password, limits, cancel)?;
        let digest = Sha256::digest(contents.encode(limits, cancel)?).into();
        drop(contents);
        let files = files::Files::acquire(parent, &self.ticket, false)?;
        files.require_preparing()?;
        if !files.database_exists()? {
            return Err(mismatch());
        }
        let db = RestoredStageDb::open(&files.path.join("stage.db"), &self.key, &self.ticket)?;
        let contents = db.verify(&digest, limits, cancel)?;
        check_cancel(cancel)?;
        checked(contents, digest)
    }
}
