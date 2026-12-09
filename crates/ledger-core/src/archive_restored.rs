//! 分段历史的认证归档。解封只交付经过核对的内存事实。
use super::*;
use crate::logical_snapshot::{ImportHistory, ImportOutcome, RemoteKnowledge, encode_contents};
use crate::store::{
    Snapshot, Write,
    snapshot_store::{
        materialized::{LedgerRows, archived_operations, reserved_ids},
        validate::{HistoryView, LedgerView, verify_segments},
    },
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeSet;

#[cfg(test)]
#[path = "archive_restored_tests.rs"]
mod tests;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RestoredFacts<R = RestoredWrites> {
    profile: String,
    currency: String,
    minor_unit_scale: u8,
    remote_knowledge: RemoteKnowledge,
    pub ledger: LedgerRows,
    pub history: Vec<Segment<R>>,
}

#[derive(Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Segment<R> {
    Legacy {
        source_schema: i64,
        sequence: i64,
        intent_history: Vec<Write>,
        #[serde(deserialize_with = "nullable_imports")]
        imports: Option<Box<ImportHistory>>,
    },
    Restored(R),
}

/// 新一代只能替换没有账务意图和导入任务的恢复尾段。
pub(crate) fn append_restored<R: RestoredSegment>(history: &mut Vec<Segment<R>>, current: R) {
    if let Some(Segment::Restored(tail)) = history.last() {
        let view = tail.view();
        if view.sequence == 0 && view.intents.is_empty() && view.imports.is_none() {
            history.pop();
        }
    }
    history.push(Segment::Restored(current));
}

pub(crate) type History = Segment<RestoredWrites>;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RestoredWrites {
    pub sequence: i64,
    pub intent_history: Vec<Write>,
}

pub(crate) trait RestoredSegment: Serialize + DeserializeOwned {
    const VERSION: Version;
    const PROFILE: &'static str;
    fn view(&self) -> HistoryView<'_>;
}

impl RestoredSegment for RestoredWrites {
    const VERSION: Version = Version::Restored;
    const PROFILE: &'static str = "m0-logical-snapshot-v2";

    fn view(&self) -> HistoryView<'_> {
        HistoryView {
            source_schema: None,
            sequence: self.sequence,
            intents: &self.intent_history,
            imports: None,
        }
    }
}

/// 每一代恢复后的本地序号、已提交意图和登记过的导入任务。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CsvSegment {
    pub sequence: i64,
    pub intent_history: Vec<Write>,
    #[serde(deserialize_with = "nullable_imports")]
    pub imports: Option<Box<ImportHistory>>,
}

impl RestoredSegment for CsvSegment {
    const VERSION: Version = Version::RestoredCsv;
    const PROFILE: &'static str = "m0-logical-snapshot-v3";

    fn view(&self) -> HistoryView<'_> {
        HistoryView {
            source_schema: None,
            sequence: self.sequence,
            intents: &self.intent_history,
            imports: self.imports.as_deref(),
        }
    }
}

pub(super) fn nullable_imports<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> std::result::Result<Option<Box<ImportHistory>>, D::Error> {
    Option::deserialize(decoder)
}

impl From<History> for Segment<CsvSegment> {
    fn from(segment: History) -> Self {
        segment.map_restored(|tail| CsvSegment {
            sequence: tail.sequence,
            intent_history: tail.intent_history,
            imports: None,
        })
    }
}

impl<R> Segment<R> {
    pub(crate) fn map_restored<T>(self, map: impl FnOnce(R) -> T) -> Segment<T> {
        match self {
            Self::Legacy {
                source_schema,
                sequence,
                intent_history,
                imports,
            } => Segment::Legacy {
                source_schema,
                sequence,
                intent_history,
                imports,
            },
            Self::Restored(tail) => Segment::Restored(map(tail)),
        }
    }

