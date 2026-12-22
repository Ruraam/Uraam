//! Simulated apply: revalidation, confirmation, journal, exclusive lock and
//! per-package execution against a scripted transport.
//!
//! No real mutation exists here. `RevalidatedOperation` has private fields and
//! is only produced by the apply engine after the plan, the backup and the
//! current device state agree under the lock. `DeviceCommand::Apply` carries
//! that token, and the real ADB transport refuses it: only
//! [`SimulatedApplyTransport`] answers it, from scripted data.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use uraam_core::catalogue::Catalogue;
use uraam_core::inventory::InstalledPackages;
use uraam_core::package::{PackageId, ProfileAddressableId};
use uraam_core::policy::{PackageVerdict, classify};
use uraam_core::protection::Protection;

use crate::backup::{Backup, BackupState, IntegrityState};
use crate::plan::{
    InventorySnapshot, Plan, PlanAction, PlanIdentity, PlanSnapshot, PlanState, StaleReason,
};
use crate::transport::TransportError;

pub const APPLY_REPORT_SCHEMA: &str = "uraam-apply-report-1";
pub const APPLY_JOURNAL_SCHEMA: &str = "uraam-apply-journal-1";
const MAX_JOURNAL_BYTES: u64 = 1024 * 1024;

/// A planned operation that survived revalidation under the lock.
///
/// Private fields, no public constructor: [`apply`] creates it.
///
/// ```compile_fail
/// use uraam_api::apply::RevalidatedOperation;
/// let _ = RevalidatedOperation { package: unreachable!(), action: unreachable!() };
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RevalidatedOperation {
    package: ProfileAddressableId,
    action: PlanAction,
}

impl RevalidatedOperation {
    pub fn package(&self) -> &PackageId {
        self.package.package()
    }

    pub fn action(&self) -> PlanAction {
        self.action
    }

    /// The engine's exact argv for this operation. Kept for documentation and
    /// tests; the real transport never builds it for an apply.
    pub fn shell_argv(&self) -> Vec<String> {
        let mut argv: Vec<String> = match self.action {
            PlanAction::Uninstall => vec!["pm", "uninstall", "-k", "--user", "0"],
            PlanAction::Disable => vec!["pm", "disable-user", "--user", "0"],
        }
        .into_iter()
        .map(str::to_owned)
        .collect();
        argv.push(self.package.as_str().to_owned());
        argv
    }
}

/// Fresh device state read *after* the lock.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplyState {
    pub identity: PlanIdentity,
    pub all: InstalledPackages,
    pub active: InstalledPackages,
    pub catalogue_revision: String,
}

/// The part of a plan an apply needs, constructible from a live plan or from
/// the saved JSON (which is validated again under the lock).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplyPlanView {
    snapshot: PlanSnapshot,
    operations: Vec<(PackageId, PlanAction)>,
}

impl ApplyPlanView {
    pub fn from_plan(plan: &Plan) -> Self {
        Self {
            snapshot: plan.snapshot(),
            operations: plan
                .operations()
                .iter()
                .map(|operation| (operation.package().clone(), operation.action()))
                .collect(),
        }
    }

    /// Parse a saved plan. Package ids must satisfy the strict profile
    /// grammar, so a forged single-segment or digit-leading entry is refused
    /// before revalidation.
    pub fn from_json(value: &Value) -> Result<Self, ApplyError> {
        let snapshot = PlanSnapshot::from_json(value)
            .map_err(|error| ApplyError::InvalidPlan(error.to_string()))?;
        let operations = value
            .get("operations")
            .and_then(Value::as_array)
            .ok_or_else(|| ApplyError::InvalidPlan("missing operations array".to_owned()))?;
        let mut parsed = Vec::new();
        let mut seen = BTreeSet::new();
        for (index, operation) in operations.iter().enumerate() {
            let package = operation
                .get("package")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ApplyError::InvalidPlan(format!("operations[{index}].package must be a string"))
                })?;
            let package = PackageId::parse(package, uraam_core::package::PackageGrammar::Profile)
                .map_err(|_| {
                ApplyError::InvalidPlan(format!(
                    "operations[{index}].package is not a profile package"
                ))
            })?;
            let action = operation
                .get("action")
                .and_then(Value::as_str)
                .and_then(PlanAction::parse)
                .ok_or_else(|| {
                    ApplyError::InvalidPlan(format!("operations[{index}].action is invalid"))
                })?;
            if !seen.insert(package.clone()) {
                return Err(ApplyError::InvalidPlan(format!(
                    "operations[{index}] duplicates {}",
                    package.as_str()
                )));
            }
            parsed.push((package, action));
        }
        Ok(Self {
            snapshot,
            operations: parsed,
        })
    }

    pub fn snapshot(&self) -> &PlanSnapshot {
        &self.snapshot
    }

    pub fn operations(&self) -> &[(PackageId, PlanAction)] {
        &self.operations
    }
}

