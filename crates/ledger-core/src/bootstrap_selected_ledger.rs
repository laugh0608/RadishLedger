//! 只允许已确认选择读写。账务事务、查询和恢复归档共用现有核心。
use super::restore_candidate::Registration;
use super::{LedgerCommand, Point, Reply, archive, decode, encode, restore_selection};
use crate::Result;
use crate::archive_container::{
    CANDIDATE_LIMITS,
    restored::{RestoredContents, RestoredSegment},
};
use crate::bootstrap_files as files;
use crate::crypto::{self, Envelope, Secret};
use crate::csv_import::mobile as csv;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::store::ImportPoint;
use crate::store::{Store, local_ledger::BookView, snapshot_store::materialized};
use serde::Deserialize;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Operation {
    ReadEntries {
        index: u32,
        sequence: i64,
    },
    ReadMonth {
        month: String,
        sequence: i64,
    },
    CsvReferences,
    PreviewCsv {
        preview: csv::Request,
    },
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    CsvImport {
        operation: csv::import::Operation,
    },
    SaveLocal {
        command: LedgerCommand,
    },
    PrepareArchive {
        stage: String,
        archive_bytes: usize,
    },
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    UpgradeCsvStorage {
        input_directory: Option<PathBuf>,
        stage: String,
        archive_bytes: usize,
    },
}

struct Receipt {
    path: PathBuf,
    aad: Vec<u8>,
    key: Secret,
}

impl Receipt {
    fn new(directory: &Path, candidate: &str, selection: &str, input: &[u8]) -> Result<Self> {
        let key = crypto::derive(
            input,
            selection.as_bytes(),
            b"radishledger/selected-ledger/v1/local-save",
        )?;
        Ok(Self {
            path: directory.join(format!("restore-save-{selection}.json")),
            aad: encode(&(candidate, selection))?,
            key,
        })
    }

    fn latest(&self, store: &Store) -> Result<Option<bool>> {
        if !files::exists(&self.path)? {
            return Ok(None);
        }
        let envelope: Envelope = decode(&files::read(&self.path, files::MAX_BOOTSTRAP)?)?;
        let attempt = crypto::unseal(self.key.as_ref(), &envelope, &self.aad)?;
        store.local_save_committed(*attempt).map(Some)
    }

    fn remember(&self, attempt: [u8; 32]) -> Result<()> {
        let envelope = crypto::seal(self.key.as_ref(), &attempt, &self.aad)?;
        files::publish(&self.path, &encode(&envelope)?, files::exists(&self.path)?)
    }
}

fn book_report(report: &mut Value, book: BookView, last_save: Option<bool>) {
    report["ready"] = json!(true);
    report["book"] = json!(book);
    report["lastSaveCommitted"] = json!(last_save);
}

fn selected_report<R: RestoredSegment>(
    data: &RestoredContents<R>,
    ticket: &crate::restore_stage::Ticket,
) -> Result<Value> {
    let mut report = archive::roundtrip_report(data, ticket);
    let (local, inherited) = data
        .facts
        .history
        .split_last()
        .ok_or_else(materialized::mismatch)?;
    report["intents"] = json!(
        inherited
            .iter()
            .map(|segment| segment.view().intents.len())
            .sum::<usize>()
    );
    report["activeQueueCount"] = json!(local.view().intents.len());
    Ok(report)
}

pub(super) fn inspect(
    directory: &Path,
    registration: &Registration,
    selection: &str,
    input: &[u8],
) -> Result<Reply> {
    let candidate = registration.ticket().task_id();
    let receipt = Receipt::new(directory, candidate, selection, input)?;
    registration.with_store(directory, input, false, |store| {
        let data = materialized::capture(
            &store,
            &[],
            CANDIDATE_LIMITS,
            &AtomicBool::new(false),
            |_| Ok(()),
        )?;
        let mut report = match data {
            materialized::Captured::Writes(data) => selected_report(&data, registration.ticket())?,
            materialized::Captured::Csv(data) => selected_report(&data, registration.ticket())?,
        };
        report["candidate"] = json!(candidate);
        report["selection"] = json!(selection);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let (version, target) = materialized::selected_csv_storage(&store)?;
            report["schemaVersion"] = json!(version);
            report["csvTargetId"] = json!(target);
        }
        let last_save = receipt.latest(&store)?;
        match store.local_book() {
            Ok(book) => book_report(&mut report, book, last_save),
            Err(error) if error.code == "local_reference_limit" => {
                report["ready"] = json!(true);
                report["bookUnavailable"] = json!(error.code);
                report["lastSaveCommitted"] = json!(last_save);
            }
            Err(error) => return Err(error),
        }
        Ok(Reply::public(report))
    })
}

