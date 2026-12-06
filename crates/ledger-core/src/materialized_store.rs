//! 恢复候选布局。账务事实共用 Store，原意图与任务只作历史。
use super::*;
use crate::archive_container::restored::History as Segment;
use crate::archive_container::{Limits as ArchiveLimits, Version, json::scan};
use crate::restore_stage::Ticket;
use sha2::{Digest, Sha256};

#[path = "restored_snapshot.rs"]
mod restored_snapshot;
#[cfg(all(test, unix))]
pub(crate) use restored_snapshot::CapturePoint;
pub(crate) use restored_snapshot::{capture, check_local_save};
#[path = "materialized_roundtrip.rs"]
mod materialized_roundtrip;
use materialized_roundtrip::check_segment_indexes;
use materialized_roundtrip::read_segments;
pub(crate) use materialized_roundtrip::{inspect_restored_ready, prepare_restored, write_restored};

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[path = "selected_csv_upgrade.rs"]
mod selected_csv_upgrade;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) use selected_csv_upgrade::upgrade;

const SELECTED_CSV_VERSION: i64 = 1008;
const LEGACY_VERSION: i64 = 1002;
const CAPTURE_VERSION: i64 = 1003;
const RESTORED_VERSION: i64 = 1005;
const RESTORED_CSV_VERSION: i64 = 1007;

fn segmented_layout(version: Version) -> Result<i64> {
    match version {
        Version::Restored => Ok(RESTORED_VERSION),
        Version::RestoredCsv => Ok(RESTORED_CSV_VERSION),
        _ => Err(mismatch()),
    }
}
const SCHEMA: &str = "
    CREATE TABLE materialization (
        id INTEGER PRIMARY KEY CHECK(id=1), target TEXT NOT NULL, stage TEXT NOT NULL,
        history TEXT, digest TEXT, CHECK((history IS NULL) = (digest IS NULL)));
    CREATE TABLE archived_operations (id TEXT PRIMARY KEY);";
const CAPTURE_SCHEMA: &str = "
    ALTER TABLE materialization ADD COLUMN history_digest TEXT;
    CREATE TABLE archived_revisions (id TEXT PRIMARY KEY);
    CREATE TABLE archived_events (id TEXT PRIMARY KEY);";
const CONTENT_TABLES: [&str; 8] = [
    "accounts",
    "categories",
    "revisions",
    "selected",
    "candidates",
    "outbox",
    "csv_sources",
    "archived_operations",
];