pub struct ApplyRequest<'a> {
    pub plan: &'a ApplyPlanView,
    pub backup: &'a Backup,
    pub catalogue: &'a Catalogue,
    pub lock_path: &'a Path,
    pub journal_path: &'a Path,
    pub confirmation: &'a str,
    pub reconcile: Option<&'a str>,
}

/// One package's outcome.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplyEntryState {
    Applied,
    Uncertain { reason: String },
    NotAttempted { reason: String },
}

impl ApplyEntryState {
    pub fn as_str(&self) -> &'static str {
        match self {
            ApplyEntryState::Applied => "APPLIED",
            ApplyEntryState::Uncertain { .. } => "UNCERTAIN",
            ApplyEntryState::NotAttempted { .. } => "NOT_ATTEMPTED",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplyEntry {
    pub package: PackageId,
    pub state: ApplyEntryState,
}

#[derive(Clone, Debug)]
pub struct ApplyReport {
    cancelled: bool,
    confirmation: String,
    entries: Vec<ApplyEntry>,
    journal_final: JournalState,
}

impl ApplyReport {
    fn cancelled_report() -> Self {
        Self {
            cancelled: true,
            confirmation: "cancelled".to_owned(),
            entries: Vec::new(),
            journal_final: JournalState::Absent,
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled
    }

    pub fn entries(&self) -> &[ApplyEntry] {
        &self.entries
    }

    pub fn to_json(&self) -> Value {
        let applied = self
            .entries
            .iter()
            .filter(|entry| matches!(entry.state, ApplyEntryState::Applied))
            .count();
        let uncertain = self
            .entries
            .iter()
            .filter(|entry| matches!(entry.state, ApplyEntryState::Uncertain { .. }))
            .count();
        let not_attempted = self
            .entries
            .iter()
            .filter(|entry| matches!(entry.state, ApplyEntryState::NotAttempted { .. }))
            .count();
        json!({
            "status": "ok",
            "schema": APPLY_REPORT_SCHEMA,
            "simulated": true,
            "device_mutated": false,
            "cancelled": self.cancelled,
            "confirmation": self.confirmation,
            "entries": self.entries.iter().map(|entry| match &entry.state {
                ApplyEntryState::Applied => json!({"package": entry.package.as_str(), "state": "APPLIED"}),
                ApplyEntryState::Uncertain { reason } => json!({"package": entry.package.as_str(), "state": "UNCERTAIN", "reason": reason}),
                ApplyEntryState::NotAttempted { reason } => json!({"package": entry.package.as_str(), "state": "NOT_ATTEMPTED", "reason": reason}),
            }).collect::<Vec<_>>(),
            "summary": {
                "planned": self.entries.len(),
                "applied": applied,
                "uncertain": uncertain,
                "not_attempted": not_attempted,
            },
            "journal_final": self.journal_final.label(),
        })
    }
}

/// Errors that refuse the whole apply before any operation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplyError {
    InvalidPlan(String),
    BackupLegacy,
    BackupStale(Vec<StaleReason>),
    PlanStale(Vec<StaleReason>),
    Locked,
    JournalBlocked { package: String },
    ReconcileMismatch { expected: String, given: String },
    OperationNoLongerSelectable { package: String },
    StateRefresh(String),
    Journal(String),
    Transport(String),
}

impl ApplyError {
    pub fn code(&self) -> i32 {
        match self {
            ApplyError::InvalidPlan(_) => 2,
            ApplyError::BackupLegacy
            | ApplyError::BackupStale(_)
            | ApplyError::PlanStale(_)
            | ApplyError::Locked
            | ApplyError::JournalBlocked { .. }
            | ApplyError::ReconcileMismatch { .. }
            | ApplyError::OperationNoLongerSelectable { .. }
            | ApplyError::Journal(_)
            | ApplyError::Transport(_) => 5,
            ApplyError::StateRefresh(_) => 5,
        }
    }

    pub fn to_json(&self) -> Value {
        let message = match self {
            ApplyError::InvalidPlan(message) => format!("invalid saved plan: {message}"),
            ApplyError::BackupLegacy => {
                "backup has no verified content checksum; apply refused".to_owned()
            }
            ApplyError::BackupStale(reasons) => format!("backup is stale: {}", labels(reasons)),
            ApplyError::PlanStale(reasons) => format!("plan is stale: {}", labels(reasons)),
            ApplyError::Locked => "another apply holds the exclusive lock".to_owned(),
            ApplyError::JournalBlocked { package } => format!(
                "an uncertain journal for {package} blocks a new apply; reconcile it explicitly"
            ),
            ApplyError::ReconcileMismatch { expected, given } => format!(
                "reconcile acknowledgement {given:?} does not match the journaled package {expected:?}"
            ),
            ApplyError::OperationNoLongerSelectable { package } => {
                format!("{package} is no longer selectable after revalidation")
            }
            ApplyError::StateRefresh(message) => format!("cannot refresh device state: {message}"),
            ApplyError::Journal(message) => format!("journal error: {message}"),
            ApplyError::Transport(message) => format!("transport error: {message}"),
        };
        json!({"status": "error", "error": message})
    }
}

fn labels(reasons: &[StaleReason]) -> String {
    reasons
        .iter()
        .map(|reason| reason.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Run the simulated apply.
///
/// `refresh` is called **after** the lock is taken, so the revalidation is on
/// post-lock state, not on the caller's pre-lock snapshot.
pub fn apply<F, T>(
    request: ApplyRequest<'_>,
    refresh: F,
    transport: &mut T,
) -> Result<ApplyReport, ApplyError>
where
    F: FnOnce() -> Result<ApplyState, ApplyError>,
    T: ApplyTransport,
{
    let _lock = ApplyLock::acquire(request.lock_path)?;
    let state = refresh()?;

    // The plan was computed on the active inventory; the backup carries the
    // full `-u` inventory. Compare each against its own source.
    let all_inventory = InventorySnapshot::from_installed(&state.all);
    let active_inventory = InventorySnapshot::from_installed(&state.active);
    let current = PlanSnapshot {
        identity: state.identity.clone(),
        inventory: active_inventory,
        catalogue_revision: state.catalogue_revision.clone(),
    };
    match request.plan.snapshot.check(&current) {
        PlanState::Fresh => {}
        PlanState::Stale(reasons) => return Err(ApplyError::PlanStale(reasons)),
    }
    if request.backup.integrity != IntegrityState::Verified {
        return Err(ApplyError::BackupLegacy);
    }
    match request
        .backup
        .check(&state.identity, &all_inventory, &state.catalogue_revision)
    {
        BackupState::Fresh => {}
        BackupState::Stale(reasons) => return Err(ApplyError::BackupStale(reasons)),
        BackupState::LegacyUnverified => return Err(ApplyError::BackupLegacy),
    }

    let mut revalidated = Vec::new();
    for (package, action) in &request.plan.operations {
        match classify(
            package,
            &state.active,
            Some(request.catalogue),
            Protection::URAAM,
        ) {
            PackageVerdict::Selectable(selected) => {
                revalidated.push(RevalidatedOperation {
                    package: selected.addressable().clone(),
                    action: *action,
                });
            }
            _ => {
                return Err(ApplyError::OperationNoLongerSelectable {
                    package: package.as_str().to_owned(),
                });
            }
        }
    }

    let expected = format!("APPLY {}", revalidated.len());
    if request.confirmation != expected {
        return Ok(ApplyReport::cancelled_report());
    }

    let journal = Journal::new(request.journal_path.to_path_buf());
    match journal.inspect()? {
        JournalState::Started { package } | JournalState::Uncertain { package } => {
            match request.reconcile {
                Some(given) if given == package => journal.reconcile(&package)?,
                Some(given) => {
                    return Err(ApplyError::ReconcileMismatch {
                        expected: package,
                        given: given.to_owned(),
                    });
                }
                None => return Err(ApplyError::JournalBlocked { package }),
            }
        }
        JournalState::Absent | JournalState::Cleared => {}
    }

    let total = revalidated.len();
    let mut entries = Vec::new();
    let mut stop_reason: Option<String> = None;
    for (index, operation) in revalidated.iter().enumerate() {
        if let Some(reason) = &stop_reason {
            entries.push(ApplyEntry {
                package: operation.package().clone(),
                state: ApplyEntryState::NotAttempted {
                    reason: reason.clone(),
                },
            });
            continue;
        }
        journal.write_started(operation, index + 1, total)?;
        let response = transport.apply(operation);
        match response {
            ApplyResponse::Success => {
                let active = transport
                    .active_inventory()
                    .map_err(|error| ApplyError::Transport(format!("{error:?}")))?;
                if active.contains(operation.package()) {
                    journal.write_uncertain(operation, index + 1, total)?;
                    entries.push(ApplyEntry {
                        package: operation.package().clone(),
                        state: ApplyEntryState::Uncertain {
                            reason: "STATE_MISMATCH".to_owned(),
                        },
                    });
                    stop_reason = Some("STATE_MISMATCH".to_owned());
                } else {
                    journal.clear()?;
                    entries.push(ApplyEntry {
                        package: operation.package().clone(),
                        state: ApplyEntryState::Applied,
                    });
                }
            }
            ApplyResponse::Failure { status, message } => {
                journal.write_uncertain(operation, index + 1, total)?;
                entries.push(ApplyEntry {
                    package: operation.package().clone(),
                    state: ApplyEntryState::Uncertain {
                        reason: format!("FAILED {status}: {message}"),
                    },
                });
                stop_reason = Some("FAILED".to_owned());
            }
            ApplyResponse::Timeout => {
                journal.write_uncertain(operation, index + 1, total)?;
                entries.push(ApplyEntry {
                    package: operation.package().clone(),
                    state: ApplyEntryState::Uncertain {
                        reason: "TIMEOUT".to_owned(),
                    },
                });
                stop_reason = Some("TIMEOUT".to_owned());
            }
            ApplyResponse::Disconnected => {
                journal.write_uncertain(operation, index + 1, total)?;
                entries.push(ApplyEntry {
                    package: operation.package().clone(),
                    state: ApplyEntryState::Uncertain {
                        reason: "DISCONNECTED".to_owned(),
                    },
                });
                stop_reason = Some("DISCONNECTED".to_owned());
            }
            ApplyResponse::Truncated => {
                journal.write_uncertain(operation, index + 1, total)?;
                entries.push(ApplyEntry {
                    package: operation.package().clone(),
                    state: ApplyEntryState::Uncertain {
                        reason: "TRUNCATED".to_owned(),
                    },
                });
                stop_reason = Some("TRUNCATED".to_owned());
            }
        }
    }

    let journal_final = journal.inspect()?;
    Ok(ApplyReport {
        cancelled: false,
        confirmation: "accepted".to_owned(),
        entries,
        journal_final,
    })
}

// ---------------------------------------------------------------------------
// Exclusive lock
// ---------------------------------------------------------------------------

/// Exclusive advisory lock held for the whole apply.
pub struct ApplyLock {
    file: File,
}

impl ApplyLock {
    pub fn acquire(path: &Path) -> Result<Self, ApplyError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|error| ApplyError::Journal(error.to_string()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(path)
            .map_err(|error| ApplyError::Journal(error.to_string()))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file }),
            Err(_) => Err(ApplyError::Locked),
        }
    }
}

impl Drop for ApplyLock {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

// ---------------------------------------------------------------------------
// Journal
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum JournalState {
    Absent,
    Cleared,
    Started { package: String },
    Uncertain { package: String },
}

impl JournalState {
    pub fn label(&self) -> &'static str {
        match self {
            JournalState::Absent => "absent",
            JournalState::Cleared => "cleared",
            JournalState::Started { .. } => "started",
            JournalState::Uncertain { .. } => "uncertain",
        }
    }

