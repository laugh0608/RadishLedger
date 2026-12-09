//! Android 内部归档交接。暂存中只出现密文，回读材料由下载提供方重新打开后写入。
use super::{Bootstrap, Files, Point, Reply, point};
use crate::archive_container::{
    self, CANDIDATE_LIMITS, SealedArchive, Version,
    restored::{CsvSegment, RestoredContents, RestoredSegment, RestoredWrites},
};
use crate::bootstrap_files::{self, io_error};
use crate::crypto::Secret;
use crate::csv_import::TaskState;
use crate::logical_snapshot;
use crate::restore_stage::{Task, Ticket};
use crate::store::DbKey;
use crate::{CoreError, Result, store::Store};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub(super) fn stage_path(directory: &Path, stage: &str) -> Result<PathBuf> {
    let invalid = || CoreError::new("invalid_archive_stage", "归档暂存目录无效");
    let suffix = stage.strip_prefix("archive-").ok_or_else(invalid)?;
    if !directory.is_absolute()
        || !(6..=32).contains(&suffix.len())
        || !suffix.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Err(invalid());
    }
    let path = directory.join(stage);
    if !path.symlink_metadata().map_err(io_error)?.is_dir() {
        return Err(invalid());
    }
    Ok(path)
}

pub(super) fn credentials(input: &[u8], archive_bytes: usize) -> Result<(&[u8], &[u8])> {
    if !(1..=80).contains(&archive_bytes) || input.len() <= archive_bytes {
        return Err(CoreError::new(
            "invalid_archive_password",
            "归档口令需为 1–80 个 UTF-8 字节",
        ));
    }
    let (local, archive) = input.split_at(input.len() - archive_bytes);
    if local == archive || std::str::from_utf8(archive).is_err() {
        return Err(CoreError::new(
            "invalid_archive_password",
            "请使用独立的归档口令",
        ));
    }
    Ok((local, archive))
}

pub(super) fn prepare(
    store: Store,
    directory: &Path,
    stage: &str,
    password: &[u8],
) -> Result<[u8; 32]> {
    let path = stage_path(directory, stage)?.join("sealed");
    let cancel = AtomicBool::new(false);
    let snapshot = store.logical_snapshot(
        logical_snapshot::Limits {
            rows: logical_snapshot::MAX_ROWS,
            bytes: logical_snapshot::MAX_BYTES,
        },
        &[],
        &cancel,
    )?;
    drop(store);
    let sealed = archive_container::seal(&snapshot, password, CANDIDATE_LIMITS, &cancel)?;
    write_sealed(&path, sealed)
}

pub(super) fn prepare_restored<R: RestoredSegment>(
    snapshot: RestoredContents<R>,
    directory: &Path,
    stage: &str,
    password: &[u8],
) -> Result<[u8; 32]> {
    let path = stage_path(directory, stage)?.join("sealed");
    let sealed = archive_container::restored::seal(
        snapshot,
        password,
        CANDIDATE_LIMITS,
        &AtomicBool::new(false),
    )?;
    write_sealed(&path, sealed)
}

fn write_sealed(path: &Path, sealed: SealedArchive) -> Result<[u8; 32]> {
    let mut file = File::create_new(path).map_err(io_error)?;
    file.write_all(sealed.as_bytes()).map_err(io_error)?;
    Ok(Sha256::digest(sealed.as_bytes()).into())
}

