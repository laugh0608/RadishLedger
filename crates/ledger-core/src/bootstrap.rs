//! M0-C 的合成账库生命周期。所有解密先认证；失效、取消和失败不重建旧库。
pub use crate::bootstrap_files::{FaultFile, FaultStage, FileFault};
use crate::bootstrap_files::{Files, identity, io_error};
use crate::crypto::{self, Envelope, Profile, Secret};
use crate::csv_import::{self, mobile as csv};
pub use crate::store::local_ledger::LedgerCommand;
use crate::store::{CsvStorageUpgrade, DbKey, Store, local_ledger::BookView};
use crate::{CoreError, Result, random_id};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

#[path = "bootstrap_archive.rs"]
mod archive;
#[path = "bootstrap_restore_candidate.rs"]
mod restore_candidate;
#[path = "bootstrap_restore_selection.rs"]
mod restore_selection;
#[path = "bootstrap_selected_ledger.rs"]
mod selected_ledger;

const SAVE_ATTEMPT: &str = "save-attempt.json";
pub const MAX_INPUT_BYTES: usize = csv_import::MAX_INPUT_BYTES + csv::import::MAX_PLAN_BYTES + 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bootstrap {
    format: u32,
    vault: String,
    device: String,
    salt: [u8; 16],
    profile: Profile,
    password: Envelope,
    recovery: Envelope,
    database: Envelope,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalProtection {
    generation: String,
    root: Envelope,
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub enum Unlock {
    Password,
    Recovery,
    System,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Point {
    EnvelopesSaved,
    DatabaseStarted,
    DatabaseReady,
    ReadyPublished,
    ProtectionPrepared,
    ProtectionPublished,
    FixtureSaved,
    LocalSavePrepared,
    LocalSaveCommitted,
    CsvUpgradePrepared,
    CsvUpgradeCommitted,
    SelectedCsvBatchPrepared,
    SelectedCsvBatchCommitted,
    RestoreSwitchPending,
    RestoreSwitchPublished,
    SelectedSavePrepared,
    SelectedSaveCommitted,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub abi: u32,
    pub directory: PathBuf,
    pub run: String,
    pub action: Action,
    #[serde(default)]
    pub pause_at: Option<Point>,
    #[serde(default)]
    pub file_fault: Option<FileFault>,
    #[serde(default)]
    pub expected_identity: Option<(String, String)>,
    #[serde(default)]
    pub include_ledger: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum Action {
    NewRecovery,
    Create,
    Resume {
        unlock: Unlock,
    },
    Confirm,
    ReissueRecovery,
    Seed {
        unlock: Unlock,
    },
    Inspect {
        unlock: Unlock,
    },
    ReadEntries {
        unlock: Unlock,
        #[serde(default)]
        deleted_transfers: bool,
        #[serde(default)]
        deleted_entries: bool,
        index: u32,
        sequence: i64,
    },
    PreviewAdjustment {
        unlock: Unlock,
        input: crate::store::local_ledger::AdjustmentInput,
    },
    PreviewOpening {
        unlock: Unlock,
        input: crate::store::local_ledger::OpeningInput,
    },
    ReadMonth {
        unlock: Unlock,
        month: String,
        sequence: i64,
    },
    ReadMonthCategory {
        unlock: Unlock,
        month: String,
        category_id: String,
        index: u32,
        sequence: i64,
    },
    CsvInputLimits,
    InspectCsvInput {
        has_header: bool,
        fields: Option<Vec<csv_import::Field>>,
    },
    CsvReferences {
        unlock: Unlock,
    },
    PreviewCsv {
        unlock: Unlock,
        preview: csv::Request,
    },
    CsvImport {
        unlock: Unlock,
        operation: csv::import::Operation,
    },
    PreviewCsvUndo {
        unlock: Unlock,
        target: String,
        task: String,
        cursor: Option<crate::csv_undo::PreviewCursor>,
    },
    CsvUndo {
        unlock: Unlock,
        target: String,
        task: String,
        operation: crate::csv_undo::Operation,
    },
    UpgradeCsvStorage {
        unlock: Unlock,
        input_directory: Option<PathBuf>,
        stage: String,
        archive_bytes: usize,
    },
    UpgradeCsvUndoStorage {
        unlock: Unlock,
        input_directory: Option<PathBuf>,
        stage: String,
        archive_bytes: usize,
    },
    PrepareArchive {
        unlock: Unlock,
        stage: String,
        archive_bytes: usize,
    },
    RestoreInputLimits,
    PrepareRestore {
        stage: String,
    },
    InspectRestore {
        stage: String,
        ticket: crate::restore_stage::Ticket,
    },
    DiscardRestore {
        stage: String,
        ticket: crate::restore_stage::Ticket,
    },
    LocateRestoreCandidate,
    RegisterRestoreCandidate {
        input_directory: PathBuf,
        stage: String,
        ticket: crate::restore_stage::Ticket,
    },
    NewRestoreProtection {
        candidate: String,
    },
    PrepareRestoreCandidate {
        candidate: String,
        input_directory: PathBuf,
        stage: String,
        ticket: crate::restore_stage::Ticket,
    },
    ReopenRestoreCandidate {
        candidate: String,
    },
    PreviewRestoreSwitch {
        candidate: String,
        original_unlock: Option<Unlock>,
    },
    ConfirmRestoreSwitch {
        candidate: String,
        original_unlock: Option<Unlock>,
        confirmation: restore_selection::Confirmation,
    },
    OpenSelectedRestore {
        candidate: String,
        selection: String,
    },
    SelectedLedger {
        candidate: String,
        selection: String,
        operation: selected_ledger::Operation,
    },
    ResolveOriginalRestoreSwitch {
        selection: String,
        original_unlock: Option<Unlock>,
    },
    VerifyArchive {
        stage: String,
        digest: [u8; 32],
    },
    SaveLocal {
        unlock: Unlock,
        command: LedgerCommand,
    },
    Replay {
        unlock: Unlock,
    },
    PrepareProtection {
        unlock: Unlock,
    },
    CommitProtection {
        generation: String,
    },
    Locate,
    Status,
    Cleanup,
}

/// 秘密单独返回，不能序列化到普通报告或日志。桥接层负责有界转交和清理。
pub struct Reply {
    pub report: Value,
    pub secret: Zeroizing<Vec<u8>>,
}
impl Reply {
    fn public(report: Value) -> Self {
        Self {
            report,
            secret: Zeroizing::new(Vec::new()),
        }
    }
    fn secret(report: Value, bytes: &[u8]) -> Self {
        Self {
            report,
            secret: Zeroizing::new(bytes.to_vec()),
        }
    }
}

fn format_error() -> CoreError {
    CoreError::new("invalid_bootstrap", "bootstrap 格式缺失或损坏，原文件保留")
}
fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|_| format_error())
}
fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|_| format_error())
}