fn check_capture_columns(connection: &Connection, cancel: &AtomicBool) -> Result<()> {
    for table in CONTENT_TABLES.into_iter().chain([
        "metadata",
        "materialization",
        "archived_revisions",
        "archived_events",
    ]) {
        check_columns(connection, table, cancel)?;
    }
    Ok(())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct History<I, C> {
    source_schema: i64,
    sequence: i64,
    months: Vec<String>,
    intents: I,
    imports: C,
}

type StoredHistory = History<Vec<Write>, Option<ImportHistory>>;

pub(crate) fn mismatch() -> CoreError {
    CoreError::new(
        "materialization_mismatch",
        "物化目标或已登记事实不一致，保留原库与现场",
    )
}

fn version(connection: &Connection) -> Result<i64> {
    connection
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(db_error)
}

pub(crate) fn supports_version(version: i64) -> bool {
    version == LEGACY_VERSION || has_history_digest(version)
}

fn has_history_digest(version: i64) -> bool {
    matches!(
        version,
        CAPTURE_VERSION | RESTORED_VERSION | RESTORED_CSV_VERSION | SELECTED_CSV_VERSION
    )
}

/// 当前布局只完成升级。归档必须对尚未支持捕获的活动任务显式报错。
fn selected_csv_target(connection: &Connection) -> Result<String> {
    let id: String = connection
        .query_row(
            "SELECT target_id FROM csv_context WHERE id=1 AND length(CAST(target_id AS BLOB))=32",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    valid_id(&id)?;
    let unexpected: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM csv_context WHERE id!=1)
             OR EXISTS(SELECT 1 FROM csv_tasks) OR EXISTS(SELECT 1 FROM csv_rows)
             OR EXISTS(SELECT 1 FROM csv_batches)",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)?;
    if unexpected {
        return Err(mismatch());
    }
    Ok(id)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn selected_csv_storage(store: &Store) -> Result<(i64, Option<String>)> {
    let layout = version(&store.connection)?;
    let target = if layout == SELECTED_CSV_VERSION {
        Some(selected_csv_target(&store.connection)?)
    } else {
        None
    };
    Ok((layout, target))
}

fn bounded<T: Serialize>(
    value: &T,
    limits: ArchiveLimits,
    cancel: &AtomicBool,
) -> Result<Zeroizing<Vec<u8>>> {
    Ok(Zeroizing::new(encode_contents(
        value,
        limits.payload_bytes,
        cancel,
    )?))
}

fn json_text<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(|_| mismatch())
}

fn recorded_target(connection: &Connection) -> Result<String> {
    connection
        .query_row(
            "SELECT target FROM materialization WHERE id=1 AND length(CAST(target AS BLOB))<=4096",
            [],
            |row| row.get(0),
        )
        .map_err(db_error)
}

fn binding(store: &Store, ticket: &Ticket, device: &str) -> Result<()> {
    let version = version(&store.connection)?;
    let matches_ticket = match ticket.version {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        Version::Legacy | Version::Restored if version == SELECTED_CSV_VERSION => true,
        Version::Legacy => matches!(version, LEGACY_VERSION | CAPTURE_VERSION),
        kind => version == segmented_layout(kind)?,
    };
    if !matches_ticket {
        return Err(mismatch());
    }
    store.verify_bootstrap(ticket.target_id(), device)?;
    let connection = &store.connection;
    if recorded_target(connection)? != json_text(ticket)? {
        return Err(mismatch());
    }
    let mut expected = BTreeSet::from(CONTENT_TABLES);
    expected.extend([
        "metadata",
        "bootstrap_identity",
        "bootstrap_fixture",
        "materialization",
    ]);
    if has_history_digest(version) {
        expected.extend(["archived_revisions", "archived_events"]);
    }
    if version == SELECTED_CSV_VERSION {
        expected.extend(["csv_context", "csv_tasks", "csv_rows", "csv_batches"]);
    }
    let mut statement = connection
        .prepare("SELECT type, name FROM sqlite_schema WHERE sql IS NOT NULL")
        .map_err(db_error)?;
    let mut rows = statement.query([]).map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        let name: &str = row
            .get_ref(1)
            .map_err(db_error)?
            .as_str()
            .map_err(|_| mismatch())?;
        if row.get_ref(0).map_err(db_error)?.as_str() != Ok("table") || !expected.remove(name) {
            return Err(mismatch());
        }
    }
    if !expected.is_empty() {
        return Err(mismatch());
    }
    Ok(())
}

pub(crate) fn open(
    path: &Path,
    key: &DbKey,
    ticket: &Ticket,
    device: &str,
    readonly: bool,
) -> Result<Store> {
    if !readonly {
        ticket.require_selectable()?;
    }
    let store = Store::connect(path, key, readonly)?;
    binding(&store, ticket, device)?;
    Ok(store)
}

pub(crate) fn prepare(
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
        CAPTURE_VERSION,
    )
}

fn prepare_layout(
    path: &Path,
    key: &DbKey,
    ticket: &Ticket,
    device: &str,
    stage: &Ticket,
    can_initialize: bool,
    layout: i64,
) -> Result<Store> {
    let mut store = Store::connect(path, key, false)?;
    if version(&store.connection)? == 0 && can_initialize {
        let tx = store
            .connection
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let objects: i64 = tx
            .query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))
            .map_err(db_error)?;
        if objects != 0 {
            return Err(mismatch());
        }
        tx.execute_batch(LEDGER_SCHEMA).map_err(db_error)?;
        tx.execute_batch(csv_store::SOURCE_SCHEMA)
            .map_err(db_error)?;
        tx.execute_batch(SCHEMA).map_err(db_error)?;
        tx.execute_batch(CAPTURE_SCHEMA).map_err(db_error)?;
        Store::insert_bootstrap(&tx, ticket.target_id(), device)?;
        tx.execute(
            "INSERT INTO materialization(id,target,stage) VALUES(1,?1,?2)",
            params![json_text(ticket)?, json_text(stage)?],
        )
        .map_err(db_error)?;
        tx.pragma_update(None, "user_version", layout)
            .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
    }
    binding(&store, ticket, device)?;
    let actual = version(&store.connection)?;
    if actual != layout && !(layout == CAPTURE_VERSION && actual == LEGACY_VERSION) {
        return Err(mismatch());
    }
    verify_stage(&store, stage)?;
    Ok(store)
}

