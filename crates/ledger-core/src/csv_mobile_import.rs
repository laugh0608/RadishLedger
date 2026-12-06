//! 已解锁普通库的 CSV 登记、分批发布及冷启动查询。
use super::*;
use crate::archive_container::CANDIDATE_LIMITS;
use crate::csv_import::{Decision, Prepared};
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

    pub(crate) fn run(&self, store: &mut Store, bytes: &[u8]) -> Result<Value> {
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
                let evidence = serde_json::to_vec(&(
                    task,
                    target,
                    batch_size,
                    &rows.input_fingerprint,
                    &rows.mapping_fingerprint,
                    &display,
                    &history,
                ))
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
                    Ok(
                        json!({"csvPreview":display,"proof":fingerprint,"previousTasks":history,"target":target}),
                    )
                }
            }
        }
    }
}

fn stale() -> CoreError {
    CoreError::new(
        "stale_csv_preview",
        "导入目标、引用、来源或任务已变化，请重新预览",
    )
}
