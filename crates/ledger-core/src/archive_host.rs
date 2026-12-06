//! 宿主分段归档实验。解封交付已核对的逻辑载荷，保存时根据恢复段实际携带的任务选择格式。
use super::restored::{self, RestoredContents, RestoredSegment, RestoredWrites, Segment};
use super::*;
use crate::logical_snapshot::ImportHistory;
use crate::store::{
    Snapshot, Write,
    snapshot_store::{validate::HistoryView, validate_months},
};
use serde::{Deserialize, Serialize};

pub use crate::store::snapshot_store::materialized::LedgerRows;
pub type History = Segment<CsvSegment>;

/// 每一代恢复后的本地序号、已提交意图和登记过的导入任务。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CsvSegment {
    pub sequence: i64,
    pub intent_history: Vec<Write>,
    #[serde(deserialize_with = "restored::nullable_imports")]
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

/// 宿主当前账务图及只读的继承历史；调用方另提供本次活动段。
pub struct RestoredLedger {
    pub ledger: LedgerRows,
    pub inherited: Vec<History>,
}

impl RestoredLedger {
    pub fn seal(
        mut self,
        current: CsvSegment,
        months: &[String],
        password: &[u8],
        limits: Limits,
        cancel: &AtomicBool,
    ) -> Result<SealedArchive> {
        limits.validate()?;
        cancelled(cancel)?;
        crypto::validate_password(password)?;
        validate_months(months, cancel)?;
        restored::append_restored(&mut self.inherited, current);
        restored::record_counts(&self.ledger, &self.inherited, limits)?;
        restored::sort_ledger(&mut self.ledger);
        if self
            .inherited
            .iter()
            .any(|s| matches!(s, History::Restored(r) if r.imports.is_some()))
        {
            let contents =
                RestoredContents::from_rows(self.ledger, self.inherited, months, cancel)?;
            return restored::seal(contents, password, limits, cancel);
        }
        let history = self
            .inherited
            .into_iter()
            .map(|segment| {
                map_restored(segment, |segment| RestoredWrites {
                    sequence: segment.sequence,
                    intent_history: segment.intent_history,
                })
            })
            .collect();
        let contents = RestoredContents::from_rows(self.ledger, history, months, cancel)?;
        restored::seal(contents, password, limits, cancel)
    }
}

fn map_restored<R, T>(segment: Segment<R>, map: impl FnOnce(R) -> T) -> Segment<T> {
    match segment {
        Segment::Legacy {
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
        Segment::Restored(tail) => Segment::Restored(map(tail)),
    }
}

/// 已通过认证及投影核对的内存账簿。继承历史可直接交给下一次宿主封装。
pub struct OpenedLedger {
    pub snapshot: RestoredLedger,
    pub verification: Snapshot,
}

/// 按各自的线格式严格解码，旧恢复段在内存中显式标为没有导入历史。
pub fn open(
    input: &[u8],
    password: &[u8],
    limits: Limits,
    cancel: &AtomicBool,
) -> Result<OpenedLedger> {
    let (header, body) = open_payload(
        input,
        password,
        limits,
        cancel,
        Version::RestoredCsv,
        &mut |_| Ok(()),
    )?;
    let (ledger, inherited, verification) = match header.version {
        Version::Legacy => {
            let opened = decode_legacy(&body, limits, cancel)?;
            let facts = opened.facts;
            let ledger = LedgerRows {
                accounts: facts.accounts,
                categories: facts.categories,
                revisions: facts.revisions,
                selected: facts.selected,
                candidates: facts.candidates,
            };
            let history = vec![Segment::Legacy {
                source_schema: facts.source_schema,
                sequence: facts.sequence,
                intent_history: facts.intent_history,
                imports: facts.imports.map(Box::new),
            }];
            (ledger, history, opened.verification)
        }
        Version::Restored => {
            let opened = restored::decode_body::<RestoredWrites>(&body, limits, cancel)?;
            let history = opened
                .facts
                .history
                .into_iter()
                .map(|s| {
                    map_restored(s, |tail| CsvSegment {
                        sequence: tail.sequence,
                        intent_history: tail.intent_history,
                        imports: None,
                    })
                })
                .collect();
            (opened.facts.ledger, history, opened.verification)
        }
        Version::RestoredCsv => {
            let opened = restored::decode_body::<CsvSegment>(&body, limits, cancel)?;
            (
                opened.facts.ledger,
                opened.facts.history,
                opened.verification,
            )
        }
    };
    cancelled(cancel)?;
    Ok(OpenedLedger {
        snapshot: RestoredLedger { ledger, inherited },
        verification,
    })
}
