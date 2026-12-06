//! 已选择恢复库的单事务捕获。
use super::*;
use crate::archive_container::restored::{
    History as Segment, RestoredContents, RestoredWrites, append_restored,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CapturePoint {
    Established,
    BeforeFinish,
}

pub(crate) fn capture(
    store: &Store,
    months: &[String],
    limits: ArchiveLimits,
    cancel: &AtomicBool,
    observe: impl FnMut(CapturePoint) -> Result<()>,
) -> Result<RestoredContents> {
    let tx = store.connection.unchecked_transaction().map_err(db_error)?;
    let contents = read_capture(&tx, months, limits, cancel, observe)?;
    tx.commit().map_err(db_error)?;
    Ok(contents)
}

pub(crate) fn check_local_save(tx: &Transaction<'_>) -> Result<()> {
    if has_history_digest(version(tx)?) {
        read_capture(
            tx,
            &[],
            crate::archive_container::CANDIDATE_LIMITS,
            &AtomicBool::new(false),
            |_| Ok(()),
        )?;
    }
    Ok(())
}

pub(super) fn read_capture(
    connection: &Connection,
    months: &[String],
    limits: ArchiveLimits,
    cancel: &AtomicBool,
    mut observe: impl FnMut(CapturePoint) -> Result<()>,
) -> Result<RestoredContents> {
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
    if layout == SELECTED_CSV_VERSION {
        let target = selected_csv_target(connection)?;
        if segments
            .iter()
            .filter_map(|s| s.view().imports)
            .any(|i| i.source_target_id == target)
        {
            return Err(mismatch());
        }
    }
    charge_segments(&segments, &mut budget)?;
    let ledger = read_ledger(connection, &mut budget)?;
    let local = intents(connection, &mut budget)?;
    check_segment_indexes(connection, &segments, &local, &mut budget)?;

    budget.row()?;
    append_restored(
        &mut segments,
        RestoredWrites {
            sequence: *sequence,
            intent_history: local,
        },
    );
    let contents =
        RestoredContents::from_rows(ledger, segments, months, cancel).map_err(|error| {
            if error.code == "invalid_archive_payload" {
                mismatch()
            } else {
                error
            }
        })?;
    observe(CapturePoint::BeforeFinish)?;
    cancelled(cancel)?;
    Ok(contents)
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