pub(crate) fn verify_stage(store: &Store, stage: &Ticket) -> Result<()> {
    let recorded_stage: String = store
        .connection
        .query_row(
            "SELECT stage FROM materialization WHERE id=1 AND length(CAST(stage AS BLOB))<=4096",
            [],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    if recorded_stage != json_text(stage)? {
        return Err(mismatch());
    }
    Ok(())
}

fn ordered<T>(values: &[T], key: impl Fn(&T) -> &str) -> Vec<&T> {
    let mut order: Vec<_> = values.iter().collect();
    order.sort_unstable_by(|a, b| key(a).cmp(key(b)));
    order
}

pub(crate) fn digest(
    contents: &Contents,
    limits: ArchiveLimits,
    cancel: &AtomicBool,
) -> Result<[u8; 32]> {
    let f = &contents.facts;
    // 对事实按稳定 ID 比较，不依赖归档集合的物理排列。
    let canonical = (
        f.source_schema,
        f.sequence,
        ordered(&f.accounts, |r| &r.id),
        ordered(&f.categories, |r| &r.id),
        ordered(&f.revisions, |r| &r.id),
        ordered(&f.selected, |r| &r.event_id),
        ordered(&f.candidates, |r| &r.revision_id),
        &f.intent_history,
        &f.imports,
        &contents.verification,
    );
    Ok(Sha256::digest(bounded(&canonical, limits, cancel)?.as_slice()).into())
}

pub(crate) fn archived_operations<'a>(
    intents: &'a [Write],
    imports: Option<&'a ImportHistory>,
) -> BTreeSet<&'a str> {
    intents
        .iter()
        .chain(
            imports
                .iter()
                .flat_map(|i| i.rows.iter().filter_map(|r| r.intent.as_ref())),
        )
        .chain(
            imports
                .iter()
                .flat_map(|i| i.undo_rows.iter().map(|r| &r.intent)),
        )
        .map(|intent| intent.operation_id.as_str())
        .collect()
}

pub(crate) fn reserved_ids(imports: Option<&ImportHistory>) -> [(&'static str, BTreeSet<&str>); 2] {
    let pending_imports = imports
        .iter()
        .flat_map(|history| &history.rows)
        .filter(|row| matches!(row.outcome, ImportOutcome::Pending))
        .filter_map(|row| row.intent.as_ref());
    let pending_undos = imports
        .iter()
        .flat_map(|history| &history.undo_rows)
        .filter(|row| !row.deleted)
        .map(|row| &row.intent);
    [
        (
            "archived_revisions",
            pending_imports
                .clone()
                .chain(pending_undos)
                .map(|intent| intent.revision_id.as_str())
                .collect(),
        ),
        (
            "archived_events",
            pending_imports
                .map(|intent| intent.event_id.as_str())
                .collect(),
        ),
    ]
}

pub(crate) fn check_new_write(connection: &Connection, write: &Write) -> Result<()> {
    let version = version(connection)?;
    if supports_version(version) {
        let archived: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM archived_operations WHERE id=?1)",
                [&write.operation_id],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        if archived {
            return Err(CoreError::new(
                "archived_operation",
                "恢复历史中的操作身份不能用于新写入",
            ));
        }
    }
    if has_history_digest(version) {
        let reserved: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM archived_revisions WHERE id=?1)
                    OR (?3 AND EXISTS(SELECT 1 FROM archived_events WHERE id=?2))",
                params![
                    write.revision_id,
                    write.event_id,
                    write.previous_revision_id.is_none()
                ],
                |r| r.get(0),
            )
            .map_err(db_error)?;
        if reserved {
            return Err(CoreError::new(
                "archived_plan_identity",
                "恢复历史中未提交计划的身份不能用于新写入",
            ));
        }
    }
    Ok(())
}

pub(crate) fn write(
    store: &mut Store,
    source: &Contents,
    limits: ArchiveLimits,
    cancel: &AtomicBool,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    let facts = &source.facts;
    let history = History {
        source_schema: facts.source_schema,
        sequence: facts.sequence,
        months: source
            .verification
            .projection
            .monthly_reports
            .keys()
            .cloned()
            .collect(),
        intents: &facts.intent_history,
        imports: &facts.imports,
    };
    let encoded = bounded(&history, limits, cancel)?;
    write_records(
        store,
        Materialization {
            ledger: validate::LedgerView {
                accounts: &facts.accounts,
                categories: &facts.categories,
                revisions: &facts.revisions,
                selected: &facts.selected,
                candidates: &facts.candidates,
            },
            indexes: IdentityIndexes::collect([(
                &facts.intent_history[..],
                facts.imports.as_ref(),
            )]),
            history: std::str::from_utf8(&encoded).map_err(|_| mismatch())?,
            digest: crate::crypto::hex(&digest(source, limits, cancel)?),
        },
        cancel,
        before_commit,
    )
}