fn aad(
    vault: &str,
    device: &str,
    salt: &[u8; 16],
    profile: &Profile,
    purpose: &str,
    generation: &str,
) -> Vec<u8> {
    let mut output = b"RadishLedger/M0C/XChaCha20Poly1305/v1".to_vec();
    for field in [vault, device, purpose, generation] {
        output.extend_from_slice(&(field.len() as u32).to_be_bytes());
        output.extend_from_slice(field.as_bytes());
    }
    output.extend_from_slice(salt);
    profile.encode(&mut output);
    output
}
impl Bootstrap {
    fn aad(&self, purpose: &str, generation: &str) -> Vec<u8> {
        aad(
            &self.vault,
            &self.device,
            &self.salt,
            &self.profile,
            purpose,
            generation,
        )
    }
    fn load(files: &Files) -> Result<Self> {
        let b: Self = decode(&files.read("bootstrap.json")?)?;
        if b.format != 1 {
            return Err(CoreError::new(
                "unsupported_bootstrap",
                "bootstrap 版本不受支持",
            ));
        }
        identity(&b.vault)?;
        identity(&b.device)?;
        b.profile.validate()?;
        b.password.validate()?;
        b.recovery.validate()?;
        b.database.validate()?;
        Ok(b)
    }
    fn root(&self, files: &Files, unlock: Unlock, input: &[u8]) -> Result<Secret> {
        match unlock {
            Unlock::Password => {
                let key = crypto::password_key(input, &self.salt, &self.profile)?;
                crypto::unseal(key.as_ref(), &self.password, &self.aad("password-root", ""))
            }
            Unlock::Recovery => {
                let recovery = crypto::parse_recovery(input)?;
                let key = crypto::derive(
                    recovery.as_ref(),
                    &self.salt,
                    b"radishledger/m0c/v1/recovery-wrap",
                )?;
                crypto::unseal(key.as_ref(), &self.recovery, &self.aad("recovery-root", ""))
            }
            Unlock::System => {
                let generation = active_generation(files)?
                    .ok_or_else(|| CoreError::new("protection_missing", "尚无已完成的日常保护"))?;
                self.local_root(files, &generation, input)
            }
        }
    }
    fn local_root(&self, files: &Files, generation: &str, input: &[u8]) -> Result<Secret> {
        identity(generation)?;
        let local: LocalProtection = decode(&files.read(&format!("local-{generation}.json"))?)?;
        if local.generation != generation {
            return Err(crypto::error());
        }
        let key = crypto::derive(
            crypto::secret(input)?.as_ref(),
            &self.salt,
            b"radishledger/m0c/v1/local-wrap",
        )?;
        crypto::unseal(
            key.as_ref(),
            &local.root,
            &self.aad("local-root", generation),
        )
    }
    fn db_key(&self, root: &Secret) -> Result<DbKey> {
        let key = crypto::derive(
            root.as_ref(),
            &self.salt,
            b"radishledger/m0c/v1/database-wrap",
        )?;
        let bytes = crypto::unseal(key.as_ref(), &self.database, &self.aad("database", ""))?;
        DbKey::from_secret(bytes.as_ref())
    }
    fn open(&self, files: &Files, root: &Secret, writable: bool) -> Result<Store> {
        let path = files.path.join("ledger.db");
        if !files.exists("ledger.db")? {
            return Err(CoreError::new(
                "missing_database",
                "原账库文件不存在，材料保留",
            ));
        }
        crate::bootstrap_files::regular(&path)?;
        let key = self.db_key(root)?;
        // 写入入口也必须先完成只读身份核对。
        let store = Store::open_readonly(&path, &key)?;
        store.verify_bootstrap(&self.vault, &self.device)?;
        if !writable {
            return Ok(store);
        }
        drop(store);
        Store::open(&path, &key)
    }
    fn ready(&self, files: &Files, root: &Secret) -> Result<bool> {
        if !files.exists("ready.json")? {
            return Ok(false);
        }
        let envelope = decode(&files.read("ready.json")?)?;
        let key = crypto::derive(root.as_ref(), &self.salt, b"radishledger/m0c/v1/ready")?;
        if *crypto::unseal(key.as_ref(), &envelope, &self.aad("ready", ""))? != [0x52; 32] {
            return Err(crypto::error());
        }
        Ok(true)
    }
    fn inspect(&self, files: &Files, root: &Secret) -> Result<Value> {
        let ready = self.ready(files, root)?;
        let store = self.open(files, root, false)?;
        let digest = store.content_digest()?;
        let expected = store.fixture_digest()?;
        if expected
            .as_ref()
            .is_some_and(|expected| expected != &digest)
        {
            return Err(CoreError::new(
                "fixture_mismatch",
                "恢复后的完整合成账务内容与已核对基线不符",
            ));
        }
        Ok(
            json!({"vault":self.vault,"device":self.device,"ready":ready,
            "fixtureComplete":expected.is_some(),"contentDigest":digest,
            "audit":store.validation_audit()?,"cipherVersion":store.cipher_version()?,
            "activeProtection":active_generation(files)?,"pid":std::process::id()}),
        )
    }

