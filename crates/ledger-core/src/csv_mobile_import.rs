//! 已解锁账簿的 CSV 导入操作。已选恢复账簿在登记时另核对继承历史。
use super::*;
use crate::archive_container::{
    CANDIDATE_LIMITS,
    restored::{RestoredContents, RestoredSegment},
};
use crate::csv_import::{Decision, Prepared};
use crate::store::ImportPoint;
use crate::store::snapshot_store::materialized;
use std::sync::atomic::AtomicBool;

pub(crate) const MAX_PLAN_BYTES: usize = MAX_CHOICES_BYTES + 12 * 1024;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Operation {
    Review {
        preview: Request,
        target: String,
        task: String,
        batch_size: usize,
    },
    Register {
        preview: Request,
        target: String,
        task: String,
        batch_size: usize,
        proof: String,
    },
    Tasks {
        target: String,
        after: Option<String>,
    },
    Publish {
        target: String,
        task: String,
        first: usize,
    },
    Pause {
        target: String,
        task: String,
        paused: bool,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanInput {
    choices: Choices,
    namespace: String,
    decisions: Option<Vec<Decision>>,
}

impl Operation {
    pub(crate) fn credential<'a>(&self, bytes: &'a [u8]) -> Result<&'a [u8]> {
        match self {
            Self::Review { preview, .. } | Self::Register { preview, .. } => {
                Ok(preview.split_with_limit(bytes, MAX_PLAN_BYTES)?.credential)
            }
            _ => Ok(bytes),
        }
    }

    pub(crate) fn writable(&self) -> bool {
        matches!(
            self,
            Self::Register { .. } | Self::Publish { .. } | Self::Pause { .. }
        )
    }

    pub(crate) fn run(
        &self,
        store: &mut Store,
        bytes: &[u8],
        selected: Option<(&str, &str)>,
        observe_publish: impl FnMut(ImportPoint) -> Result<()>,
    ) -> Result<Value> {
        let cancel = AtomicBool::new(false);
        match self {
            Self::Tasks { target, after } => {
                let (tasks, more) = store.csv_tasks_page(target, after.as_deref())?;
                Ok(json!({"tasks":tasks,"more":more,"target":target}))
            }
            Self::Pause {
                target,
                task,
                paused,
            } => Ok(
                json!({"task":store.set_csv_cancelled_checked(target, task, *paused, |tx| Store::check_csv_archive(tx, CANDIDATE_LIMITS, &cancel))?}),
            ),
            Self::Publish {
                target,
                task,
                first,
            } => {
                let batch = store.publish_archivable_csv_batch(
                    target,
                    task,
                    *first,
                    CANDIDATE_LIMITS,
                    &cancel,
                    observe_publish,
                )?;
                Ok(json!({"batch":batch,"task":store.csv_task(target,task)?}))
            }
            Self::Review {
                preview,
                target,
                task,
                batch_size,
            }
            | Self::Register {
                preview,
                target,
                task,
                batch_size,
                ..
            } => {
                crate::store::valid_id(task)?;
                if !(1..=100).contains(batch_size) {
                    return Err(CoreError::new("csv_plan", "每批需要 1 至 100 条"));
                }
                let input = preview.split_with_limit(bytes, MAX_PLAN_BYTES)?;
                let choices: PlanInput = serde_json::from_slice(input.choices)
                    .map_err(|_| CoreError::new("csv_mapping", "导入映射或逐行选择无效"))?;
                let observed = store.csv_observation()?;
                let (mapping, parsed) =
                    mapped_input(input.bytes, choices.choices, choices.namespace)?;
                let mut rows =
                    preview_parsed(store, input.bytes, &mapping, parsed, &mut || Ok(()))?;
                if rows.observed_sequence != input.sequence {
                    return Err(stale());
                }
                let (actual, previous_tasks) =
                    store.inspect_csv_preview(&mut rows, &mapping.source_namespace)?;
                if &actual != target {
                    return Err(stale());
                }
                let history = previous_tasks
                    .iter()
                    .map(|id| store.csv_task(target, id))
                    .collect::<Result<Vec<_>>>()?;
                let display = project(&rows, true);
                let inherited = if selected.is_some() {
                    let data =
                        materialized::capture(store, &[], CANDIDATE_LIMITS, &cancel, |_| Ok(()))?;
                    match data {
                        materialized::Captured::Writes(data) => {
                            matching_inherited(&data, &rows.input_fingerprint)
                        }
                        materialized::Captured::Csv(data) => {
                            matching_inherited(&data, &rows.input_fingerprint)
                        }
                    }
                } else {
                    Vec::new()
                };
                // 登记成功后同一任务会出现在查询结果中；其不可变计划由写事务再核对。
                let other_tasks: Vec<_> = history
                    .iter()
                    .filter(|h| selected.is_none() || h.id != *task)
                    .collect();
                let plan_evidence = (
                    task,
                    target,
                    batch_size,
                    &rows.input_fingerprint,
                    &rows.mapping_fingerprint,
                    &display,
                    &other_tasks,
                );
                let evidence = match selected {
                    Some((candidate, selection)) => {
                        serde_json::to_vec(&(candidate, selection, plan_evidence, &inherited))
                    }
                    None => serde_json::to_vec(&plan_evidence),
                }
                .map_err(|_| CoreError::new("encoding_error", "导入预览无法编码"))?;
                if evidence.len() > 990 * 1024 {
                    return Err(CoreError::new("csv_plan_limit", "本次预览过大，请分开导入"));
                }
                let fingerprint = crate::crypto::fingerprint(&evidence);
                if let Self::Register { proof, .. } = self {
                    if proof != &fingerprint {
                        return Err(stale());
                    }
                    let decisions = choices
                        .decisions
                        .ok_or_else(|| CoreError::new("csv_plan", "请逐行核对导入或跳过"))?;
                    let plan = Prepared {
                        preview: rows,
                        bytes: input.bytes.to_vec(),
                        mapping,
                        target_id: actual,
                        previous_tasks,
                    };
                    let task = store.save_csv_task_checked(
                        task,
                        &plan,
                        &decisions,
                        *batch_size,
                        &cancel,
                        |tx| {
                            if Store::csv_data_version(tx)? != observed {
                                return Err(stale());
                            }
                            Store::check_csv_archive(tx, CANDIDATE_LIMITS, &cancel)
                        },
                    )?;
                    Ok(json!({"task":task}))
                } else {
                    let mut report = json!({"csvPreview":display,"proof":fingerprint,"previousTasks":history,"target":target});
                    if selected.is_some() {
                        report["inheritedTasks"] = json!(inherited);
                        report["mappingFingerprint"] = json!(rows.mapping_fingerprint);
                    }
                    Ok(report)
                }
            }
        }
    }
}

fn matching_inherited<R: RestoredSegment>(
    data: &RestoredContents<R>,
    fingerprint: &str,
) -> Vec<Value> {
    let mut tasks = Vec::new();
    // 捕获的最后一段始终属于本机，本机任务由 previousTasks 单列。
    for segment in data
        .facts
        .history
        .iter()
        .take(data.facts.history.len().saturating_sub(1))
    {
        if let Some(imports) = segment.view().imports {
            for task in imports
                .tasks
                .iter()
                .filter(|t| t.input_fingerprint == fingerprint)
            {
                let processed = (task.next_record > 1)
                    .then(|| json!({"firstRecord":1,"lastRecord":task.next_record - 1}));
                tasks.push(json!({
                    "sourceTargetId":imports.source_target_id, "taskId":task.id, "state":task.state,
                    "mapping":task.mapping, "mappingFingerprint":task.mapping_fingerprint,
                    "total":task.total, "processedRange":processed
                }));
            }
        }
    }
    tasks
}

fn stale() -> CoreError {
    CoreError::new(
        "stale_csv_preview",
        "导入目标、引用、来源或任务已变化，请重新预览",
    )
}