struct Materialization<'a> {
    ledger: validate::LedgerView<'a>,
    indexes: IdentityIndexes<'a>,
    history: &'a str,
    digest: String,
}

fn write_records(
    store: &mut Store,
    records: Materialization<'_>,
    cancel: &AtomicBool,
    before_commit: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    let tx = store
        .connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(db_error)?;
    let written: bool = tx
        .query_row(
            "SELECT history IS NOT NULL FROM materialization WHERE id=1",
            [],
            |r| r.get(0),
        )
        .map_err(db_error)?;
    if written {
        return Ok(false);
    }
    let capture_layout = has_history_digest(version(&tx)?);
    for table in CONTENT_TABLES {
        let has_rows: bool = tx
            .query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table})"), [], |r| {
                r.get(0)
            })
            .map_err(db_error)?;
        if has_rows {
            return Err(mismatch());
        }
    }
    write_ledger(&tx, records.ledger, cancel)?;
    for source in &records.indexes.sources {
        cancelled(cancel)?;
        tx.execute(
            "INSERT INTO csv_sources VALUES(?1,?2,?3,?4,?5)",
            params![
                source.namespace,
                source.source_id,
                json_text(&source.event)?,
                source.event_id,
                source.revision_id
            ],
        )
        .map_err(db_error)?;
    }
    for id in &records.indexes.operations {
        cancelled(cancel)?;
        tx.execute("INSERT INTO archived_operations VALUES(?1)", [id])
            .map_err(db_error)?;
    }
    if capture_layout {
        for (table, ids) in records.indexes.reservations() {
            let has_rows: bool = tx
                .query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table})"), [], |r| {
                    r.get(0)
                })
                .map_err(db_error)?;
            if has_rows {
                return Err(mismatch());
            }
            for id in ids {
                cancelled(cancel)?;
                tx.execute(&format!("INSERT INTO {table} VALUES(?1)"), [id])
                    .map_err(db_error)?;
            }
        }
        tx.execute(
            "UPDATE materialization SET history_digest=?1 WHERE id=1",
            [history_digest(records.history)],
        )
        .map_err(db_error)?;
    }
    tx.execute(
        "UPDATE materialization SET history=?1,digest=?2 WHERE id=1",
        params![records.history, records.digest],
    )
    .map_err(db_error)?;
    before_commit()?;
    cancelled(cancel)?;
    tx.commit().map_err(db_error)?;
    Ok(true)
}

fn write_ledger(
    connection: &Connection,
    facts: validate::LedgerView<'_>,
    cancel: &AtomicBool,
) -> Result<()> {
    for (table, values) in [
        ("accounts", facts.accounts),
        ("categories", facts.categories),
    ] {
        for value in values {
            cancelled(cancel)?;
            connection
                .execute(
                    &format!("INSERT INTO {table} VALUES(?1,?2,?3,?4)"),
                    params![value.id, value.kind, value.name, value.archived],
                )
                .map_err(db_error)?;
        }
    }
    for revision in facts.revisions {
        cancelled(cancel)?;
        connection
            .execute(
                "INSERT INTO revisions VALUES(?1,?2,?3,?4)",
                params![
                    revision.id,
                    revision.event_id,
                    revision.predecessor,
                    revision.event.as_ref().map(json_text).transpose()?
                ],
            )
            .map_err(db_error)?;
    }
    for value in facts.selected {
        cancelled(cancel)?;
        connection
            .execute(
                "INSERT INTO selected VALUES(?1,?2)",
                params![value.event_id, value.revision_id],
            )
            .map_err(db_error)?;
    }
    for value in facts.candidates {
        cancelled(cancel)?;
        connection
            .execute(
                "INSERT INTO candidates VALUES(?1,?2)",
                params![value.revision_id, value.event_id],
            )
            .map_err(db_error)?;
    }
    Ok(())
}

fn history_digest(history: &str) -> String {
    crate::crypto::hex(&Sha256::digest(history.as_bytes()))
}

fn read_history(
    connection: &Connection,
    layout: i64,
    limits: ArchiveLimits,
    budget: &mut Budget<'_>,
) -> Result<(StoredHistory, String)> {
    let (history, digest) = history_record(connection, layout, limits, budget)?;
    Ok((json(&history)?, digest))
}