    fn local_report(&self, ready: bool, book: Option<BookView>, last_save: Option<bool>) -> Value {
        let can_adjust = book.as_ref().is_some_and(|view| view.can_adjust);
        json!({"vault":self.vault,"device":self.device,"ready":ready,"book":book,
            "canAdjust":can_adjust,"lastSaveCommitted":last_save,"pid":std::process::id()})
    }

    fn inspect_local(&self, files: &Files, root: &Secret) -> Result<Value> {
        let ready = self.ready(files, root)?;
        let store = self.open(files, root, false)?;
        if !ready {
            return Ok(self.local_report(false, None, None));
        }
        let read_only = Self::check_local_fixture(&store)?;
        let last_save = self.last_local_save(files, root, &store)?;
        let mut report = self.local_report(true, Some(store.local_book()?), last_save);
        report["fixtureComplete"] = json!(read_only);
        let (schema, target) = store.local_csv_storage()?;
        report["schemaVersion"] = json!(schema);
        report["csvTargetId"] = json!(target);
        Ok(report)
    }

    fn last_local_save(&self, files: &Files, root: &Secret, store: &Store) -> Result<Option<bool>> {
        if !files.exists(SAVE_ATTEMPT)? {
            return Ok(None);
        }
        let key = self.local_save_key(root)?;
        let envelope = decode(&files.read(SAVE_ATTEMPT)?)?;
        let receipt = crypto::unseal(key.as_ref(), &envelope, &self.aad("local-save", ""))?;
        store.local_save_committed(*receipt).map(Some)
    }

    fn open_local_query(&self, files: &Files, root: &Secret) -> Result<Store> {
        if !self.ready(files, root)? {
            return Err(CoreError::new(
                "recovery_unconfirmed",
                "先确认恢复材料，再查询账簿",
            ));
        }
        let store = self.open(files, root, false)?;
        Self::check_local_fixture(&store)?;
        Ok(store)
    }

    fn check_local_fixture(store: &Store) -> Result<bool> {
        // 诊断账库通过原有全量核对后仍可查看，用户路径不改写固定证据。
        let fixture_digest = store.fixture_digest()?;
        if let Some(expected) = &fixture_digest
            && &store.content_digest()? != expected
        {
            return Err(CoreError::new("fixture_mismatch", "固定合成账库与基线不符"));
        }
        Ok(fixture_digest.is_some())
    }

    fn local_save_key(&self, root: &Secret) -> Result<Secret> {
        crypto::derive(root.as_ref(), &self.salt, b"radishledger/m0c/v1/local-save")
    }