    pub(crate) fn view(&self) -> HistoryView<'_>
    where
        R: RestoredSegment,
    {
        match self {
            Self::Legacy {
                source_schema,
                sequence,
                intent_history,
                imports,
            } => HistoryView {
                source_schema: Some(*source_schema),
                sequence: *sequence,
                intents: intent_history,
                imports: imports.as_deref(),
            },
            Self::Restored(tail) => tail.view(),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct RestoredContents<R = RestoredWrites> {
    pub facts: RestoredFacts<R>,
    pub verification: Snapshot,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Wire<R> {
    facts: RestoredFacts<R>,
    verification: serde_json::Value,
}

pub(crate) enum Opened<R = RestoredWrites> {
    Legacy(Box<OpenedArchive>),
    Restored(Box<OpenedRestored<R>>),
}

pub(crate) struct OpenedRestored<R> {
    pub id: [u8; 16],
    pub contents: RestoredContents<R>,
}

pub(super) fn manifest_for<R: RestoredSegment>(
    facts: &RestoredFacts<R>,
    payload: &[u8],
    limits: Limits,
) -> Result<[u8; MANIFEST]> {
    let sizes = record_counts(&facts.ledger, &facts.history, limits)?;
    let segments = u32::try_from(facts.history.len()).map_err(|_| limit())?;
    let sequence = facts
        .history
        .last()
        .ok_or_else(payload_error)?
        .view()
        .sequence;
    Ok(build_manifest(
        R::VERSION,
        segments,
        u64::try_from(sequence).map_err(|_| payload_error())?,
        sizes,
        payload,
    ))
}

pub(crate) fn record_counts<R: RestoredSegment>(
    ledger: &LedgerRows,
    history: &[Segment<R>],
    limits: Limits,
) -> Result<[u32; 13]> {
    if history.len() > limits.records {
        return Err(limit());
    }
    let mut sizes = [
        ledger.accounts.len(),
        ledger.categories.len(),
        ledger.revisions.len(),
        ledger.selected.len(),
        ledger.candidates.len(),
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    for segment in history {
        let segment = segment.view();
        sizes[5] = sizes[5]
            .checked_add(segment.intents.len())
            .ok_or_else(limit)?;
        if let Some(imports) = segment.imports {
            for (sum, count) in sizes[6..].iter_mut().zip(import_counts(imports)) {
                *sum = sum.checked_add(count).ok_or_else(limit)?;
            }
        }
    }
    checked_counts(sizes, history.len(), limits)
}

fn verify<R: RestoredSegment>(
    facts: &RestoredFacts<R>,
    months: &[String],
    cancel: &AtomicBool,
) -> Result<Snapshot> {
    let [legacy, restored @ ..] = facts.history.as_slice() else {
        return Err(payload_error());
    };
    let legacy = legacy.view();
    if facts.profile != R::PROFILE
        || facts.currency != "CNY"
        || facts.minor_unit_scale != 2
        || restored.is_empty()
        || !matches!(legacy.source_schema, Some(1..=3))
        || (legacy.source_schema != Some(1)) != legacy.imports.is_some()
        || (legacy.source_schema == Some(2)
            && legacy.imports.is_some_and(|imports| {
                !imports.undo_tasks.is_empty()
                    || !imports.undo_rows.is_empty()
                    || !imports.undo_batches.is_empty()
            }))
    {
        return Err(payload_error());
    }
    let archived = archived_operations(legacy.intents, legacy.imports);
    let [(_, reserved_revisions), (_, reserved_events)] = reserved_ids(legacy.imports);
    let mut revisions: BTreeSet<_> = legacy
        .intents
        .iter()
        .map(|intent| intent.revision_id.as_str())
        .collect();
    let mut views = Vec::new();
    views
        .try_reserve_exact(facts.history.len())
        .map_err(|_| resource())?;
    views.push(legacy);
    for segment in restored {
        cancelled(cancel)?;
        let view = segment.view();
        if view.source_schema.is_some()
            || view.sequence < i64::try_from(view.intents.len()).map_err(|_| limit())?
        {
            return Err(payload_error());
        }
        for intent in view.intents {
            cancelled(cancel)?;
            if intent
                .expected_sequence
                .is_some_and(|expected| expected >= view.sequence)
                || archived.contains(intent.operation_id.as_str())
                || reserved_revisions.contains(intent.revision_id.as_str())
                || (intent.previous_revision_id.is_none()
                    && reserved_events.contains(intent.event_id.as_str()))
                || !revisions.insert(intent.revision_id.as_str())
            {
                return Err(payload_error());
            }
        }
        views.push(view);
    }
    let ledger = &facts.ledger;
    if R::VERSION == Version::RestoredCsv {
        verify_csv_history(ledger, &views, cancel)?;
    }
    verify_segments(
        LedgerView {
            accounts: &ledger.accounts,
            categories: &ledger.categories,
            revisions: &ledger.revisions,
            selected: &ledger.selected,
            candidates: &ledger.candidates,
        },
        &views,
        months,
        cancel,
    )
}

fn verify_csv_history(
    ledger: &LedgerRows,
    segments: &[HistoryView<'_>],
    cancel: &AtomicBool,
) -> Result<()> {
    let mut operations = BTreeSet::new();
    let mut targets = BTreeSet::new();
    let mut sources = BTreeSet::new();
    let mut revisions = BTreeSet::new();
    let mut events = BTreeSet::new();
    for revision in &ledger.revisions {
        cancelled(cancel)?;
        revisions.insert(revision.id.as_str());
        events.insert(revision.event_id.as_str());
    }
    let mut has_restored_csv = false;
    for segment in segments {
        cancelled(cancel)?;
        for write in segment.intents {
            cancelled(cancel)?;
            if !operations.insert(write.operation_id.as_str()) {
                return Err(payload_error());
            }
        }
        let Some(imports) = segment.imports else {
            continue;
        };
        if !targets.insert(&imports.source_target_id) {
            return Err(payload_error());
        }
        if segment.source_schema.is_none() {
            if imports.tasks.is_empty()
                || !imports.undo_tasks.is_empty()
                || !imports.undo_rows.is_empty()
                || !imports.undo_batches.is_empty()
            {
                return Err(payload_error());
            }
            has_restored_csv = true;
        }
        for source in &imports.sources {
            cancelled(cancel)?;
            if !sources.insert((&source.namespace, &source.source_id)) {
                return Err(payload_error());
            }
        }
        // 已发布行由本段意图和原修订核对；只有未发布计划额外占用身份。
        let pending = imports
            .rows
            .iter()
            .filter(|row| row.outcome == ImportOutcome::Pending)
            .filter_map(|row| row.intent.as_ref())
            .chain(
                imports
                    .undo_rows
                    .iter()
                    .filter(|row| !row.deleted)
                    .map(|row| &row.intent),
            );
        for plan in pending {
            cancelled(cancel)?;
            if !operations.insert(plan.operation_id.as_str())
                || !revisions.insert(plan.revision_id.as_str())
                || (plan.previous_revision_id.is_none() && !events.insert(plan.event_id.as_str()))
            {
                return Err(payload_error());
            }
        }
    }
    if !has_restored_csv {
        return Err(payload_error());
    }
    Ok(())
}

pub(crate) fn decode<R: RestoredSegment>(
    payload: &[u8],
    limits: Limits,
    cancel: &AtomicBool,
) -> Result<RestoredContents<R>> {
    json::scan(payload, limits, cancel)?;
    let mut wire: Wire<R> = serde_json::from_slice(payload).map_err(|_| payload_error())?;
    let verification = json::checked_projection(&wire.verification, cancel, |months| {
        verify(&wire.facts, months, cancel)
    })?;
    sort_ledger(&mut wire.facts.ledger);
    Ok(RestoredContents {
        facts: wire.facts,
        verification,
    })
}

pub(super) fn sort_ledger(ledger: &mut LedgerRows) {
    ledger.accounts.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    ledger.categories.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    ledger.revisions.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    ledger
        .selected
        .sort_unstable_by(|a, b| a.event_id.cmp(&b.event_id));
    ledger
        .candidates
        .sort_unstable_by(|a, b| a.revision_id.cmp(&b.revision_id));
}

impl<R: RestoredSegment> RestoredContents<R> {
    pub(crate) fn from_rows(
        ledger: LedgerRows,
        history: Vec<Segment<R>>,
        months: &[String],
        cancel: &AtomicBool,
    ) -> Result<Self> {
        let facts = RestoredFacts {
            profile: R::PROFILE.into(),
            currency: "CNY".into(),
            minor_unit_scale: 2,
            remote_knowledge: RemoteKnowledge::Unknown,
            ledger,
            history,
        };
        let verification = verify(&facts, months, cancel)?;
        Ok(Self {
            facts,
            verification,
        })
    }

    pub(crate) fn encode(&self, limits: Limits, cancel: &AtomicBool) -> Result<Zeroizing<Vec<u8>>> {
        let bytes = Zeroizing::new(encode_contents(self, limits.payload_bytes, cancel).map_err(
            |error| {
                if error.code == "snapshot_limit" {
                    limit()
                } else {
                    error
                }
            },
        )?);
        json::scan(&bytes, limits, cancel)?;
        Ok(bytes)
    }
}

pub(crate) fn seal<R: RestoredSegment>(
    contents: RestoredContents<R>,
    password: &[u8],
    limits: Limits,
    cancel: &AtomicBool,
) -> Result<SealedArchive> {
    seal_with(
        &contents,
        password,
        limits,
        cancel,
        &Entropy::random()?,
        |_| Ok(()),
    )
}

pub(super) fn seal_with<R: RestoredSegment>(
    contents: &RestoredContents<R>,
    password: &[u8],
    limits: Limits,
    cancel: &AtomicBool,
    entropy: &Entropy,
    observe: impl FnMut(Point) -> Result<()>,
) -> Result<SealedArchive> {
    limits.validate()?;
    cancelled(cancel)?;
    crypto::validate_password(password)?;
    let payload = contents.encode(limits, cancel)?;
    let manifest = manifest_for(&contents.facts, &payload, limits)?;
    seal_payload(
        R::VERSION,
        &payload,
        &manifest,
        password,
        cancel,
        entropy,
        observe,
    )
}

pub(super) fn decode_body<R: RestoredSegment>(
    body: &[u8],
    limits: Limits,
    cancel: &AtomicBool,
) -> Result<RestoredContents<R>> {
    let payload = &body[128..body.len() - 8];
    let contents = decode(payload, limits, cancel)?;
    if body[4..120] != manifest_for(&contents.facts, payload, limits)? {
        return Err(payload_error());
    }
    Ok(contents)
}

pub(crate) fn open(
    input: &[u8],
    password: &[u8],
    limits: Limits,
    cancel: &AtomicBool,
) -> Result<Opened> {
    open_observed::<RestoredWrites>(input, password, limits, cancel, |_| Ok(()))
}

pub(crate) fn verify_readback(
    input: &[u8],
    password: &[u8],
    limits: Limits,
    cancel: &AtomicBool,
) -> Result<()> {
    #[cfg(not(target_os = "ios"))]
    if Version::read_minor(input, Version::RestoredCsv) == Some(Version::RestoredCsv) {
        open_observed::<CsvSegment>(input, password, limits, cancel, |_| Ok(()))?;
        return Ok(());
    }
    open(input, password, limits, cancel)?;
    Ok(())
}

pub(crate) fn open_segmented<R: RestoredSegment>(
    input: &[u8],
    password: &[u8],
    limits: Limits,
    cancel: &AtomicBool,
    expected_id: &[u8; 16],
) -> Result<RestoredContents<R>> {
    match open_observed::<R>(input, password, limits, cancel, |_| Ok(()))? {
        Opened::Restored(opened) if &opened.id == expected_id => Ok(opened.contents),
        _ => Err(payload_error()),
    }
}

fn open_observed<R: RestoredSegment>(
    input: &[u8],
    password: &[u8],
    limits: Limits,
    cancel: &AtomicBool,
    mut observe: impl FnMut(Point) -> Result<()>,
) -> Result<Opened<R>> {
    let (header, body) = open_payload(input, password, limits, cancel, R::VERSION, &mut observe)?;
    let id = header.id();
    let opened = match header.version {
        Version::Legacy => Opened::Legacy(Box::new(OpenedArchive {
            id,
            contents: decode_legacy(&body, limits, cancel)?,
        })),
        version if version == R::VERSION => Opened::Restored(Box::new(OpenedRestored {
            id,
            contents: decode_body(&body, limits, cancel)?,
        })),
        _ => return Err(payload_error()),
    };
    observe(Point::AfterJson)?;
    cancelled(cancel)?;
    observe(Point::Complete)?;
    cancelled(cancel)?;
    Ok(opened)
}
