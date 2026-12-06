//! Android 内部恢复的条件发布。旧账簿调用、候选调用与选择发布共享目录锁。
use super::restore_candidate::Registry;
use super::{Bootstrap, Files, Point, Reply, Request, SAVE_ATTEMPT, Unlock, decode, encode};
use crate::bootstrap_files as files;
use crate::crypto::{self, Envelope, Secret};
use crate::logical_snapshot::Limits;
use crate::{CoreError, Result, random_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::sync::atomic::AtomicBool;

const CONTROL: &str = "restore-selection-v1.json";
const ANCHOR: &str = "restore-selection-started";
const LEGACY_EPOCH: &str = "00000000000000000000000000000000";
const LIMITS: Limits = Limits {
    rows: 100_000,
    bytes: 16 * 1024 * 1024,
};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Choice {
    id: String,
    candidate: String,
    generation: String,
    original_run: String,
    original: Option<(String, String)>,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "phase", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum State {
    Original { epoch: String },
    Pending { choice: Choice },
    Published { choice: Choice },
    Selected { choice: Choice },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Confirmation {
    id: String,
    proof: Envelope,
}

fn mismatch() -> CoreError {
    CoreError::new(
        "selection_mismatch",
        "活动账簿登记或归属不一致，保留原账簿和候选",
    )
}

fn stale() -> CoreError {
    CoreError::new("selection_stale", "原活动账簿已有变化，请重新核对再确认")
}

fn uncertain(error: CoreError) -> CoreError {
    let mut result = CoreError::new(
        "selection_uncertain",
        "活动切换结果待核对，重新打开核对入口",
    );
    result.os_code = error.os_code;
    result.sqlite_code = error.sqlite_code;
    result
}

impl Choice {
    fn validate(&self) -> Result<()> {
        for id in [
            &self.id,
            &self.candidate,
            &self.generation,
            &self.original_run,
        ] {
            files::identity(id).map_err(|_| mismatch())?;
        }
        if let Some((vault, device)) = &self.original {
            files::identity(vault).map_err(|_| mismatch())?;
            files::identity(device).map_err(|_| mismatch())?;
        }
        Ok(())
    }
}

pub(super) fn load(directory: &Path) -> Result<State> {
    let record = directory.join(CONTROL);
    let anchor = directory.join(ANCHOR);
    let anchored = files::exists(&anchor)?;
    if anchored && files::read(&anchor, 8)? != b"1\n" {
        return Err(mismatch());
    }
    if !files::exists(&record)? {
        return if anchored {
            Err(mismatch())
        } else {
            Ok(State::Original {
                epoch: LEGACY_EPOCH.into(),
            })
        };
    }
    let state: State =
        decode(&files::read(&record, files::MAX_BOOTSTRAP)?).map_err(|_| mismatch())?;
    match &state {
        State::Original { epoch } => files::identity(epoch).map_err(|_| mismatch())?,
        State::Pending { choice } | State::Published { choice } | State::Selected { choice } => {
            if !anchored {
                return Err(mismatch());
            }
            choice.validate()?;
        }
    }
    Ok(state)
}

fn save(directory: &Path, state: &State, replace: bool) -> Result<()> {
    files::publish(&directory.join(CONTROL), &encode(state)?, replace)
}

impl State {
    pub(super) fn require_original(&self, directory: &Path) -> Result<()> {
        match self {
            Self::Original { epoch } if epoch == LEGACY_EPOCH => Ok(()),
            Self::Original { .. } => files::sync(directory),
            Self::Pending { .. } | Self::Published { .. } => Err(uncertain(mismatch())),
            Self::Selected { .. } => Err(stale()),
        }
    }

    pub(super) fn location(&self, registry: &Registry) -> Result<Option<Reply>> {
        let (name, choice) = match self {
            Self::Original { .. } => return Ok(None),
            Self::Pending { choice } => ("pendingOriginalSwitch", choice),
            Self::Published { choice } => ("pendingCandidateSwitch", choice),
            Self::Selected { choice } => ("selectedRestore", choice),
        };
        if !matches!(self, Self::Pending { .. }) {
            let target = registry.require(&choice.candidate)?;
            if !target.ready() || target.generation != choice.generation {
                return Err(mismatch());
            }
        }
        Ok(Some(Reply::public(
            json!({"state":name,"selection":choice.id,
            "candidate":choice.candidate,"generation":choice.generation,
            "originalPresent":choice.original.is_some()}),
        )))
    }
}

struct OriginalRoot {
    identity: (String, String),
    root: Secret,
}

// 原库口令的 KDF 在选择锁外做，锁内按新打开的原库复查身份与事实。
fn authenticate_original(
    request: &Request,
    unlock: Option<Unlock>,
    input: &[u8],
) -> Result<Option<OriginalRoot>> {
    let Some(unlock) = unlock else {
        if !input.is_empty() {
            return Err(stale());
        }
        return Ok(None);
    };
    if matches!(unlock, Unlock::System) {
        return Err(stale());
    }
    let files = Files::locate(&request.directory, &request.run)?.ok_or_else(stale)?;
    let bootstrap = Bootstrap::load(&files)?;
    let root = bootstrap.root(&files, unlock, input)?;
    Ok(Some(OriginalRoot {
        identity: (bootstrap.vault, bootstrap.device),
        root,
    }))
}

struct Original {
    identity: Option<(String, String)>,
    digest: [u8; 32],
    summary: Value,
}

fn inspect_original(request: &Request, authorized: Option<&OriginalRoot>) -> Result<Original> {
    let files = Files::locate(&request.directory, &request.run)?;
    let (files, authorized) = match (files, authorized) {
        (None, None) => {
            return Ok(Original {
                identity: None,
                digest: [0; 32],
                summary: json!({"state":"empty"}),
            });
        }
        (Some(files), Some(authorized)) => (files, authorized),
        _ => return Err(stale()),
    };
    let bootstrap = Bootstrap::load(&files)?;
    if (&bootstrap.vault, &bootstrap.device) != (&authorized.identity.0, &authorized.identity.1) {
        return Err(stale());
    }
    let store = bootstrap.open_local_query(&files, &authorized.root)?;
    let cancel = AtomicBool::new(false);
    let snapshot = store.logical_snapshot(LIMITS, &[], &cancel)?;
    let mut digest = Sha256::new();
    digest.update(Sha256::digest(
        zeroize::Zeroizing::new(snapshot.encode(LIMITS.bytes, &cancel)?).as_slice(),
    ));
    if files.exists(SAVE_ATTEMPT)? {
        digest.update(Sha256::digest(files.read(SAVE_ATTEMPT)?));
    }
    let data = snapshot.contents();
    Ok(Original {
        identity: Some(authorized.identity.clone()),
        digest: digest.finalize().into(),
        summary: json!({"state":"registered","netAssetsMinor":data.verification.projection.net_assets_minor,
            "accounts":data.facts.accounts.len(), "queued":data.facts.intent_history.len()}),
    })
}

pub(super) fn switch(
    request: &Request,
    candidate: &str,
    unlock: Option<Unlock>,
    confirmation: Option<&Confirmation>,
    input: &[u8],
) -> Result<Reply> {
    let (secret, old_input) = input.split_at_checked(32).ok_or_else(crypto::error)?;
    let authorized = authenticate_original(request, unlock, old_input)?;
    let directory = &request.directory;
    let registry = Registry::lock(directory)?;
    let state = load(directory)?;
    state.require_original(directory)?;
    let State::Original { mut epoch } = state else {
        return Err(stale());
    };
    let original = inspect_original(request, authorized.as_ref())?;
    let registration = registry.require(candidate)?;
    registration.ticket().require_selectable()?;
    let (mut report, target_digest) = registration.verify_ready(directory, secret)?;
    if confirmation.is_none() && !files::exists(&directory.join(ANCHOR))? {
        if epoch == LEGACY_EPOCH {
            epoch = random_id()?;
            save(
                directory,
                &State::Original {
                    epoch: epoch.clone(),
                },
                false,
            )?;
        }
        files::publish(&directory.join(ANCHOR), b"1\n", false)?;
    }
    let choice = Choice {
        id: match confirmation {
            Some(value) => value.id.clone(),
            None => random_id()?,
        },
        candidate: candidate.into(),
        generation: registration.generation.clone(),
        original_run: request.run.clone(),
        original: original.identity,
    };
    choice.validate()?;
    let key = crypto::derive(
        secret,
        choice.id.as_bytes(),
        b"radishledger/restore-choice/v1",
    )?;
    let aad = encode(&(&epoch, &choice, target_digest))?;
    let Some(confirmation) = confirmation else {
        let proof = crypto::seal(key.as_ref(), &original.digest, &aad)?;
        report.report["original"] = original.summary;
        report.report["confirmation"] = json!(Confirmation {
            id: choice.id,
            proof
        });
        return Ok(report);
    };
    if epoch == LEGACY_EPOCH || !files::exists(&directory.join(ANCHOR))? {
        return Err(stale());
    }
    let expected = crypto::unseal(key.as_ref(), &confirmation.proof, &aad).map_err(|_| stale())?;
    if *expected != original.digest {
        return Err(stale());
    }
    save(
        directory,
        &State::Pending {
            choice: choice.clone(),
        },
        true,
    )
    .map_err(uncertain)?;
    interrupt(request, Point::RestoreSwitchPending).map_err(uncertain)?;
    save(
        directory,
        &State::Published {
            choice: choice.clone(),
        },
        true,
    )
    .map_err(uncertain)?;
    interrupt(request, Point::RestoreSwitchPublished).map_err(uncertain)?;
    registration
        .verify_ready(directory, secret)
        .map_err(uncertain)?;
    let selected = State::Selected { choice };
    save(directory, &selected, true).map_err(uncertain)?;
    selected.location(&registry)?.ok_or_else(mismatch)
}

pub(super) fn resolve_original(
    request: &Request,
    expected: &str,
    unlock: Option<Unlock>,
    input: &[u8],
) -> Result<Reply> {
    let authorized = authenticate_original(request, unlock, input)?;
    let directory = &request.directory;
    let _registry = Registry::lock(directory)?;
    let State::Pending { choice } = load(directory)? else {
        return Err(stale());
    };
    if choice.id != expected || choice.original_run != request.run {
        return Err(stale());
    }
    if inspect_original(request, authorized.as_ref())?.identity != choice.original {
        return Err(mismatch());
    }
    save(
        directory,
        &State::Original {
            epoch: random_id()?,
        },
        true,
    )
    .map_err(uncertain)?;
    super::locate(request)
}

pub(super) fn open_selected(
    directory: &Path,
    candidate: &str,
    selection: &str,
    input: &[u8],
) -> Result<Reply> {
    let registry = Registry::lock(directory)?;
    let (choice, pending) = match load(directory)? {
        State::Published { choice } => (choice, true),
        State::Selected { choice } => (choice, false),
        _ => return Err(stale()),
    };
    if choice.candidate != candidate || choice.id != selection {
        return Err(stale());
    }
    let registration = registry.require(candidate)?;
    if registration.generation != choice.generation {
        return Err(mismatch());
    }
    if pending {
        registration.verify_ready(directory, input)?;
        save(directory, &State::Selected { choice }, true).map_err(uncertain)?;
    } else {
        files::sync(directory)?;
    }
    super::selected_ledger::inspect(directory, &registration, selection, input)
}

pub(super) fn with_selected<T>(
    directory: &Path,
    candidate: &str,
    selection: &str,
    operation: impl FnOnce(super::restore_candidate::Registration) -> Result<T>,
) -> Result<T> {
    let registry = Registry::lock(directory)?;
    let choice = match load(directory)? {
        State::Selected { choice } => choice,
        State::Published { .. } | State::Pending { .. } => return Err(uncertain(mismatch())),
        State::Original { .. } => return Err(stale()),
    };
    if choice.candidate != candidate || choice.id != selection {
        return Err(stale());
    }
    let registration = registry.require(candidate)?;
    if registration.generation != choice.generation {
        return Err(mismatch());
    }
    files::sync(directory)?;
    operation(registration)
}

fn interrupt(request: &Request, point: Point) -> Result<()> {
    if request.pause_at != Some(point) {
        return Ok(());
    }
    files::publish(
        &request.directory.join("restore-switch-paused.json"),
        &encode(&json!({"point":point,"pid":std::process::id()}))?,
        true,
    )?;
    super::wait_for_interruption()
}