    fn save_local(
        &self,
        files: &Files,
        root: &Secret,
        command: LedgerCommand,
        pause_at: Option<Point>,
    ) -> Result<Reply> {
        if !self.ready(files, root)? {
            return Err(CoreError::new(
                "recovery_unconfirmed",
                "先确认恢复材料，再保存到本机",
            ));
        }
        if self.open(files, root, false)?.fixture_digest()?.is_some() {
            return Err(CoreError::new("fixture_read_only", "固定验收账簿仅供查看"));
        }
        let key = self.local_save_key(root)?;
        let mut store = self.open(files, root, true)?;
        let book = store
            .save_local(command, |attempt| {
                let envelope =
                    crypto::seal(key.as_ref(), &attempt.encode(), &self.aad("local-save", ""))?;
                files.publish(
                    SAVE_ATTEMPT,
                    &encode(&envelope)?,
                    files.exists(SAVE_ATTEMPT)?,
                )?;
                point(files, Point::LocalSavePrepared, pause_at)
            })
            .map_err(local_save_error)?;
        point(files, Point::LocalSaveCommitted, pause_at)
            .map_err(|_| CoreError::new("local_save_uncertain", "重新解锁后核对上次保存"))?;
        Ok(Reply::public(self.local_report(
            true,
            Some(book),
            Some(true),
        )))
    }
}

fn local_save_error(mut error: CoreError) -> CoreError {
    if matches!(
        error.code,
        "storage_error" | "bootstrap_publish_uncertain" | "fault_timeout"
    ) {
        error.code = "local_save_uncertain";
        error.message = "保存结果未定，重新解锁后核对上次保存";
    }
    error
}

fn active_generation(files: &Files) -> Result<Option<String>> {
    if !files.exists("active-protection.json")? {
        return Ok(None);
    }
    let generation: String = decode(&files.read("active-protection.json")?)?;
    identity(&generation)?;
    Ok(Some(generation))
}

fn point(files: &Files, actual: Point, requested: Option<Point>) -> Result<()> {
    if Some(actual) != requested {
        return Ok(());
    }
    files.publish(
        "paused.json",
        &encode(&json!({"point":actual,"pid":std::process::id()}))?,
        true,
    )?;
    wait_for_interruption()
}

fn wait_for_interruption() -> Result<()> {
    // 仅 M0 合成强杀入口。失败也有有界退出，不留无限后台工作。
    let deadline = Instant::now() + Duration::from_secs(45);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    Err(CoreError::new(
        "fault_timeout",
        "强杀实验未在限定时间内结束进程",
    ))
}

fn initialize_database(
    files: &Files,
    b: &Bootstrap,
    root: &Secret,
    pause: Option<Point>,
) -> Result<()> {
    if files.exists("database-started")? {
        // 有开始证据但缺 DB / schema / identity 时，不猜测可以覆盖。
        b.open(files, root, false)?;
        return Ok(());
    }
    if files.exists("ledger.db")? {
        return Err(CoreError::new(
            "unexpected_database",
            "未登记的 DB 已存在，不能覆盖",
        ));
    }
    files.publish("database-started", b"1\n", false)?;
    point(files, Point::DatabaseStarted, pause)?;
    let store = Store::create(&files.path.join("ledger.db"), &b.db_key(root)?)?;
    store.bind_bootstrap(&b.vault, &b.device)?;
    store.verify_bootstrap(&b.vault, &b.device)?;
    drop(store);
    std::fs::File::open(files.path.join("ledger.db"))
        .map_err(io_error)?
        .sync_all()
        .map_err(io_error)?;
    crate::bootstrap_files::sync(&files.path)?;
    point(files, Point::DatabaseReady, pause)
}

fn create(request: &Request, input: &[u8]) -> Result<Reply> {
    // 输入末尾是本次提前生成并由调用方持有的 80-byte 恢复文本。
    // 这样创建过程被杀后，控制器仍有独立材料；不把秘密留在 DB 旁。
    if input.len() <= 80 || input.len() > 1104 {
        return Err(CoreError::new("invalid_argument", "创建材料长度无效"));
    }
    let (password, recovery) = input.split_at(input.len() - 80);
    let recovery = crypto::parse_recovery(recovery)?;
    let salt = *crypto::random::<16>()?;
    let profile = Profile::default();
    let password_key = crypto::password_key(password, &salt, &profile)?;
    let recovery_key = crypto::derive(
        recovery.as_ref(),
        &salt,
        b"radishledger/m0c/v1/recovery-wrap",
    )?;
    let root = crypto::random::<32>()?;
    let database_key = crypto::random::<32>()?;
    let vault = random_id()?;
    let device = random_id()?;
    let database_wrap = crypto::derive(root.as_ref(), &salt, b"radishledger/m0c/v1/database-wrap")?;
    let b = Bootstrap {
        format: 1,
        password: crypto::seal(
            password_key.as_ref(),
            &root,
            &aad(&vault, &device, &salt, &profile, "password-root", ""),
        )?,
        recovery: crypto::seal(
            recovery_key.as_ref(),
            &root,
            &aad(&vault, &device, &salt, &profile, "recovery-root", ""),
        )?,
        database: crypto::seal(
            database_wrap.as_ref(),
            &database_key,
            &aad(&vault, &device, &salt, &profile, "database", ""),
        )?,
        vault,
        device,
        salt,
        profile,
    };
    let files =
        Files::acquire(&request.directory, &request.run, true)?.with_fault(request.file_fault);
    files.publish("bootstrap.json", &encode(&b)?, false)?;
    point(&files, Point::EnvelopesSaved, request.pause_at)?;
    initialize_database(&files, &b, &root, request.pause_at)?;
    let report = if request.include_ledger {
        b.inspect_local(&files, &root)?
    } else {
        b.inspect(&files, &root)?
    };
    Ok(Reply::public(report))
}

