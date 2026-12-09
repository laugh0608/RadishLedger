//! 分段归档候选沿用日常账务表，按段保存继承历史。
use super::*;
use crate::archive_container::restored::{
    RestoredContents, RestoredSegment, Segment as ArchiveSegment,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SegmentedHistory<S> {
    pub(super) segments: S,
    months: Vec<String>,
}

pub(crate) fn prepare_restored(
    path: &Path,
    key: &DbKey,
    ticket: &Ticket,
    device: &str,
    stage: &Ticket,
    can_initialize: bool,
) -> Result<Store> {
    prepare_layout(
        path,
        key,
        ticket,
        device,
        stage,
        can_initialize,
        segmented_layout(ticket.version)?,
    )
}

fn segment_indexes<'a, R: RestoredSegment>(
    segments: &'a [ArchiveSegment<R>],
    local_sources: &'a [Source],
) -> IdentityIndexes<'a> {
    IdentityIndexes::collect(
        segments.iter().map(|s| {
            let view = s.view();
            (view.intents, view.imports)
        }),
        local_sources,
    )
}

pub(crate) fn write_restored<R: RestoredSegment>(
    store: &mut Store,
    contents: &RestoredContents<R>,
    limits: ArchiveLimits,
    cancel: &AtomicBool,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    let segments = &contents.facts.history;
    let history = SegmentedHistory {
        segments,
        months: contents
            .verification
            .projection
            .monthly_reports
            .keys()
            .cloned()
            .collect(),
    };
    let encoded = bounded(&history, limits, cancel)?;
    let ledger = &contents.facts.ledger;
    write_records(
        store,
        Materialization {
            ledger: validate::LedgerView {
                accounts: &ledger.accounts,
                categories: &ledger.categories,
                revisions: &ledger.revisions,
                selected: &ledger.selected,
                candidates: &ledger.candidates,
            },
            indexes: segment_indexes(segments, &[]),
            history: std::str::from_utf8(&encoded).map_err(|_| mismatch())?,
            digest: crate::crypto::hex(&Sha256::digest(contents.encode(limits, cancel)?)),
        },
        cancel,
        before_commit,
    )
}

pub(super) fn read_segments(
    connection: &Connection,
    layout: i64,
    limits: ArchiveLimits,
    budget: &mut Budget<'_>,
) -> Result<SegmentedHistory<Vec<Segment>>> {
    // 升级保留原历史及其摘要。绑定的目标 Ticket 决定读取哪一种原始编码。
    let layout = if layout == SELECTED_CSV_VERSION {
        match json::<Ticket>(&recorded_target(connection)?)?.version {
            Version::Legacy => CAPTURE_VERSION,
            Version::Restored => RESTORED_VERSION,
            Version::RestoredCsv => return Err(mismatch()),
        }
    } else {
        layout
    };
    if layout == RESTORED_VERSION {
        let (history, _) = history_record(connection, layout, limits, budget)?;
        let history: SegmentedHistory<Vec<Segment>> = json(&history)?;
        // 旧写入之前至少已有 0.1 来源和一段 0.2 来源。
        if history.segments.len() < 2 {
            return Err(mismatch());
        }
        return Ok(history);
    }
    if layout != CAPTURE_VERSION {
        return Err(mismatch());
    }
    let (history, _) = read_history(connection, layout, limits, budget)?;
    Ok(SegmentedHistory {
        segments: vec![Segment::Legacy {
            source_schema: history.source_schema,
            sequence: history.sequence,
            intent_history: history.intents,
            imports: history.imports.map(Box::new),
        }],
        months: history.months,
    })
}

pub(super) fn check_segment_indexes<R: RestoredSegment>(
    connection: &Connection,
    segments: &[ArchiveSegment<R>],
    local: &[Write],
    local_sources: &[Source],
    budget: &mut Budget<'_>,
) -> Result<()> {
    check_identity_indexes(
        connection,
        segmented_layout(R::VERSION)?,
        &segment_indexes(segments, local_sources),
        local,
        budget,
    )
}

pub(crate) fn inspect_restored_ready<R: RestoredSegment>(
    store: &Store,
    limits: ArchiveLimits,
    cancel: &AtomicBool,
) -> Result<(RestoredContents<R>, [u8; 32])> {
    let tx = store.connection.unchecked_transaction().map_err(db_error)?;
    require_empty_queue(&tx)?;
    let layout = segmented_layout(R::VERSION)?;
    if version(&tx)? != layout {
        return Err(mismatch());
    }
    check_capture_columns(&tx, cancel)?;
    let (history, expected) = history_record(
        &tx,
        layout,
        limits,
        &mut materialization_budget(limits, cancel),
    )?;
    let history: SegmentedHistory<Vec<ArchiveSegment<R>>> = json(&history)?;
    let mut budget = materialization_budget(limits, cancel);
    let ledger = read_ledger(&tx, &mut budget)?;
    crate::archive_container::restored::record_counts(&ledger, &history.segments, limits)?;
    check_segment_indexes(&tx, &history.segments, &[], &[], &mut budget)?;
    let contents = RestoredContents::from_rows(ledger, history.segments, &history.months, cancel)?;
    let digest: [u8; 32] = Sha256::digest(contents.encode(limits, cancel)?).into();
    if crate::crypto::hex(&digest) != expected {
        return Err(mismatch());
    }
    tx.commit().map_err(db_error)?;
    Ok((contents, digest))
}