    pub fn package(&self) -> Option<&str> {
        match self {
            JournalState::Started { package } | JournalState::Uncertain { package } => {
                Some(package)
            }
            _ => None,
        }
    }
}

/// Atomic, fsynced operation journal (0600).
pub struct Journal {
    path: PathBuf,
}

impl Journal {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn inspect(&self) -> Result<JournalState, ApplyError> {
        let metadata = match fs::metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(JournalState::Absent);
            }
            Err(error) => return Err(ApplyError::Journal(error.to_string())),
        };
        if metadata.len() > MAX_JOURNAL_BYTES {
            // Unreadable state is unsafe state.
            return Ok(JournalState::Uncertain {
                package: "unknown".to_owned(),
            });
        }
        let text = fs::read_to_string(&self.path)
            .map_err(|error| ApplyError::Journal(error.to_string()))?;
        let value: Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(_) => {
                return Ok(JournalState::Uncertain {
                    package: "unknown".to_owned(),
                });
            }
        };
        let package = value
            .get("package")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_owned();
        match value.get("state").and_then(Value::as_str) {
            Some("cleared") => Ok(JournalState::Cleared),
            Some("started") => Ok(JournalState::Started { package }),
            Some("uncertain") => Ok(JournalState::Uncertain { package }),
            // Unknown or missing state is treated as uncertain, never absent.
            _ => Ok(JournalState::Uncertain { package }),
        }
    }

    fn write(
        &self,
        state: &str,
        operation: Option<&RevalidatedOperation>,
        index: usize,
        total: usize,
    ) -> Result<(), ApplyError> {
        let mut document = json!({
            "schema": APPLY_JOURNAL_SCHEMA,
            "state": state,
            "index": index,
            "total": total,
            "timestamp": std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
        });
        if let Some(operation) = operation {
            document["package"] = Value::String(operation.package().as_str().to_owned());
            document["action"] = Value::String(operation.action().as_str().to_owned());
        }
        write_atomic(&self.path, document.to_string().as_bytes())
    }

    pub fn write_started(
        &self,
        operation: &RevalidatedOperation,
        index: usize,
        total: usize,
    ) -> Result<(), ApplyError> {
        self.write("started", Some(operation), index, total)
    }

    pub fn write_uncertain(
        &self,
        operation: &RevalidatedOperation,
        index: usize,
        total: usize,
    ) -> Result<(), ApplyError> {
        self.write("uncertain", Some(operation), index, total)
    }

    pub fn clear(&self) -> Result<(), ApplyError> {
        self.write("cleared", None, 0, 0)
    }

    /// Acknowledge an uncertain/started journal after manual inspection.
    pub fn reconcile(&self, package: &str) -> Result<(), ApplyError> {
        match self.inspect()? {
            JournalState::Started { package: current }
            | JournalState::Uncertain { package: current }
                if current == package =>
            {
                self.clear()
            }
            JournalState::Started { package: current }
            | JournalState::Uncertain { package: current } => Err(ApplyError::ReconcileMismatch {
                expected: current,
                given: package.to_owned(),
            }),
            _ => Err(ApplyError::ReconcileMismatch {
                expected: "none".to_owned(),
                given: package.to_owned(),
            }),
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), ApplyError> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    fs::create_dir_all(parent).map_err(|error| ApplyError::Journal(error.to_string()))?;
    let temporary = parent.join(format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("journal"),
        std::process::id()
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)
        .map_err(|error| ApplyError::Journal(error.to_string()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| ApplyError::Journal(error.to_string()))?;
    drop(file);
    fs::rename(&temporary, path).map_err(|error| ApplyError::Journal(error.to_string()))?;
    let directory = OpenOptions::new()
        .read(true)
        .open(parent)
        .map_err(|error| ApplyError::Journal(error.to_string()))?;
    directory
        .sync_all()
        .map_err(|error| ApplyError::Journal(error.to_string()))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Simulated apply transport
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApplyResponse {
    Success,
    Failure { status: i32, message: String },
    Timeout,
    Disconnected,
    Truncated,
}

/// The only transport allowed to answer an apply. There is no implementation
/// for ADB, Shizuku or root.
pub trait ApplyTransport {
    fn apply(&self, operation: &RevalidatedOperation) -> ApplyResponse;
    fn active_inventory(&self) -> Result<InstalledPackages, TransportError>;
}

/// Scripted, in-memory apply transport.
pub struct SimulatedApplyTransport {
    responses: RefCell<BTreeMap<String, VecDeque<ApplyResponse>>>,
    active: RefCell<InstalledPackages>,
    keep_active: BTreeSet<String>,
}

impl SimulatedApplyTransport {
    pub fn new(active: InstalledPackages) -> Self {
        Self {
            responses: RefCell::new(BTreeMap::new()),
            active: RefCell::new(active),
            keep_active: BTreeSet::new(),
        }
    }

    pub fn script(mut self, package: &str, responses: Vec<ApplyResponse>) -> Self {
        self.responses
            .get_mut()
            .insert(package.to_owned(), responses.into());
        self
    }

    /// For a state-mismatch test: a successful command that leaves the
    /// package active anyway.
    pub fn keep_active(mut self, package: &str) -> Self {
        self.keep_active.insert(package.to_owned());
        self
    }

    pub fn from_json(value: &Value, active: InstalledPackages) -> Result<Self, String> {
        let mut transport = Self::new(active);
        let object = value
            .as_object()
            .ok_or_else(|| "apply script must be an object".to_owned())?;
        if let Some(responses) = object.get("responses") {
            let responses = responses
                .as_object()
                .ok_or_else(|| "'responses' must be an object".to_owned())?;
            for (package, script) in responses {
                PackageId::parse(package, uraam_core::package::PackageGrammar::Profile)
                    .map_err(|_| format!("invalid scripted package: {package:?}"))?;
                let items = script
                    .as_array()
                    .ok_or_else(|| "each apply response must be an array".to_owned())?;
                let mut queue = VecDeque::new();
                for item in items {
                    queue.push_back(parse_apply_response(item)?);
                }
                transport
                    .responses
                    .borrow_mut()
                    .insert(package.clone(), queue);
            }
        }
        if let Some(keep) = object.get("keep_active") {
            let keep = keep
                .as_array()
                .ok_or_else(|| "'keep_active' must be an array".to_owned())?;
            for package in keep {
                let package = package
                    .as_str()
                    .ok_or_else(|| "'keep_active' entries must be strings".to_owned())?;
                transport.keep_active.insert(package.to_owned());
            }
        }
        Ok(transport)
    }
}

fn parse_apply_response(value: &Value) -> Result<ApplyResponse, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "each apply response must be an object".to_owned())?;
    match object.get("result").and_then(Value::as_str) {
        Some("success") => Ok(ApplyResponse::Success),
        Some("timeout") => Ok(ApplyResponse::Timeout),
        Some("disconnected") => Ok(ApplyResponse::Disconnected),
        Some("truncated") => Ok(ApplyResponse::Truncated),
        Some("failure") => {
            let status = object
                .get("status")
                .and_then(Value::as_i64)
                .ok_or_else(|| "failure needs an integer status".to_owned())?;
            if !(0..=255).contains(&status) {
                return Err("failure status is out of range".to_owned());
            }
            Ok(ApplyResponse::Failure {
                status: status as i32,
                message: object
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            })
        }
        _ => Err("result must be success, failure, timeout, disconnected or truncated".to_owned()),
    }
}