fn history_record(
    connection: &Connection,
    layout: i64,
    limits: ArchiveLimits,
    budget: &mut Budget<'_>,
) -> Result<(Zeroizing<String>, String)> {
    let sql = if has_history_digest(layout) {
        "SELECT history,digest,history_digest FROM materialization WHERE id=1"
    } else {
        "SELECT history,digest FROM materialization WHERE id=1"
    };
    let mut statement = connection.prepare(sql).map_err(db_error)?;
    let mut rows = statement.query([]).map_err(db_error)?;
    let row = rows.next().map_err(db_error)?.ok_or_else(mismatch)?;
    let history = Zeroizing::new(text(row, 0, budget)?);
    let expected = text(row, 1, budget)?;
    if expected.len() != 64 {
        return Err(mismatch());
    }
    if has_history_digest(layout) && text(row, 2, budget)? != history_digest(&history) {
        return Err(mismatch());
    }
    scan(history.as_bytes(), limits, budget.cancel)?;
    Ok((history, expected))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerRows {
    pub accounts: Vec<Reference>,
    pub categories: Vec<Reference>,
    pub revisions: Vec<Revision>,
    pub selected: Vec<Selection>,
    pub candidates: Vec<Selection>,
}

fn read_ledger(connection: &Connection, budget: &mut Budget<'_>) -> Result<LedgerRows> {
    Ok(LedgerRows {
        accounts: references(
            connection,
            "SELECT id,kind,name,archived FROM accounts ORDER BY id",
            budget,
        )?,
        categories: references(
            connection,
            "SELECT id,kind,name,archived FROM categories ORDER BY id",
            budget,
        )?,
        revisions: revisions(connection, budget)?,
        selected: selections(
            connection,
            "SELECT event_id,revision_id FROM selected ORDER BY event_id",
            budget,
        )?,
        candidates: selections(
            connection,
            "SELECT event_id,revision_id FROM candidates ORDER BY revision_id",
            budget,
        )?,
    })
}

fn materialization_budget(limits: ArchiveLimits, cancel: &AtomicBool) -> Budget<'_> {
    Budget {
        limits: Limits {
            rows: limits.records,
            bytes: limits.payload_bytes,
        },
        rows: 0,
        bytes: 0,
        cancel,
    }
}

pub(crate) fn inspect_ready(
    store: &Store,
    limits: ArchiveLimits,
    cancel: &AtomicBool,
) -> Result<Contents> {
    let tx = store.connection.unchecked_transaction().map_err(db_error)?;
    require_empty_queue(&tx)?;
    let layout = version(&tx)?;
    match layout {
        LEGACY_VERSION => {}
        CAPTURE_VERSION => check_capture_columns(&tx, cancel)?,
        _ => return Err(mismatch()),
    }
    let (history, expected) = read_history(
        &tx,
        layout,
        limits,
        &mut materialization_budget(limits, cancel),
    )?;
    let mut budget = materialization_budget(limits, cancel);
    let ledger = read_ledger(&tx, &mut budget)?;
    check_indexes(&tx, layout, &history, &[], &mut budget)?;
    let facts = Facts {
        profile: PROFILE.into(),
        source_schema: history.source_schema,
        sequence: history.sequence,
        currency: "CNY".into(),
        minor_unit_scale: 2,
        remote_knowledge: RemoteKnowledge::Unknown,
        accounts: ledger.accounts,
        categories: ledger.categories,
        revisions: ledger.revisions,
        selected: ledger.selected,
        candidates: ledger.candidates,
        intent_history: history.intents,
        imports: history.imports,
    };
    let verification = validate::verify(&facts, &history.months, cancel)?;
    let contents = Contents {
        facts,
        verification,
    };
    if expected != crate::crypto::hex(&digest(&contents, limits, cancel)?) {
        return Err(mismatch());
    }
    tx.commit().map_err(db_error)?;
    Ok(contents)
}

fn require_empty_queue(connection: &Connection) -> Result<()> {
    let sequence: i64 = connection
        .query_row("SELECT sequence FROM metadata WHERE id=1", [], |r| r.get(0))
        .map_err(db_error)?;
    let queued: bool = connection
        .query_row("SELECT EXISTS(SELECT 1 FROM outbox)", [], |r| r.get(0))
        .map_err(db_error)?;
    if sequence != 0 || queued {
        return Err(mismatch());
    }
    Ok(())
}

#[cfg(all(test, unix))]
pub(crate) fn has_restored_history(store: &Store) -> Result<bool> {
    Ok(version(&store.connection)? == RESTORED_VERSION)
}