pub(super) fn verify(
    directory: &Path,
    stage: &str,
    expected: [u8; 32],
    password: &[u8],
) -> Result<()> {
    let path = stage_path(directory, stage)?.join("readback");
    let actual = bootstrap_files::read(&path, archive_container::MAX_SEALED_BYTES)?;
    if Sha256::digest(&actual)[..] != expected {
        return Err(CoreError::new(
            "archive_file_mismatch",
            "下载目录回读的文件与本次归档不一致",
        ));
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    archive_container::host::open(&actual, password, CANDIDATE_LIMITS, &AtomicBool::new(false))?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    archive_container::restored::open(
        &actual,
        password,
        CANDIDATE_LIMITS,
        &AtomicBool::new(false),
    )?;
    Ok(())
}

pub(super) fn restored_report(contents: &logical_snapshot::Contents, ticket: &Ticket) -> Value {
    let facts = &contents.facts;
    report(
        &facts.accounts,
        facts.categories.len(),
        facts.revisions.len(),
        facts.sequence,
        facts.intent_history.len(),
        &contents.verification,
        ticket,
    )
}

pub(super) fn roundtrip_report<R: RestoredSegment>(
    contents: &RestoredContents<R>,
    ticket: &Ticket,
) -> Value {
    let facts = &contents.facts;
    let mut result = report(
        &facts.ledger.accounts,
        facts.ledger.categories.len(),
        facts.ledger.revisions.len(),
        facts.history.last().map_or(0, |last| last.view().sequence),
        facts
            .history
            .iter()
            .map(|segment| segment.view().intents.len())
            .sum(),
        &contents.verification,
        ticket,
    );
    if R::VERSION == Version::RestoredCsv {
        let (mut tasks, mut paused, mut sources, mut pending, mut batches) = (0, 0, 0, 0, 0);
        for imports in facts
            .history
            .iter()
            .filter_map(|segment| segment.view().imports)
        {
            tasks += imports.tasks.len();
            paused += imports
                .tasks
                .iter()
                .filter(|task| task.state == TaskState::Cancelled)
                .count();
            sources += imports.sources.len();
            pending += imports
                .rows
                .iter()
                .filter(|row| row.outcome == logical_snapshot::ImportOutcome::Pending)
                .count();
            batches += imports.batches.len();
        }
        result["csvHistory"] = json!({
            "segments":facts.history.len(), "tasks":tasks, "pausedTasks":paused,
            "sources":sources, "pendingRows":pending, "batches":batches
        });
    }
    if R::VERSION == Version::RestoredCsv
        && let Some(tail) = facts.history.last().and_then(|s| s.view().imports)
    {
        let tasks: Vec<_> = tail
            .tasks
            .iter()
            .take(8)
            .map(|task| {
                json!({
                    "id":task.id, "mappingFingerprint":task.mapping_fingerprint,
                    "state":task.state, "nextRecord":task.next_record, "total":task.total
                })
            })
            .collect();
        result["lastSegmentCsv"] = json!({
            "sourceTargetId":tail.source_target_id, "tasks":tail.tasks.len(), "rows":tail.rows.len(), "batches":tail.batches.len(), "taskSample":tasks
        });
    }
    result
}

fn report(
    accounts: &[logical_snapshot::Reference],
    categories: usize,
    revisions: usize,
    sequence: i64,
    intents: usize,
    verification: &crate::store::Snapshot,
    ticket: &Ticket,
) -> Value {
    // 名称已按逻辑快照契约限制在 256 字节以内，只返回适合桥接回执的核对样本。
    let balances: Vec<_> = accounts.iter().take(8).map(|account| {
        json!({"name":account.name, "minor":verification.projection.balances_minor[&account.id]})
    }).collect();
    json!({
        "balances":balances,
        "ticket":ticket,
        "sequence":sequence,
        "accounts":accounts.len(),
        "categories":categories,
        "activeEvents":verification.active_event_ids.len(),
        "revisions":revisions,
        "intents":intents,
        "deleted":verification.deleted_event_ids.len(),
        "candidates":verification.unresolved_candidate_revision_ids.len(),
        "netAssetsMinor":verification.projection.net_assets_minor,
        "assetsMinor":verification.projection.assets_minor,
        "liabilitiesMinor":verification.projection.liabilities_minor,
    })
}

pub(super) fn restore_input(parent: &Path) -> Result<Vec<u8>> {
    bootstrap_files::read(
        &parent.join("source.rla"),
        archive_container::MAX_SEALED_BYTES,
    )
}

#[cfg(not(target_os = "ios"))]
pub(super) fn selected_upgrade_backup(
    directory: &Path,
    stage: &str,
    password: &[u8],
    cancel: &AtomicBool,
) -> Result<Box<archive_container::restored::OpenedRestored<RestoredWrites>>> {
    use archive_container::restored::{self, Opened};
    let input = restore_input(&stage_path(directory, stage)?)?;
    match restored::open(&input, password, CANDIDATE_LIMITS, cancel)? {
        Opened::Restored(backup) => Ok(backup),
        Opened::Legacy(_) => Err(CoreError::new(
            "csv_upgrade_backup",
            "升级需要已选恢复账簿的分段备份",
        )),
    }
}

/// 用已保存归档核对升级前事实。选择锁与账簿锁由普通账簿入口持有至回执返回。
pub(super) fn upgrade_from_backup(
    directory: &Path,
    pause: Option<Point>,
    bootstrap: &Bootstrap,
    files: &Files,
    root: &Secret,
    stage: &str,
    password: &[u8],
) -> Result<Reply> {
    if !bootstrap.ready(files, root)? {
        return Err(CoreError::new(
            "recovery_unconfirmed",
            "先确认恢复材料，再升级账簿",
        ));
    }
    let cancel = AtomicBool::new(false);
    let input = restore_input(&stage_path(directory, stage)?)?;
    let backup = archive_container::open(&input, password, CANDIDATE_LIMITS, &cancel)?;
    drop(input);
    let mut store = bootstrap.open(files, root, true)?;
    bootstrap.last_local_save(files, root, &store)?;
    let target = store.upgrade_csv_storage(
        &bootstrap.vault,
        &bootstrap.device,
        &backup,
        &cancel,
        || point(files, Point::CsvUpgradePrepared, pause),
    )?;
    point(files, Point::CsvUpgradeCommitted, pause).map_err(|error| CoreError {
        code: "csv_upgrade_committed",
        message: "原账簿已升到版本 2，请重新解锁核对导入目标",
        ..error
    })?;
    Ok(Reply::public(
        json!({"vault":bootstrap.vault,"device":bootstrap.device,
        "ready":true,"schemaVersion":2,"csvTargetId":target}),
    ))
}

pub(super) fn prepare_restore(directory: &Path, stage: &str, password: &[u8]) -> Result<Reply> {
    let parent = stage_path(directory, stage)?;
    // 两个准备请求不能各自在同一选择目录里创建目标。
    let source = parent.join("source.rla");
    bootstrap_files::regular(&source)?;
    let lock = File::open(&source).map_err(io_error)?;
    bootstrap_files::exclusive_lock(&lock)?;
    for member in parent.read_dir().map_err(io_error)? {
        if member.map_err(io_error)?.file_name() != "source.rla" {
            return Err(CoreError::new(
                "restore_target_not_empty",
                "此恢复位置已有暂存或未知文件，保留原目标",
            ));
        }
    }
    let input = restore_input(&parent)?;
    let task = Task::new(&input)?;
    let cancel = AtomicBool::new(false);
    let prepared = match task.ticket().version {
        Version::RestoredCsv => {
            prepare_segmented::<CsvSegment>(&task, &parent, &input, password, &cancel)
        }
        Version::Restored => {
            prepare_segmented::<RestoredWrites>(&task, &parent, &input, password, &cancel)
        }
        Version::Legacy => task
            .prepare(&parent, &input, password, CANDIDATE_LIMITS, &cancel)
            .map(|verified| restored_report(verified.contents(), verified.ticket())),
    };
    let report = match prepared {
        Ok(verified) => verified,
        Err(error) => {
            task.abandon(&parent)?;
            return Err(error);
        }
    };
    let (_, key) = task.into_parts();
    Ok(Reply::secret(report, key.into_secret().as_ref()))
}

fn prepare_segmented<R: RestoredSegment>(
    task: &Task,
    parent: &Path,
    input: &[u8],
    password: &[u8],
    cancel: &AtomicBool,
) -> Result<Value> {
    let verified = task.prepare_restored::<R>(
        parent,
        input,
        password,
        CANDIDATE_LIMITS,
        cancel,
        |_| Ok(()),
    )?;
    Ok(roundtrip_report(&verified, task.ticket()))
}

pub(super) fn inspect_restore(
    directory: &Path,
    stage: &str,
    ticket: Ticket,
    input: &[u8],
) -> Result<Reply> {
    let (key, password) = input
        .split_at_checked(32)
        .ok_or_else(|| CoreError::new("invalid_argument", "恢复核对材料不完整"))?;
    let parent = stage_path(directory, stage)?;
    let task = Task::resume(ticket, DbKey::from_secret(key)?)?;
    Ok(Reply::public(review_stage(&task, &parent, password)?))
}

pub(super) fn review_stage(task: &Task, parent: &Path, password: &[u8]) -> Result<Value> {
    let input = restore_input(parent)?;
    let cancel = AtomicBool::new(false);
    match task.ticket().version {
        Version::RestoredCsv => {
            review_segmented::<CsvSegment>(task, parent, &input, password, &cancel)
        }
        Version::Restored => {
            review_segmented::<RestoredWrites>(task, parent, &input, password, &cancel)
        }
        Version::Legacy => {
            let verified = task.inspect(parent, &input, password, CANDIDATE_LIMITS, &cancel)?;
            Ok(restored_report(verified.contents(), verified.ticket()))
        }
    }
}

fn review_segmented<R: RestoredSegment>(
    task: &Task,
    parent: &Path,
    input: &[u8],
    password: &[u8],
    cancel: &AtomicBool,
) -> Result<Value> {
    task.inspect_restored_locked::<R, _>(
        parent,
        input,
        password,
        CANDIDATE_LIMITS,
        cancel,
        |verified, _| Ok(roundtrip_report(&verified, task.ticket())),
    )
}

pub(super) fn discard_restore(
    directory: &Path,
    stage: &str,
    ticket: Ticket,
    key: &[u8],
) -> Result<Reply> {
    let parent = stage_path(directory, stage)?;
    Task::resume(ticket, DbKey::from_secret(key)?)?.abandon(&parent)?;
    Ok(Reply::public(json!({"discarded":true})))
}