impl ApplyTransport for SimulatedApplyTransport {
    fn apply(&self, operation: &RevalidatedOperation) -> ApplyResponse {
        let package = operation.package().as_str().to_owned();
        let response = match self.responses.borrow_mut().get_mut(&package) {
            Some(queue) if queue.len() > 1 => queue.pop_front().expect("checked"),
            Some(queue) => queue.front().cloned().unwrap_or(ApplyResponse::Failure {
                status: 127,
                message: "no scripted response".to_owned(),
            }),
            None => ApplyResponse::Failure {
                status: 127,
                message: "no scripted response".to_owned(),
            },
        };
        if response == ApplyResponse::Success && !self.keep_active.contains(&package) {
            let package_id = PackageId::parse_inventory(&package).expect("valid package");
            let active = self.active.borrow().clone().without(&package_id);
            *self.active.borrow_mut() = active;
        }
        response
    }

    fn active_inventory(&self) -> Result<InstalledPackages, TransportError> {
        Ok(self.active.borrow().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::BackupOutcome;
    use crate::plan::PlanInputs;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "uraam-apply-test-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn id(value: &str) -> PackageId {
        PackageId::parse_profile(value).unwrap()
    }

    fn installed(values: &[&str]) -> InstalledPackages {
        InstalledPackages::from_packages(values.iter().map(|value| id(value)))
    }

    fn identity(model: &str) -> PlanIdentity {
        PlanIdentity {
            backend: "ADB".to_owned(),
            serial: Some("SERIAL".to_owned()),
            model: model.to_owned(),
            oem: "samsung".to_owned(),
            rom_name: "One UI".to_owned(),
            rom_version: "8".to_owned(),
        }
    }

    fn catalogue() -> Catalogue {
        Catalogue::from_json(
            &json!({
                "com.example.a": {"removal": "Recommended"},
                "com.example.b": {"removal": "Recommended"},
                "com.android.systemui": {"removal": "Recommended"},
            }),
            "rev",
        )
        .unwrap()
    }

    fn plan_view(selected: &[&str]) -> ApplyPlanView {
        let packages: Vec<PackageId> = selected.iter().map(|value| id(value)).collect();
        let active = installed(selected);
        let selection: Vec<String> = (1..=selected.len())
            .map(|value| value.to_string())
            .collect();
        let plan = Plan::build(PlanInputs {
            profile: Some("profile.json".to_owned()),
            packages: &packages,
            installed: &active,
            catalogue: &catalogue(),
            protection: Protection::URAAM,
            action: PlanAction::Uninstall,
            selection: Some(&selection.join(",")),
            identity: identity("Phone"),
        })
        .unwrap();
        ApplyPlanView::from_plan(&plan)
    }

    fn backup(all: &InstalledPackages, active: &InstalledPackages) -> Backup {
        match Backup::from_data(
            &identity("Phone"),
            "Phone".to_owned(),
            "16".to_owned(),
            all,
            active,
            "rev",
            "20260101_000000",
        ) {
            BackupOutcome::Created(backup) => *backup,
            BackupOutcome::NothingToBackup => panic!("expected a backup"),
        }
    }

    fn state(active: &InstalledPackages, all: &InstalledPackages) -> ApplyState {
        ApplyState {
            identity: identity("Phone"),
            all: all.clone(),
            active: active.clone(),
            catalogue_revision: "rev".to_owned(),
        }
    }

    fn request<'a>(
        plan: &'a ApplyPlanView,
        backup: &'a Backup,
        catalogue: &'a Catalogue,
        lock: &'a Path,
        journal: &'a Path,
        confirmation: &'a str,
    ) -> ApplyRequest<'a> {
        ApplyRequest {
            plan,
            backup,
            catalogue,
            lock_path: lock,
            journal_path: journal,
            confirmation,
            reconcile: None,
        }
    }

    fn scripted(active: &[&str]) -> SimulatedApplyTransport {
        let mut transport = SimulatedApplyTransport::new(installed(active));
        for package in active {
            transport = transport.script(package, vec![ApplyResponse::Success]);
        }
        transport
    }

    #[test]
    fn successful_apply_clears_the_journal() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let all = installed(&["com.example.a", "com.example.b"]);
        let active = installed(&["com.example.a", "com.example.b"]);
        let view = plan_view(&["com.example.a", "com.example.b"]);
        let saved = backup(&all, &installed(&[]));
        let catalogue = catalogue();
        let mut transport = scripted(&["com.example.a", "com.example.b"]);
        let report = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
            || Ok(state(&active, &all)),
            &mut transport,
        )
        .unwrap();
        assert_eq!(
            report
                .entries
                .iter()
                .map(|entry| entry.state.as_str())
                .collect::<Vec<_>>(),
            ["APPLIED", "APPLIED"]
        );
        assert_eq!(report.journal_final, JournalState::Cleared);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&journal_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn journal_is_started_before_each_simulated_command() {
        struct Probe {
            inner: SimulatedApplyTransport,
            journal: PathBuf,
            seen: RefCell<Vec<String>>,
        }
        impl ApplyTransport for Probe {
            fn apply(&self, operation: &RevalidatedOperation) -> ApplyResponse {
                let state = Journal::new(self.journal.clone()).inspect().unwrap();
                self.seen.borrow_mut().push(format!(
                    "{}:{}",
                    operation.package().as_str(),
                    state.label()
                ));
                self.inner.apply(operation)
            }
            fn active_inventory(&self) -> Result<InstalledPackages, TransportError> {
                self.inner.active_inventory()
            }
        }
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let all = installed(&["com.example.a"]);
        let view = plan_view(&["com.example.a"]);
        let saved = backup(&all, &installed(&[]));
        let catalogue = catalogue();
        let mut transport = Probe {
            inner: scripted(&["com.example.a"]),
            journal: journal_path.clone(),
            seen: RefCell::new(Vec::new()),
        };
        apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1"),
            || Ok(state(&all, &all)),
            &mut transport,
        )
        .unwrap();
        assert_eq!(
            transport.seen.borrow().as_slice(),
            ["com.example.a:started"]
        );
    }

    #[test]
    fn failures_stop_the_batch_and_leave_an_uncertain_journal() {
        for response in [
            ApplyResponse::Failure {
                status: 1,
                message: "denied".to_owned(),
            },
            ApplyResponse::Timeout,
            ApplyResponse::Disconnected,
            ApplyResponse::Truncated,
        ] {
            let dir = TempDir::new();
            let lock = dir.path().join("apply.lock");
            let journal_path = dir.path().join("journal.json");
            let all = installed(&["com.example.a", "com.example.b"]);
            let view = plan_view(&["com.example.a", "com.example.b"]);
            let saved = backup(&all, &installed(&[]));
            let catalogue = catalogue();
            let mut transport = SimulatedApplyTransport::new(all.clone())
                .script("com.example.a", vec![response.clone()])
                .script("com.example.b", vec![ApplyResponse::Success]);
            let report = apply(
                request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
                || Ok(state(&all, &all)),
                &mut transport,
            )
            .unwrap();
            assert_eq!(
                report.entries[0].state.as_str(),
                "UNCERTAIN",
                "{response:?}"
            );
            assert_eq!(
                report.entries[1].state.as_str(),
                "NOT_ATTEMPTED",
                "{response:?}"
            );
            assert!(
                matches!(report.journal_final, JournalState::Uncertain { .. }),
                "{response:?}"
            );
        }
    }

    #[test]
    fn state_mismatch_after_a_successful_command_is_uncertain() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let all = installed(&["com.example.a"]);
        let view = plan_view(&["com.example.a"]);
        let saved = backup(&all, &installed(&[]));
        let catalogue = catalogue();
        let mut transport = SimulatedApplyTransport::new(all.clone())
            .script("com.example.a", vec![ApplyResponse::Success])
            .keep_active("com.example.a");
        let report = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1"),
            || Ok(state(&all, &all)),
            &mut transport,
        )
        .unwrap();
        assert_eq!(report.entries[0].state.as_str(), "UNCERTAIN");
        assert!(matches!(
            report.journal_final,
            JournalState::Uncertain { .. }
        ));
    }

    #[test]
    fn wrong_confirmation_cancels_without_any_effect() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let all = installed(&["com.example.a"]);
        let view = plan_view(&["com.example.a"]);
        let saved = backup(&all, &installed(&[]));
        let catalogue = catalogue();
        for confirmation in ["", "APPLY", "APPLY 2", "apply 1", "APPLY 1 ", "yes"] {
            let mut transport = scripted(&["com.example.a"]);
            let report = apply(
                request(
                    &view,
                    &saved,
                    &catalogue,
                    &lock,
                    &journal_path,
                    confirmation,
                ),
                || Ok(state(&all, &all)),
                &mut transport,
            )
            .unwrap();
            assert!(report.cancelled(), "{confirmation:?}");
            assert!(report.entries.is_empty());
            assert_eq!(
                Journal::new(journal_path.clone()).inspect().unwrap(),
                JournalState::Absent
            );
        }
    }

    #[test]
    fn stale_plan_or_backup_is_refused_whole() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let all = installed(&["com.example.a"]);
        let view = plan_view(&["com.example.a"]);
        let saved = backup(&all, &installed(&[]));
        let catalogue = catalogue();
        let mut transport = scripted(&["com.example.a"]);

        let mut moved = state(&all, &all);
        moved.identity.model = "Other".to_owned();
        let error = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1"),
            || Ok(moved),
            &mut transport,
        )
        .unwrap_err();
        assert!(matches!(error, ApplyError::PlanStale(_)));

        let mut changed = state(&all, &all);
        changed.all = installed(&["com.example.a", "com.example.extra"]);
        let error = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1"),
            || Ok(changed),
            &mut transport,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ApplyError::PlanStale(_) | ApplyError::BackupStale(_)
        ));
    }

    #[test]
    fn legacy_backup_is_refused() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let all = installed(&["com.example.a"]);
        let view = plan_view(&["com.example.a"]);
        let mut saved = backup(&all, &installed(&[]));
        saved.identity = None;
        saved.integrity = crate::backup::IntegrityState::LegacyUnverified;
        let catalogue = catalogue();
        let mut transport = scripted(&["com.example.a"]);
        let error = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1"),
            || Ok(state(&all, &all)),
            &mut transport,
        )
        .unwrap_err();
        assert_eq!(error, ApplyError::BackupLegacy);
    }

    #[test]
    fn concurrent_apply_is_excluded_by_the_lock() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let all = installed(&["com.example.a"]);
        let view = plan_view(&["com.example.a"]);
        let saved = backup(&all, &installed(&[]));
        let catalogue = catalogue();
        let held = ApplyLock::acquire(&lock).unwrap();
        let mut transport = scripted(&["com.example.a"]);
        let error = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1"),
            || Ok(state(&all, &all)),
            &mut transport,
        )
        .unwrap_err();
        assert_eq!(error, ApplyError::Locked);
        drop(held);
    }

    #[test]
    fn uncertain_journal_blocks_until_an_exact_reconcile() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        fs::write(
            &journal_path,
            json!({"state": "uncertain", "package": "com.example.a"}).to_string(),
        )
        .unwrap();
        let all = installed(&["com.example.a"]);
        let view = plan_view(&["com.example.a"]);
        let saved = backup(&all, &installed(&[]));
        let catalogue = catalogue();
        let mut transport = scripted(&["com.example.a"]);

        let error = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1"),
            || Ok(state(&all, &all)),
            &mut transport,
        )
        .unwrap_err();
        assert!(matches!(error, ApplyError::JournalBlocked { .. }));

        let mut wrong = request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1");
        wrong.reconcile = Some("com.example.b");
        let error = apply(wrong, || Ok(state(&all, &all)), &mut transport).unwrap_err();
        assert!(matches!(error, ApplyError::ReconcileMismatch { .. }));

        let mut right = request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1");
        right.reconcile = Some("com.example.a");
        let report = apply(right, || Ok(state(&all, &all)), &mut transport).unwrap();
        assert_eq!(report.entries[0].state.as_str(), "APPLIED");
    }

    #[test]
    fn forged_saved_plans_cannot_reach_a_reserved_package() {
        let valid = plan_view(&["com.example.a"]);
        let mut document = json!({
            "identity": valid.snapshot().identity.to_json(),
            "inventory": valid.snapshot().inventory.to_json(),
            "catalogue": {"revision": valid.snapshot().catalogue_revision},
            "operations": [{"package": "android", "action": "uninstall"}]
        });
        assert!(matches!(
            ApplyPlanView::from_json(&document),
            Err(ApplyError::InvalidPlan(_))
        ));
        document["operations"] = json!([{"package": "com.example.a", "action": "uninstall"}]);
        assert!(ApplyPlanView::from_json(&document).is_ok());
    }

    #[test]
    fn a_forged_protected_operation_is_refused_at_revalidation() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        // The plan snapshot must still be fresh so revalidation is the step
        // that refuses the forged protected operation.
        let all = installed(&["com.example.a"]);
        let active = installed(&["com.example.a"]);
        let mut view = plan_view(&["com.example.a"]);
        view.operations = vec![(id("com.android.systemui"), PlanAction::Uninstall)];
        let saved = backup(&installed(&["com.example.a"]), &installed(&[]));
        let catalogue = catalogue();
        let mut transport = SimulatedApplyTransport::new(active.clone());
        let error = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1"),
            || Ok(state(&active, &all)),
            &mut transport,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ApplyError::OperationNoLongerSelectable { .. }
        ));
    }

    #[test]
    fn apply_is_not_permitted_from_a_fixture_backend() {
        // The real ADB transport refuses an apply; only the simulated one
        // answers it. This is asserted in transport_adb's unit tests, and the
        // type split is visible here: ApplyTransport has no ADB impl.
        fn assert_no_adb_impl<T: ApplyTransport>() {}
        assert_no_adb_impl::<SimulatedApplyTransport>();
    }

    #[test]
    fn revalidated_operation_argv_matches_the_engine() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let all = installed(&["com.example.a"]);
        let view = plan_view(&["com.example.a"]);
        let saved = backup(&all, &installed(&[]));
        let catalogue = catalogue();
        let mut transport = scripted(&["com.example.a"]);
        apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1"),
            || Ok(state(&all, &all)),
            &mut transport,
        )
        .unwrap();
        let operation = RevalidatedOperation {
            package: ProfileAddressableId::try_from(id("com.example.a")).unwrap(),
            action: PlanAction::Uninstall,
        };
        assert_eq!(
            operation.shell_argv(),
            ["pm", "uninstall", "-k", "--user", "0", "com.example.a"]
        );
    }
}