fn check_ids(
    connection: &Connection,
    table: &str,
    expected: &BTreeSet<&str>,
    budget: &mut Budget<'_>,
) -> Result<()> {
    let actual = collect(
        connection,
        &format!("SELECT id FROM {table} ORDER BY id"),
        budget,
        |r, b| text(r, 0, b),
    )?;
    if !actual
        .iter()
        .map(String::as_str)
        .eq(expected.iter().copied())
    {
        return Err(mismatch());
    }
    Ok(())
}

/// 从每一段的原始计划和已发布证据重建候选库的只读索引。
#[derive(Default)]
struct IdentityIndexes<'a> {
    operations: BTreeSet<&'a str>,
    revisions: BTreeSet<&'a str>,
    events: BTreeSet<&'a str>,
    sources: Vec<&'a Source>,
}

impl<'a> IdentityIndexes<'a> {
    fn collect(
        segments: impl IntoIterator<Item = (&'a [Write], Option<&'a ImportHistory>)>,
    ) -> Self {
        let mut indexes = Self::default();
        for (intents, imports) in segments {
            indexes
                .operations
                .extend(archived_operations(intents, imports));
            if let Some(history) = imports {
                let [(_, revisions), (_, events)] = reserved_ids(Some(history));
                indexes.revisions.extend(revisions);
                indexes.events.extend(events);
                indexes.sources.extend(&history.sources);
            }
        }
        indexes.sources.sort_unstable_by(|a, b| {
            (&a.namespace, &a.source_id).cmp(&(&b.namespace, &b.source_id))
        });
        indexes
    }

    fn reservations(&self) -> [(&'static str, &BTreeSet<&'a str>); 2] {
        [
            ("archived_revisions", &self.revisions),
            ("archived_events", &self.events),
        ]
    }
}

fn check_indexes(
    connection: &Connection,
    layout: i64,
    history: &StoredHistory,
    local: &[Write],
    budget: &mut Budget<'_>,
) -> Result<()> {
    let imports = history.imports.as_ref();
    check_identity_indexes(
        connection,
        layout,
        &IdentityIndexes::collect([(&history.intents[..], imports)]),
        local,
        budget,
    )
}

fn check_identity_indexes(
    connection: &Connection,
    layout: i64,
    indexes: &IdentityIndexes<'_>,
    local: &[Write],
    budget: &mut Budget<'_>,
) -> Result<()> {
    check_ids(
        connection,
        "archived_operations",
        &indexes.operations,
        budget,
    )?;
    if local
        .iter()
        .any(|intent| indexes.operations.contains(intent.operation_id.as_str()))
    {
        return Err(mismatch());
    }
    if has_history_digest(layout) {
        for (table, ids) in indexes.reservations() {
            check_ids(connection, table, ids, budget)?;
        }
        if local.iter().any(|intent| {
            indexes.revisions.contains(intent.revision_id.as_str())
                || (intent.previous_revision_id.is_none()
                    && indexes.events.contains(intent.event_id.as_str()))
        }) {
            return Err(mismatch());
        }
    }
    let sources = collect(
        connection,
        "SELECT namespace,source_id,payload,event_id,revision_id FROM csv_sources ORDER BY namespace,source_id",
        budget,
        |r, b| {
            Ok(Source {
                namespace: text(r, 0, b)?,
                source_id: text(r, 1, b)?,
                event: json(&text(r, 2, b)?)?,
                event_id: text(r, 3, b)?,
                revision_id: text(r, 4, b)?,
            })
        },
    )?;
    if sources.len() != indexes.sources.len()
        || sources.iter().zip(&indexes.sources).any(|(a, b)| {
            a.namespace != b.namespace
                || a.source_id != b.source_id
                || a.event != b.event
                || a.event_id != b.event_id
                || a.revision_id != b.revision_id
        })
    {
        return Err(mismatch());
    }
    Ok(())
}

#[cfg(all(test, unix))]
pub(crate) fn preview(
    store: &Store,
    bytes: &[u8],
    mapping: &Mapping,
    cancel: &AtomicBool,
) -> Result<crate::csv_import::Preview> {
    let mut preview = crate::csv_import::preview(store, bytes, mapping, cancel)?;
    let tx = store.connection.unchecked_transaction().map_err(db_error)?;
    csv_store::inspect_preview_sources(&tx, &mut preview, &mapping.source_namespace)?;
    cancelled(cancel)?;
    tx.commit().map_err(db_error)?;
    Ok(preview)
}