pub(super) fn run(
    directory: &Path,
    candidate: &str,
    selection: &str,
    operation: Operation,
    input: &[u8],
    pause: Option<Point>,
) -> Result<Reply> {
    let report = |content: Value| {
        let mut content = content;
        content["candidate"] = json!(candidate);
        content["selection"] = json!(selection);
        Reply::public(content)
    };
    if let Operation::PrepareArchive {
        stage,
        archive_bytes,
    } = operation
    {
        let (secret, password) = archive::credentials(input, archive_bytes)?;
        let captured =
            restore_selection::with_selected(directory, candidate, selection, |registration| {
                registration.with_store(directory, secret, false, |store| {
                    materialized::capture(
                        &store,
                        &[],
                        CANDIDATE_LIMITS,
                        &AtomicBool::new(false),
                        |_| Ok(()),
                    )
                })
            })?;
        let digest = match captured {
            materialized::Captured::Writes(data) => {
                archive::prepare_restored(data, directory, &stage, password)?
            }
            materialized::Captured::Csv(data) => {
                archive::prepare_restored(data, directory, &stage, password)?
            }
        };
        return Ok(report(json!({"ready":true,"digest":digest})));
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Operation::UpgradeCsvStorage {
        input_directory,
        stage,
        archive_bytes,
    } = operation
    {
        let (secret, password) = archive::credentials(input, archive_bytes)?;
        return restore_selection::with_selected(directory, candidate, selection, |registration| {
            registration.with_store(directory, secret, true, |mut store| {
                Receipt::new(directory, candidate, selection, secret)?.latest(&store)?;
                let cancel = AtomicBool::new(false);
                let backup = archive::selected_upgrade_backup(
                    input_directory.as_deref().unwrap_or(directory),
                    &stage,
                    password,
                    &cancel,
                )?;
                let target = materialized::upgrade(&mut store, &backup, &cancel, || {
                    interrupt(directory, Point::CsvUpgradePrepared, pause)
                })?;
                interrupt(directory, Point::CsvUpgradeCommitted, pause).map_err(|error| {
                    crate::CoreError {
                        code: "csv_upgrade_committed",
                        message: "升级已提交，请重开已选账簿核对导入目标",
                        ..error
                    }
                })?;
                Ok(report(json!({
                    "ready": true,
                    "schemaVersion": store.schema_version()?,
                    "csvTargetId": target
                })))
            })
        });
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    if let Operation::CsvImport { operation } = &operation {
        return restore_selection::with_selected(directory, candidate, selection, |registration| {
            registration.with_store(
                directory,
                operation.credential(input)?,
                matches!(
                    operation,
                    csv::import::Operation::Register { .. }
                        | csv::import::Operation::Publish { .. }
                ),
                |mut store| {
                    if store.schema_version()? != materialized::SELECTED_CSV_VERSION {
                        return Err(crate::CoreError::new(
                            "unsupported_schema",
                            "请先凭已核对的备份升级所选账簿",
                        ));
                    }
                    if matches!(operation, csv::import::Operation::Pause { .. }) {
                        return Err(crate::CoreError::new(
                            "unsupported_csv_operation",
                            "当前已选账簿暂不支持暂停或继续导入任务",
                        ));
                    }
                    let mut content = operation.run(
                        &mut store,
                        input,
                        Some((candidate, selection)),
                        |point| match point {
                            ImportPoint::BeforeCommit => {
                                interrupt(directory, Point::SelectedCsvBatchPrepared, pause)
                            }
                            ImportPoint::AfterCommit => {
                                interrupt(directory, Point::SelectedCsvBatchCommitted, pause)
                                    .map_err(|error| crate::CoreError {
                                        code: "csv_batch_committed",
                                        message: "批次已提交，请以原目标、任务和起点重试取回回执",
                                        ..error
                                    })
                            }
                            _ => Ok(()),
                        },
                    )?;
                    content["ready"] = json!(true);
                    Ok(report(content))
                },
            )
        });
    }
    if let Operation::PreviewCsv { preview } = &operation {
        let input = preview.split(input)?;
        return restore_selection::with_selected(directory, candidate, selection, |registration| {
            registration.with_store(directory, input.credential, false, |store| {
                Ok(report(
                    json!({"ready":true,"csvPreview":csv::preview(&store, input)?}),
                ))
            })
        });
    }
    let writable = matches!(operation, Operation::SaveLocal { .. });
    restore_selection::with_selected(directory, candidate, selection, |registration| {
        registration.with_store(directory, input, writable, |mut store| {
            let content = match operation {
                Operation::ReadEntries { index, sequence } => {
                    json!({"ready":true,"entryPage":store.entry_page(index, sequence)?})
                }
                Operation::ReadMonth { month, sequence } => {
                    json!({"ready":true,"monthSummary":store.month_summary(month, sequence)?})
                }
                Operation::CsvReferences => {
                    json!({"ready":true,"references":store.csv_references()?})
                }
                Operation::SaveLocal { command } => {
                    let receipt = Receipt::new(directory, candidate, selection, input)?;
                    let book = store
                        .save_local(command, |attempt| {
                            receipt.remember(attempt.encode())?;
                            interrupt(directory, Point::SelectedSavePrepared, pause)
                        })
                        .map_err(super::local_save_error)?;
                    interrupt(directory, Point::SelectedSaveCommitted, pause)
                        .map_err(super::local_save_error)?;
                    let mut content = json!({});
                    book_report(&mut content, book, Some(true));
                    content
                }
                #[cfg(not(any(target_os = "android", target_os = "ios")))]
                Operation::UpgradeCsvStorage { .. } | Operation::CsvImport { .. } => {
                    unreachable!("selected CSV operation was already handled")
                }
                Operation::PrepareArchive { .. } | Operation::PreviewCsv { .. } => {
                    unreachable!("archive and CSV input was already handled")
                }
            };
            Ok(report(content))
        })
    })
}

fn interrupt(directory: &Path, point: Point, requested: Option<Point>) -> Result<()> {
    if requested != Some(point) {
        return Ok(());
    }
    files::publish(
        &directory.join(match point {
            Point::CsvUpgradePrepared | Point::CsvUpgradeCommitted => "restore-upgrade-paused.json",
            Point::SelectedCsvBatchPrepared | Point::SelectedCsvBatchCommitted => {
                "restore-csv-batch-paused.json"
            }
            _ => "restore-save-paused.json",
        }),
        &encode(&json!({"point":point,"pid":std::process::id()}))?,
        true,
    )?;
    super::wait_for_interruption()
}