fn locate(request: &Request) -> Result<Reply> {
    let Some(files) = Files::locate(&request.directory, &request.run)? else {
        return Ok(Reply::public(json!({"state":"empty"})));
    };
    // 目录存在时，缺失封装或已经登记过的库一律停止。状态只供导航，解锁仍需认证。
    let bootstrap = Bootstrap::load(&files)?;
    let database_started = files.exists("database-started")?;
    let database_exists = files.exists("ledger.db")?;
    if database_started && !database_exists {
        return Err(CoreError::new(
            "missing_database",
            "登记过的原账库不存在，材料保留",
        ));
    }
    if !database_started && (database_exists || files.exists("ready.json")?) {
        return Err(CoreError::new(
            "unexpected_database",
            "账库登记与文件不一致，材料保留",
        ));
    }
    Ok(Reply::public(json!({
        "state": if database_started { "registered" } else { "initializing" },
        "vault": bootstrap.vault,
        "device": bootstrap.device,
    })))
}

pub fn run(request: Request, input: &[u8]) -> Result<Reply> {
    if request.abi != 1 {
        return Err(CoreError::new("abi_mismatch", "bootstrap 实验 ABI 不兼容"));
    }
    let limit = match request.action {
        Action::CsvUndo { ref operation, .. } => operation.input_limit(),
        Action::InspectCsvInput { .. } => csv_import::MAX_INPUT_BYTES,
        #[cfg(not(target_os = "ios"))]
        Action::SelectedLedger {
            operation:
                selected_ledger::Operation::CsvImport {
                    operation:
                        csv::import::Operation::Review { .. } | csv::import::Operation::Register { .. },
                },
            ..
        } => MAX_INPUT_BYTES,
        Action::CsvImport {
            operation:
                csv::import::Operation::Review { .. } | csv::import::Operation::Register { .. },
            ..
        }
        | Action::PreviewCsv { .. }
        | Action::SelectedLedger {
            operation: selected_ledger::Operation::PreviewCsv { .. },
            ..
        } => MAX_INPUT_BYTES,
        _ => 1104,
    };
    if input.len() > limit {
        return Err(CoreError::new("invalid_argument", "输入超过该操作允许长度"));
    }
    identity(&request.run)?;
    match &request.action {
        Action::CsvInputLimits => {
            return Ok(Reply::public(
                json!({"maxBytes":csv_import::MAX_INPUT_BYTES}),
            ));
        }
        Action::InspectCsvInput { has_header, fields } => {
            return csv::shape(input, *has_header, fields.as_deref()).map(Reply::public);
        }
        Action::RestoreInputLimits => {
            return Ok(Reply::public(json!({
                "maxBytes": crate::archive_container::MAX_SEALED_BYTES,
                "magic": crate::archive_container::MAGIC,
            })));
        }
        Action::PrepareRestore { stage } => {
            return archive::prepare_restore(&request.directory, stage, input);
        }
        Action::InspectRestore { stage, ticket } => {
            return archive::inspect_restore(&request.directory, stage, ticket.clone(), input);
        }
        Action::DiscardRestore { stage, ticket } => {
            return archive::discard_restore(&request.directory, stage, ticket.clone(), input);
        }
        Action::LocateRestoreCandidate => return restore_candidate::locate(&request.directory),
        Action::RegisterRestoreCandidate {
            input_directory,
            stage,
            ticket,
        } => {
            return restore_candidate::register(
                &request.directory,
                input_directory,
                stage,
                ticket.clone(),
                input,
            );
        }
        Action::NewRestoreProtection { candidate } => {
            return restore_candidate::new_protection(&request.directory, candidate);
        }
        Action::PrepareRestoreCandidate {
            candidate,
            input_directory,
            stage,
            ticket,
        } => {
            return restore_candidate::prepare(
                &request.directory,
                candidate,
                input_directory,
                stage,
                ticket.clone(),
                input,
            );
        }
        Action::ReopenRestoreCandidate { candidate } => {
            return restore_candidate::reopen(&request.directory, candidate, input);
        }
        Action::PreviewRestoreSwitch {
            candidate,
            original_unlock,
        } => {
            return restore_selection::switch(&request, candidate, *original_unlock, None, input);
        }
        Action::ConfirmRestoreSwitch {
            candidate,
            original_unlock,
            confirmation,
        } => {
            return restore_selection::switch(
                &request,
                candidate,
                *original_unlock,
                Some(confirmation),
                input,
            );
        }
        Action::OpenSelectedRestore {
            candidate,
            selection,
        } => {
            return restore_selection::open_selected(
                &request.directory,
                candidate,
                selection,
                input,
            );
        }
        Action::ResolveOriginalRestoreSwitch {
            selection,
            original_unlock,
        } => {
            return restore_selection::resolve_original(
                &request,
                selection,
                *original_unlock,
                input,
            );
        }
        _ => {}
    }
    if let Action::SelectedLedger {
        candidate,
        selection,
        operation,
    } = request.action
    {
        return selected_ledger::run(
            &request.directory,
            &candidate,
            &selection,
            operation,
            input,
            request.pause_at,
        );
    }
    if let Action::VerifyArchive { stage, digest } = &request.action {
        archive::verify(&request.directory, stage, *digest, input)?;
        return Ok(Reply::public(json!({"verified":true})));
    }
    if let Action::NewRecovery = request.action {
        let recovery = crypto::random::<32>()?;
        let text = crypto::recovery_text(recovery.as_ref())?;
        return Ok(Reply::secret(
            json!({"kind":"recoveryText"}),
            text.as_bytes(),
        ));
    }
    let _selection_gate = restore_candidate::Registry::lock(&request.directory)?;
    let selection = restore_selection::load(&request.directory)?;
    if let Action::Locate = request.action {
        if let Some(report) = selection.location(&_selection_gate)? {
            return Ok(report);
        }
        return locate(&request);
    }
    selection.require_original(&request.directory)?;
    if let Action::Create = request.action {
        return create(&request, input);
    }
    let files =
        Files::acquire(&request.directory, &request.run, false)?.with_fault(request.file_fault);
    if let Action::Cleanup = request.action {
        files.cleanup()?;
        return Ok(Reply::public(json!({"cleaned":true})));
    }
    let mut b = Bootstrap::load(&files)?;
    if let Some((vault, device)) = &request.expected_identity
        && (&b.vault, &b.device) != (vault, device)
    {
        return Err(CoreError::new(
            "selection_changed",
            "账簿或设备身份已变化，操作停止",
        ));
    }
    if let Action::Status = request.action {
        return Ok(Reply::public(
            json!({"vault":b.vault,"device":b.device,"activeProtection":active_generation(&files)?,
            "readyMarkerPresent":files.exists("ready.json")?,"candidates":files.local_generations()?,"authenticated":false}),
        ));
    }
    let unlock = match request.action {
        Action::Resume { unlock }
        | Action::Inspect { unlock }
        | Action::Seed { unlock }
        | Action::Replay { unlock }
        | Action::PrepareProtection { unlock } => unlock,
        Action::PrepareArchive { unlock, .. }
        | Action::UpgradeCsvStorage { unlock, .. }
        | Action::UpgradeCsvUndoStorage { unlock, .. }
        | Action::SaveLocal { unlock, .. }
        | Action::ReadEntries { unlock, .. }
        | Action::PreviewAdjustment { unlock, .. }
        | Action::PreviewOpening { unlock, .. }
        | Action::ReadMonth { unlock, .. }
        | Action::ReadMonthCategory { unlock, .. }
        | Action::CsvImport { unlock, .. }
        | Action::PreviewCsvUndo { unlock, .. }
        | Action::CsvUndo { unlock, .. }
        | Action::CsvReferences { unlock }
        | Action::PreviewCsv { unlock, .. } => {
            if request.expected_identity.is_none() || matches!(unlock, Unlock::System) {
                return Err(CoreError::new(
                    "invalid_action",
                    "本地账簿操作需要原账簿身份及口令或恢复材料",
                ));
            }
            unlock
        }
        Action::Confirm => Unlock::Recovery,
        Action::ReissueRecovery => Unlock::Password,
        Action::CommitProtection { ref generation } => {
            let root = b.local_root(&files, generation, input)?;
            let mut report = b.inspect(&files, &root)?;
            if report["ready"] != true || report["fixtureComplete"] != true {
                return Err(CoreError::new("not_ready", "先完成原账库及未同步事实核对"));
            }
            let previous = active_generation(&files)?;
            files.publish("active-protection.json", &encode(generation)?, true)?;
            point(&files, Point::ProtectionPublished, request.pause_at)?;
            report["previousProtection"] = json!(previous.filter(|value| value != generation));
            report["activeProtection"] = json!(generation);
            return Ok(Reply::public(report));
        }
        _ => return Err(CoreError::new("invalid_action", "实验动作不可用")),
    };
    if let Action::UpgradeCsvStorage {
        stage,
        archive_bytes,
        ..
    }
    | Action::UpgradeCsvUndoStorage {
        stage,
        archive_bytes,
        ..
    }
    | Action::PrepareArchive {
        stage,
        archive_bytes,
        ..
    } = &request.action
    {
        let (local, password) = archive::credentials(input, *archive_bytes)?;
        let root = b.root(&files, unlock, local)?;
        if let Action::UpgradeCsvStorage {
            input_directory, ..
        }
        | Action::UpgradeCsvUndoStorage {
            input_directory, ..
        } = &request.action
        {
            if !b.ready(&files, &root)? {
                return Err(CoreError::new(
                    "recovery_unconfirmed",
                    "先确认恢复材料，再升级账簿",
                ));
            }
            let upgrade = if matches!(request.action, Action::UpgradeCsvUndoStorage { .. }) {
                CsvStorageUpgrade::Undo
            } else {
                CsvStorageUpgrade::Import
            };
            let source = input_directory.as_deref().unwrap_or(&request.directory);
            let stage_directory = archive::stage_path(source, stage)?;
            return archive::upgrade_from_backup(
                &stage_directory,
                request.pause_at,
                &b,
                &files,
                &root,
                password,
                upgrade,
            );
        }
        let store = b.open_local_query(&files, &root)?;
        let digest = archive::prepare(store, &request.directory, stage, password)?;
        return Ok(Reply::public(
            json!({"vault":b.vault,"device":b.device,"ready":true,"digest":digest}),
        ));
    }
    if let Action::CsvImport { operation, .. } = &request.action {
        let root = b.root(&files, unlock, operation.credential(input)?)?;
        if !b.ready(&files, &root)? {
            return Err(CoreError::new("recovery_unconfirmed", "请先确认恢复材料"));
        }
        let mut store = b.open(&files, &root, operation.writable())?;
        if store.fixture_digest()?.is_some() {
            return Err(CoreError::new("fixture_read_only", "固定验收账簿仅供查看"));
        }
        let mut report = operation.run(&mut store, input, None, |_| Ok(()))?;
        report["vault"] = json!(b.vault);
        report["device"] = json!(b.device);
        report["ready"] = json!(true);
        return Ok(Reply::public(report));
    }
    if let Action::CsvUndo {
        target,
        task,
        operation,
        ..
    } = &request.action
    {
        let root = b.root(&files, unlock, operation.credential(input)?)?;
        let mut store = b.open_local_query(&files, &root)?;
        if store.fixture_digest()?.is_some() {
            return Err(CoreError::new("fixture_read_only", "固定验收账簿仅供查看"));
        }
        let (version, _) = store.local_csv_storage()?;
        if version != 3 {
            return Err(CoreError::new(
                "unsupported_schema",
                "受限撤销需要普通账簿版本 3",
            ));
        }
        if operation.writable() {
            store = b.open(&files, &root, true)?;
        }
        let mut report = operation.run(&mut store, target, task, input)?;
        report["vault"] = json!(b.vault);
        report["device"] = json!(b.device);
        report["ready"] = json!(true);
        report["target"] = json!(target);
        report["importTask"] = json!(task);
        return Ok(Reply::public(report));
    }
    if let Action::PreviewCsv { preview, .. } = &request.action {
        let input = preview.split(input)?;
        let root = b.root(&files, unlock, input.credential)?;
        let store = b.open_local_query(&files, &root)?;
        return Ok(Reply::public(json!({
            "vault":b.vault,"device":b.device,"ready":true,"csvPreview":csv::preview(&store, input)?
        })));
    }
    let root = b.root(&files, unlock, input)?;
    match request.action {
        Action::PreviewCsvUndo {
            target,
            task,
            cursor,
            ..
        } => {
            let store = b.open_local_query(&files, &root)?;
            if store.fixture_digest()?.is_some() {
                return Err(CoreError::new("fixture_read_only", "固定验收账簿仅供查看"));
            }
            store.local_csv_storage()?;
            let page = store.csv_undo_preview_page(&target, &task, cursor)?;
            return Ok(Reply::public(json!({
                "vault":b.vault,"device":b.device,"ready":true,
                "target":target,"task":task,"preview":page
            })));
        }
        Action::ReadEntries {
            index,
            sequence,
            deleted_transfers,
            deleted_entries,
            ..
        } => {
            use crate::store::local_ledger::EntryList;
            let list = match (deleted_transfers, deleted_entries) {
                (false, false) => EntryList::Active,
                (true, false) => EntryList::DeletedTransfers,
                (false, true) => EntryList::DeletedEntries,
                (true, true) => {
                    return Err(CoreError::new(
                        "invalid_entry_page",
                        "一次只能查询一种流水列表",
                    ));
                }
            };
            let store = b.open_local_query(&files, &root)?;
            let page = store.entry_page(index, sequence, list)?;
            return Ok(Reply::public(
                json!({"vault":b.vault,"device":b.device,"ready":true,"entryPage":page}),
            ));
        }
        Action::PreviewAdjustment { input, .. } => {
            let store = b.open_local_query(&files, &root)?;
            if store.fixture_digest()?.is_some() {
                return Err(CoreError::new("fixture_read_only", "固定验收账簿仅供查看"));
            }
            let preview = store.preview_adjustment(input)?;
            return Ok(Reply::public(json!({
                "vault":b.vault,"device":b.device,"ready":true,"adjustment":preview
            })));
        }
        Action::PreviewOpening { input, .. } => {
            let store = b.open_local_query(&files, &root)?;
            if store.fixture_digest()?.is_some() {
                return Err(CoreError::new("fixture_read_only", "固定验收账簿仅供查看"));
            }
            let preview = store.preview_opening(input)?;
            return Ok(Reply::public(json!({
                "vault":b.vault,"device":b.device,"ready":true,"opening":preview
            })));
        }
        Action::ReadMonth {
            month, sequence, ..
        } => {
            let store = b.open_local_query(&files, &root)?;
            let summary = store.month_summary(month, sequence)?;
            return Ok(Reply::public(
                json!({"vault":b.vault,"device":b.device,"ready":true,"monthSummary":summary}),
            ));
        }
        Action::ReadMonthCategory {
            month,
            category_id,
            index,
            sequence,
            ..
        } => {
            let store = b.open_local_query(&files, &root)?;
            let page = store.month_category_page(month, category_id, index, sequence)?;
            return Ok(Reply::public(json!({
                "vault":b.vault,"device":b.device,"ready":true,
                "monthCategoryPage":page
            })));
        }
        Action::CsvReferences { .. } => {
            let store = b.open_local_query(&files, &root)?;
            return Ok(Reply::public(json!({
                "vault":b.vault,"device":b.device,"ready":true,"references":store.csv_references()?
            })));
        }
        Action::SaveLocal { command, .. } => {
            return b.save_local(&files, &root, command, request.pause_at);
        }
        Action::Resume { .. } => initialize_database(&files, &b, &root, request.pause_at)?,
        Action::ReissueRecovery => {
            let store = b.open(&files, &root, false)?;
            if b.ready(&files, &root)? || store.sequence()? != 0 {
                return Err(CoreError::new(
                    "already_ready",
                    "只允许重新生成尚未确认且没有账务的恢复材料",
                ));
            }
            drop(store);
            let recovery = crypto::random::<32>()?;
            let key = crypto::derive(
                recovery.as_ref(),
                &b.salt,
                b"radishledger/m0c/v1/recovery-wrap",
            )?;
            b.recovery = crypto::seal(key.as_ref(), &root, &b.aad("recovery-root", ""))?;
            files.publish("bootstrap.json", &encode(&b)?, true)?;
            let text = crypto::recovery_text(recovery.as_ref())?;
            return Ok(Reply::secret(b.inspect(&files, &root)?, text.as_bytes()));
        }
        Action::Confirm => {
            b.open(&files, &root, false)?;
            if !b.ready(&files, &root)? {
                let key = crypto::derive(root.as_ref(), &b.salt, b"radishledger/m0c/v1/ready")?;
                let ready = crypto::seal(key.as_ref(), &[0x52; 32], &b.aad("ready", ""))?;
                files.publish("ready.json", &encode(&ready)?, false)?;
            }
            point(&files, Point::ReadyPublished, request.pause_at)?;
        }
        Action::Seed { .. } => {
            if !b.ready(&files, &root)? {
                return Err(CoreError::new(
                    "recovery_unconfirmed",
                    "先确认独立恢复材料，再保存合成账务",
                ));
            }
            let mut store = b.open(&files, &root, true)?;
            if store.fixture_digest()?.is_none() {
                if store.sequence()? != 0 || files.exists(SAVE_ATTEMPT)? {
                    return Err(CoreError::new(
                        "fixture_incomplete",
                        "合成样例写入中断，已有事实保留供核对",
                    ));
                }
                crate::probe::populate_bootstrap_fixture(&mut store)?;
                store.save_fixture_digest(&store.content_digest()?)?;
            }
            point(&files, Point::FixtureSaved, request.pause_at)?;
            drop(store);
        }
        Action::Replay { .. } => {
            let report = b.inspect(&files, &root)?;
            if report["ready"] != true || report["fixtureComplete"] != true {
                return Err(CoreError::new("not_ready", "先完成合成账务核对再重放"));
            }
            b.open(&files, &root, true)?.replay_fixture_outbox()?;
        }
        Action::PrepareProtection { .. } => {
            let mut report = b.inspect(&files, &root)?;
            if report["ready"] != true || report["fixtureComplete"] != true {
                return Err(CoreError::new("not_ready", "先完成原账库及未同步事实核对"));
            }
            let generation = random_id()?;
            let local_key = crypto::random::<32>()?;
            let key = crypto::derive(
                local_key.as_ref(),
                &b.salt,
                b"radishledger/m0c/v1/local-wrap",
            )?;
            let local = LocalProtection {
                root: crypto::seal(key.as_ref(), &root, &b.aad("local-root", &generation))?,
                generation: generation.clone(),
            };
            files.publish(&format!("local-{generation}.json"), &encode(&local)?, false)?;
            point(&files, Point::ProtectionPrepared, request.pause_at)?;
            report["candidateProtection"] = json!(generation);
            return Ok(Reply::secret(report, local_key.as_ref()));
        }
        Action::Inspect { .. } => {}
        _ => return Err(CoreError::new("invalid_action", "实验动作不可用")),
    }
    let report = if request.include_ledger {
        b.inspect_local(&files, &root)?
    } else {
        b.inspect(&files, &root)?
    };
    Ok(Reply::public(report))
}
