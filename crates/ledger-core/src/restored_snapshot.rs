//! 已选择恢复库的单事务捕获。
use super::*;
use crate::archive_container::restored::{
    CsvSegment, History as Segment, RestoredContents, RestoredWrites, append_restored,
    record_counts,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CapturePoint {
    Established,
    BeforeFinish,
}

pub(crate) enum Captured {
    Writes(RestoredContents),
    Csv(RestoredContents<CsvSegment>),
}

impl Captured {
    #[cfg(any(test, not(any(target_os = "android", target_os = "ios"))))]
    pub(crate) fn into_writes(self) -> Result<RestoredContents> {
        match self {
            Self::Writes(data) => Ok(data),
            Self::Csv(_) => Err(CoreError::new(
                "csv_upgrade_backup",
                "当前账簿已含新登记的导入任务",
            )),
        }
    }
}

pub(crate) fn capture(
    store: &Store,
    months: &[String],
    limits: ArchiveLimits,
    cancel: &AtomicBool,
    observe: impl FnMut(CapturePoint) -> Result<()>,
) -> Result<Captured> {
    let tx = store.connection.unchecked_transaction().map_err(db_error)?;
    let contents = read_capture(&tx, months, limits, cancel, observe)?;
    tx.commit().map_err(db_error)?;
    Ok(contents)
}

pub(crate) fn check_local_save(tx: &Transaction<'_>) -> Result<()> {
    if has_history_digest(version(tx)?) {
        check_csv_archive(
            tx,
            crate::archive_container::CANDIDATE_LIMITS,
            &AtomicBool::new(false),
        )?;
    }
    Ok(())
}

pub(crate) fn check_csv_archive(
    tx: &Transaction<'_>,
    limits: ArchiveLimits,
    cancel: &AtomicBool,
) -> Result<()> {
    if let Captured::Csv(data) = read_capture(tx, &[], limits, cancel, |_| Ok(()))? {
        data.encode(limits, cancel)?;
    }
    Ok(())
}

pub(super) fn read_capture(
    connection: &Connection,
    months: &[String],
    limits: ArchiveLimits,
    cancel: &AtomicBool,
    mut observe: impl FnMut(CapturePoint) -> Result<()>,
) -> Result<Captured> {
    cancelled(cancel)?;
    limits.validate()?;
    validate_months(months, cancel)?;
    let layout = version(connection)?;
    if !has_history_digest(layout) {
        return Err(CoreError::new(
            "unsupported_snapshot_schema",
            "此物化布局未登记独立历史核对材料",
        ));
    }
    let mut budget = materialization_budget(limits, cancel);
    let metadata = collect(
        connection,
        "SELECT id,sequence FROM metadata ORDER BY id",
        &mut budget,
        |row, budget| Ok((number(row, 0, budget)?, number(row, 1, budget)?)),
    )?;
    let [(1, sequence)] = metadata.as_slice() else {
        return Err(mismatch());
    };
    observe(CapturePoint::Established)?;
    check_capture_columns(connection, cancel)?;
    let mut segments = read_segments(connection, layout, limits, &mut budget)?.segments;
    charge_segments(&segments, &mut budget)?;
    let ledger = read_ledger(connection, &mut budget)?;
    let local = intents(connection, &mut budget)?;
    check_segment_indexes(connection, &segments, &local, &mut budget)?;

    budget.row()?;
    let current = RestoredWrites {
        sequence: *sequence,
        intent_history: local,
    };
    let imports = if layout == SELECTED_CSV_VERSION {
        for table in ["csv_context", "csv_tasks", "csv_rows", "csv_batches"] {
            check_columns(connection, table, cancel)?;
        }
        let target = selected_csv_target(connection)?;
        if segments
            .iter()
            .filter_map(|s| s.view().imports)
            .any(|i| i.source_target_id == target)
        {
            return Err(mismatch());
        }
        let imports = imports(connection, layout, &mut budget).map_err(capture_error)?;
        if !imports.batches.is_empty()
            || imports
                .tasks
                .iter()
                .any(|t| t.state != crate::csv_import::TaskState::Ready || t.next_record != 1)
            || imports
                .rows
                .iter()
                .any(|r| r.outcome != ImportOutcome::Pending)
            || (imports.tasks.is_empty() && !imports.rows.is_empty())
        {
            return Err(mismatch());
        }
        (!imports.tasks.is_empty()).then_some(imports)
    } else {
        None
    };
    let contents = if let Some(imports) = imports {
        let mut segments: Vec<_> = segments.into_iter().map(Into::into).collect();
        append_restored(
            &mut segments,
            CsvSegment {
                sequence: current.sequence,
                intent_history: current.intent_history,
                imports: Some(Box::new(imports)),
            },
        );
        record_counts(&ledger, &segments, limits)?;
        Captured::Csv(
            RestoredContents::from_rows(ledger, segments, months, cancel).map_err(capture_error)?,
        )
    } else {
        append_restored(&mut segments, current);
        Captured::Writes(
            RestoredContents::from_rows(ledger, segments, months, cancel).map_err(capture_error)?,
        )
    };
    observe(CapturePoint::BeforeFinish)?;
    cancelled(cancel)?;
    Ok(contents)
}

fn capture_error(error: CoreError) -> CoreError {
    match error.code {
        "invalid_archive_payload" | "snapshot_corrupt" => mismatch(),
        _ => error,
    }
}

pub(super) fn charge_segments(segments: &[Segment], budget: &mut Budget<'_>) -> Result<()> {
    budget.rows(segments.len().checked_add(1).ok_or_else(limit)?)?;
    for segment in segments {
        let view = segment.view();
        budget.rows(view.intents.len())?;
        if let Some(imports) = view.imports {
            for count in [
                imports.tasks.len(),
                imports.rows.len(),
                imports.sources.len(),
                imports.batches.len(),
                imports.undo_tasks.len(),
                imports.undo_rows.len(),
                imports.undo_batches.len(),
            ] {
                budget.rows(count)?;
            }
        }
    }
    Ok(())
}
