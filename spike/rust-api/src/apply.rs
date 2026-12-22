//! Simulated apply: revalidation, confirmation, journal, exclusive lock and
//! per-package execution against a scripted transport.
//!
//! No real mutation exists here. `RevalidatedOperation` has private fields and
//! is only produced by the apply engine after the plan, the backup and the
//! current device state agree under the lock. `DeviceCommand::Apply` carries
//! that token, and the real ADB transport refuses it: only
//! [`SimulatedApplyTransport`] answers it, from scripted data.
//!
//! The journal is an append-only event history (started/uncertain/cleared)
//! with identity (serial hashed, never stored), plan hash, backup reference
//! and hash, precise package state before/after and timestamps. Clearing
//! appends an event; it never erases recovery information. An uncertain
//! journal blocks a new apply until an explicit reconciliation that checks the
//! device identity and the package state.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use uraam_core::catalogue::Catalogue;
use uraam_core::package::{PackageId, ProfileAddressableId};
use uraam_core::policy::{PackageVerdict, classify};
use uraam_core::protection::Protection;

use crate::backup::{Backup, BackupState, IntegrityState};
use crate::mutation::MutationSummary;
use crate::plan::{
    InventorySnapshot, Plan, PlanAction, PlanIdentity, PlanSnapshot, PlanState, StaleReason,
};
use crate::reversibility::Reversibility;
use crate::sha256::sha256_hex;
use crate::state::{DeviceInventoryState, PackageState};
use crate::transport::TransportError;

pub const APPLY_REPORT_SCHEMA: &str = "uraam-apply-report-1";
pub const APPLY_JOURNAL_SCHEMA: &str = "uraam-apply-journal-1";
const MAX_JOURNAL_BYTES: u64 = 4 * 1024 * 1024;
const JOURNAL_ARCHIVE_BYTES: u64 = 64 * 1024;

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
    pub inventory: DeviceInventoryState,
    pub catalogue_revision: String,
    pub catalogue_sha256: String,
    /// Fresh reversal verdicts, read under the lock.
    pub reversibility: BTreeMap<PackageId, Reversibility>,
}

/// The part of a plan an apply needs, constructible from a live plan or from
/// the saved JSON (which is validated again under the lock).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplyPlanView {
    snapshot: PlanSnapshot,
    operations: Vec<(PackageId, PlanAction)>,
    reversibility: BTreeMap<PackageId, Reversibility>,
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
            reversibility: plan
                .operations()
                .iter()
                .map(|operation| {
                    (
                        operation.package().clone(),
                        operation.reversibility().clone(),
                    )
                })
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
        let mut reversibility = BTreeMap::new();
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
            let verdict = operation
                .get("reversibility")
                .and_then(Reversibility::from_json)
                .ok_or_else(|| {
                    ApplyError::InvalidPlan(format!(
                        "operations[{index}].reversibility is missing or invalid"
                    ))
                })?;
            reversibility.insert(package.clone(), verdict);
            parsed.push((package, action));
        }
        Ok(Self {
            snapshot,
            operations: parsed,
            reversibility,
        })
    }

    pub fn snapshot(&self) -> &PlanSnapshot {
        &self.snapshot
    }

    /// The plan's reversal verdict for one operation.
    pub fn reversibility(&self, package: &PackageId) -> Option<&Reversibility> {
        self.reversibility.get(package)
    }

    pub fn operations(&self) -> &[(PackageId, PlanAction)] {
        &self.operations
    }
}

pub struct ApplyRequest<'a> {
    pub plan: &'a ApplyPlanView,
    pub backup: &'a Backup,
    pub backup_path: &'a str,
    pub catalogue: &'a Catalogue,
    pub lock_path: &'a Path,
    pub journal_path: &'a Path,
    pub confirmation: &'a str,
    pub reconcile: Option<&'a str>,
    /// Accept operations whose APK code is on a writable partition. The
    /// confirmation becomes `APPLY N CONDITIONAL`.
    pub allow_conditional: bool,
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
    pub before: Option<PackageState>,
    pub after: Option<PackageState>,
    pub state: ApplyEntryState,
}

#[derive(Clone, Debug)]
pub struct ApplyReport {
    cancelled: bool,
    simulated: bool,
    confirmation: String,
    catalogue_revision: String,
    catalogue_sha256: String,
    entries: Vec<ApplyEntry>,
    journal_final: JournalState,
    journal_error: Option<String>,
}

impl ApplyReport {
    fn cancelled_report(
        simulated: bool,
        journal_final: JournalState,
        catalogue_revision: String,
        catalogue_sha256: String,
    ) -> Self {
        Self {
            cancelled: true,
            simulated,
            confirmation: "cancelled".to_owned(),
            catalogue_revision,
            catalogue_sha256,
            entries: Vec::new(),
            journal_final,
            journal_error: None,
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled
    }

    pub fn entries(&self) -> &[ApplyEntry] {
        &self.entries
    }

    pub fn journal_final(&self) -> &JournalState {
        &self.journal_final
    }

    /// Name every package by what is known about its device mutation.
    pub fn mutation_summary(&self) -> MutationSummary {
        let mut summary = MutationSummary::default();
        if self.simulated {
            return summary;
        }
        for entry in &self.entries {
            let package = entry.package.as_str().to_owned();
            match &entry.state {
                ApplyEntryState::Applied => summary.confirmed.push(package),
                ApplyEntryState::Uncertain { reason } => match reason.as_str() {
                    // No command was sent: the journal write failed first.
                    "JOURNAL_WRITE_FAILED" => {}
                    // The engine could not observe or record the result.
                    "STATE_READ_FAILED" | "JOURNAL_CLEAR_FAILED" => summary.uncertain.push(package),
                    // A command was sent and the outcome is not proven.
                    _ => summary.potential.push(package),
                },
                ApplyEntryState::NotAttempted { .. } => {}
            }
        }
        summary
    }

    pub fn to_json(&self) -> Value {
        let count = |class: &str| {
            self.entries
                .iter()
                .filter(|entry| {
                    matches!(
                        (&entry.state, class),
                        (ApplyEntryState::Applied, "applied")
                            | (ApplyEntryState::Uncertain { .. }, "uncertain")
                            | (ApplyEntryState::NotAttempted { .. }, "not_attempted")
                    )
                })
                .count()
        };
        json!({
            "status": "ok",
            "schema": APPLY_REPORT_SCHEMA,
            "simulated": self.simulated,
            "device_mutation": self.mutation_summary().to_json(),
            "cancelled": self.cancelled,
            "confirmation": self.confirmation,
            "catalogue": {
                "revision": self.catalogue_revision,
                "sha256": self.catalogue_sha256
            },
            "entries": self.entries.iter().map(|entry| {
                let mut value = json!({
                    "package": entry.package.as_str(),
                    "state": entry.state.as_str(),
                    "before": entry.before.map(PackageState::as_str),
                    "after": entry.after.map(PackageState::as_str),
                });
                if let ApplyEntryState::Uncertain { reason } | ApplyEntryState::NotAttempted { reason } = &entry.state {
                    value["reason"] = Value::String(reason.clone());
                }
                value
            }).collect::<Vec<_>>(),
            "summary": {
                "planned": self.entries.len(),
                "applied": count("applied"),
                "uncertain": count("uncertain"),
                "not_attempted": count("not_attempted"),
            },
            "journal_final": self.journal_final.label(),
            "journal_error": self.journal_error,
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
    JournalBlocked {
        package: String,
    },
    ReconcileMismatch {
        expected: String,
        given: String,
    },
    IdentityMismatch,
    OperationNoLongerSelectable {
        package: String,
    },
    /// The APK code needed to undo an operation is no longer available.
    ReversibilityLost {
        package: String,
    },
    /// Some operations are only conditionally reversible and the run did not
    /// opt in with the reinforced confirmation.
    ConditionalNotAllowed {
        packages: Vec<String>,
    },
    StateRefresh(String),
    Journal(String),
    Transport(String),
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = self
            .to_json()
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("apply refused")
            .to_owned();
        f.write_str(&message)
    }
}

impl std::error::Error for ApplyError {}

impl ApplyError {
    pub fn code(&self) -> i32 {
        match self {
            ApplyError::InvalidPlan(_) => 2,
            _ => 5,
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
            ApplyError::IdentityMismatch => {
                "the journal belongs to another device identity; reconciliation refused".to_owned()
            }
            ApplyError::OperationNoLongerSelectable { package } => {
                format!("{package} is no longer selectable after revalidation")
            }
            ApplyError::ReversibilityLost { package } => format!(
                "the APK code for {package} is no longer available; refusing before any mutation"
            ),
            ApplyError::ConditionalNotAllowed { packages } => format!(
                "conditional reversibility for {}: the APK may be deleted by the uninstall and the restore is not guaranteed; pass --allow-conditional and confirm APPLY N CONDITIONAL",
                packages.join(", ")
            ),
            ApplyError::StateRefresh(message) => {
                format!("cannot refresh device state: {message}")
            }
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
/// post-lock state.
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
    let all_inventory = InventorySnapshot::from_installed(&state.inventory.all);
    let active_inventory = InventorySnapshot::from_installed(&state.inventory.active);
    let current = PlanSnapshot {
        identity: state.identity.clone(),
        inventory: active_inventory,
        catalogue_revision: state.catalogue_revision.clone(),
        catalogue_sha256: state.catalogue_sha256.clone(),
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
            &state.inventory.active,
            Some(request.catalogue),
            Protection::URAAM,
        ) {
            PackageVerdict::Selectable(selected) => {
                // The plan's reversal verdict must still hold, and an
                // unavailable one is never applied.
                match (
                    request.plan.reversibility.get(package),
                    state.reversibility.get(package),
                ) {
                    (Some(planned), Some(current))
                        if !planned.is_unavailable() && planned == current => {}
                    _ => {
                        return Err(ApplyError::ReversibilityLost {
                            package: package.as_str().to_owned(),
                        });
                    }
                }
                revalidated.push(RevalidatedOperation {
                    package: selected.addressable().clone(),
                    action: *action,
                })
            }
            _ => {
                return Err(ApplyError::OperationNoLongerSelectable {
                    package: package.as_str().to_owned(),
                });
            }
        }
    }

    // Journal first, confirmation second: an uncertain journal is reported
    // even when the confirmation is wrong or absent.
    let journal = Journal::new(request.journal_path.to_path_buf());
    let snapshot = journal.inspect()?;
    match &snapshot.state {
        JournalState::Started { .. } | JournalState::Uncertain { .. } => {
            let record = snapshot
                .record
                .clone()
                .ok_or_else(|| ApplyError::JournalBlocked {
                    package: "unknown".to_owned(),
                })?;
            match request.reconcile {
                Some(given) if given == record.package => {
                    let package =
                        PackageId::parse(given, uraam_core::package::PackageGrammar::Inventory)
                            .map_err(|_| ApplyError::ReconcileMismatch {
                                expected: record.package.clone(),
                                given: given.to_owned(),
                            })?;
                    let package_state = state.inventory.package_state(&package);
                    journal.reconcile(given, &state.identity, package_state)?;
                }
                Some(given) => {
                    return Err(ApplyError::ReconcileMismatch {
                        expected: record.package,
                        given: given.to_owned(),
                    });
                }
                None => {
                    return Err(ApplyError::JournalBlocked {
                        package: record.package,
                    });
                }
            }
        }
        JournalState::Absent | JournalState::Cleared => {}
    }

    // A conditional verdict is refused by default; accepting it needs the
    // explicit flag and a reinforced confirmation that names the risk.
    let conditional: Vec<String> = revalidated
        .iter()
        .filter(|operation| {
            matches!(
                request.plan.reversibility.get(operation.package()),
                Some(Reversibility::Conditional { .. })
            )
        })
        .map(|operation| operation.package().as_str().to_owned())
        .collect();
    if !conditional.is_empty() && !request.allow_conditional {
        return Err(ApplyError::ConditionalNotAllowed {
            packages: conditional,
        });
    }
    let expected_confirmation = if conditional.is_empty() {
        format!("APPLY {}", revalidated.len())
    } else {
        format!("APPLY {} CONDITIONAL", revalidated.len())
    };
    if request.confirmation != expected_confirmation {
        // A cancel after a reconcile must not claim the journal is absent.
        let journal_final =
            journal
                .inspect()
                .map(|snapshot| snapshot.state)
                .unwrap_or(JournalState::Uncertain {
                    package: "unknown".to_owned(),
                });
        return Ok(ApplyReport::cancelled_report(
            transport.is_simulated(),
            journal_final,
            state.catalogue_revision.clone(),
            state.catalogue_sha256.clone(),
        ));
    }

    journal.archive_if_large()?;

    let plan_sha256 = sha256_hex(request.plan.snapshot.to_json().to_string().as_bytes());
    let backup_sha256 = request
        .backup
        .document
        .pointer("/integrity/value")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();

    let mut entries = Vec::new();
    let mut stop_reason: Option<String> = None;
    let mut journal_error: Option<String> = None;
    let total = revalidated.len();

    for (index, operation) in revalidated.iter().enumerate() {
        if let Some(reason) = &stop_reason {
            entries.push(ApplyEntry {
                package: operation.package().clone(),
                before: None,
                after: None,
                state: ApplyEntryState::NotAttempted {
                    reason: reason.clone(),
                },
            });
            continue;
        }
        let before = match transport.state() {
            Ok(state) => state.package_state(operation.package()),
            Err(_) => {
                entries.push(ApplyEntry {
                    package: operation.package().clone(),
                    before: None,
                    after: None,
                    state: ApplyEntryState::Uncertain {
                        reason: "STATE_READ_FAILED".to_owned(),
                    },
                });
                stop_reason = Some("STATE_READ_FAILED".to_owned());
                continue;
            }
        };
        let record = JournalRecord {
            package: operation.package().as_str().to_owned(),
            action: Some(operation.action().as_str().to_owned()),
            index: index + 1,
            total,
            identity: Some(JournalIdentity::from_plan(&state.identity)),
            catalogue_revision: Some(state.catalogue_revision.clone()),
            catalogue_sha256: Some(state.catalogue_sha256.clone()),
            plan_sha256: Some(plan_sha256.clone()),
            backup_path: Some(request.backup_path.to_owned()),
            backup_sha256: Some(backup_sha256.clone()),
            package_before: Some(before),
            package_after: None,
            reconciled: false,
            timestamp: now_secs(),
        };
        if let Err(error) = journal.append_started(&record) {
            journal_error = Some(error.to_string());
            entries.push(ApplyEntry {
                package: operation.package().clone(),
                before: Some(before),
                after: None,
                state: ApplyEntryState::Uncertain {
                    reason: "JOURNAL_WRITE_FAILED".to_owned(),
                },
            });
            stop_reason = Some("JOURNAL_WRITE_FAILED".to_owned());
            continue;
        }

        let response = transport.apply(operation);
        match response {
            ApplyResponse::Success => match transport.state() {
                Err(_) => {
                    let _ = journal.append_uncertain(&record, None);
                    entries.push(ApplyEntry {
                        package: operation.package().clone(),
                        before: Some(before),
                        after: None,
                        state: ApplyEntryState::Uncertain {
                            reason: "STATE_READ_FAILED".to_owned(),
                        },
                    });
                    stop_reason = Some("STATE_READ_FAILED".to_owned());
                }
                Ok(after_state) => {
                    let after = after_state.package_state(operation.package());
                    if !expected_after(operation.action()).contains(&after) {
                        let _ = journal.append_uncertain(&record, Some(after));
                        entries.push(ApplyEntry {
                            package: operation.package().clone(),
                            before: Some(before),
                            after: Some(after),
                            state: ApplyEntryState::Uncertain {
                                reason: "STATE_MISMATCH".to_owned(),
                            },
                        });
                        stop_reason = Some("STATE_MISMATCH".to_owned());
                    } else {
                        match journal.append_cleared(&record, Some(after), false) {
                            Ok(()) => entries.push(ApplyEntry {
                                package: operation.package().clone(),
                                before: Some(before),
                                after: Some(after),
                                state: ApplyEntryState::Applied,
                            }),
                            Err(error) => {
                                journal_error = Some(error.to_string());
                                entries.push(ApplyEntry {
                                    package: operation.package().clone(),
                                    before: Some(before),
                                    after: Some(after),
                                    state: ApplyEntryState::Uncertain {
                                        reason: "JOURNAL_CLEAR_FAILED".to_owned(),
                                    },
                                });
                                stop_reason = Some("JOURNAL_CLEAR_FAILED".to_owned());
                            }
                        }
                    }
                }
            },
            ApplyResponse::Failure { status, message } => {
                let _ = journal.append_uncertain(&record, None);
                entries.push(ApplyEntry {
                    package: operation.package().clone(),
                    before: Some(before),
                    after: None,
                    state: ApplyEntryState::Uncertain {
                        reason: format!("FAILED {status}: {message}"),
                    },
                });
                stop_reason = Some("FAILED".to_owned());
            }
            ApplyResponse::Timeout => {
                let _ = journal.append_uncertain(&record, None);
                entries.push(ApplyEntry {
                    package: operation.package().clone(),
                    before: Some(before),
                    after: None,
                    state: ApplyEntryState::Uncertain {
                        reason: "TIMEOUT".to_owned(),
                    },
                });
                stop_reason = Some("TIMEOUT".to_owned());
            }
            ApplyResponse::Disconnected => {
                let _ = journal.append_uncertain(&record, None);
                entries.push(ApplyEntry {
                    package: operation.package().clone(),
                    before: Some(before),
                    after: None,
                    state: ApplyEntryState::Uncertain {
                        reason: "DISCONNECTED".to_owned(),
                    },
                });
                stop_reason = Some("DISCONNECTED".to_owned());
            }
            ApplyResponse::Truncated => {
                let _ = journal.append_uncertain(&record, None);
                entries.push(ApplyEntry {
                    package: operation.package().clone(),
                    before: Some(before),
                    after: None,
                    state: ApplyEntryState::Uncertain {
                        reason: "TRUNCATED".to_owned(),
                    },
                });
                stop_reason = Some("TRUNCATED".to_owned());
            }
        }
    }

    let journal_final =
        journal
            .inspect()
            .map(|snapshot| snapshot.state)
            .unwrap_or(JournalState::Uncertain {
                package: "unknown".to_owned(),
            });
    Ok(ApplyReport {
        cancelled: false,
        simulated: transport.is_simulated(),
        catalogue_revision: state.catalogue_revision.clone(),
        catalogue_sha256: state.catalogue_sha256.clone(),
        confirmation: "accepted".to_owned(),
        entries,
        journal_final,
        journal_error,
    })
}

fn expected_after(action: PlanAction) -> &'static [PackageState] {
    match action {
        PlanAction::Uninstall => &[PackageState::UninstalledForUser, PackageState::Absent],
        PlanAction::Disable => &[PackageState::Disabled],
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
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
}

/// Device identity as stored in a journal: the serial is hashed, never kept.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JournalIdentity {
    backend: String,
    model: String,
    oem: String,
    rom_name: String,
    rom_version: String,
    serial_sha256: Option<String>,
}

impl JournalIdentity {
    pub fn from_plan(identity: &PlanIdentity) -> Self {
        Self {
            backend: identity.backend.clone(),
            model: identity.model.clone(),
            oem: identity.oem.clone(),
            rom_name: identity.rom_name.clone(),
            rom_version: identity.rom_version.clone(),
            serial_sha256: identity.serial.as_deref().map(|s| sha256_hex(s.as_bytes())),
        }
    }

    pub fn matches(&self, identity: &PlanIdentity) -> bool {
        self.backend == identity.backend
            && self.model == identity.model
            && self.oem == identity.oem
            && self.rom_name == identity.rom_name
            && self.rom_version == identity.rom_version
            && self.serial_sha256 == identity.serial.as_deref().map(|s| sha256_hex(s.as_bytes()))
    }

    fn to_json(&self) -> Value {
        json!({
            "backend": self.backend,
            "model": self.model,
            "oem": self.oem,
            "rom": {"name": self.rom_name, "version": self.rom_version},
            "serial_sha256": self.serial_sha256
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        Some(Self {
            backend: object.get("backend")?.as_str()?.to_owned(),
            model: object.get("model")?.as_str()?.to_owned(),
            oem: object.get("oem")?.as_str()?.to_owned(),
            rom_name: object.get("rom")?.get("name")?.as_str()?.to_owned(),
            rom_version: object.get("rom")?.get("version")?.as_str()?.to_owned(),
            serial_sha256: object
                .get("serial_sha256")
                .and_then(Value::as_str)
                .map(str::to_owned),
        })
    }
}

/// One operation record in the journal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JournalRecord {
    pub package: String,
    pub action: Option<String>,
    pub index: usize,
    pub total: usize,
    pub identity: Option<JournalIdentity>,
    pub catalogue_revision: Option<String>,
    pub catalogue_sha256: Option<String>,
    pub plan_sha256: Option<String>,
    pub backup_path: Option<String>,
    pub backup_sha256: Option<String>,
    pub package_before: Option<PackageState>,
    pub package_after: Option<PackageState>,
    pub reconciled: bool,
    pub timestamp: u64,
}

impl JournalRecord {
    fn to_json(&self, state: &str) -> Value {
        json!({
            "state": state,
            "package": self.package,
            "action": self.action,
            "index": self.index,
            "total": self.total,
            "timestamp": self.timestamp,
            "identity": self.identity.as_ref().map(JournalIdentity::to_json),
            "catalogue": {
                "revision": self.catalogue_revision,
                "sha256": self.catalogue_sha256
            },
            "plan_sha256": self.plan_sha256,
            "backup": {"path": self.backup_path, "sha256": self.backup_sha256},
            "package_before": self.package_before.map(PackageState::as_str),
            "package_after": self.package_after.map(PackageState::as_str),
            "reconciled": self.reconciled
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        Some(Self {
            package: object.get("package")?.as_str()?.to_owned(),
            action: object
                .get("action")
                .and_then(Value::as_str)
                .map(str::to_owned),
            index: object.get("index").and_then(Value::as_u64).unwrap_or(0) as usize,
            total: object.get("total").and_then(Value::as_u64).unwrap_or(0) as usize,
            identity: object.get("identity").and_then(JournalIdentity::from_json),
            catalogue_revision: object
                .get("catalogue")
                .and_then(Value::as_object)
                .and_then(|catalogue| catalogue.get("revision"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            catalogue_sha256: object
                .get("catalogue")
                .and_then(Value::as_object)
                .and_then(|catalogue| catalogue.get("sha256"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            plan_sha256: object
                .get("plan_sha256")
                .and_then(Value::as_str)
                .map(str::to_owned),
            backup_path: object
                .get("backup")
                .and_then(Value::as_object)
                .and_then(|backup| backup.get("path"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            backup_sha256: object
                .get("backup")
                .and_then(Value::as_object)
                .and_then(|backup| backup.get("sha256"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            package_before: object
                .get("package_before")
                .and_then(Value::as_str)
                .and_then(PackageState::parse),
            package_after: object
                .get("package_after")
                .and_then(Value::as_str)
                .and_then(PackageState::parse),
            reconciled: object
                .get("reconciled")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            timestamp: object.get("timestamp").and_then(Value::as_u64).unwrap_or(0),
        })
    }
}

/// What a journal inspection found.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JournalSnapshot {
    pub state: JournalState,
    pub record: Option<JournalRecord>,
    pub events: usize,
}

/// Append-only, fsynced operation journal (0600).
pub struct Journal {
    path: PathBuf,
}

impl Journal {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Inspect the journal. Any unreadable, oversized or malformed content is
    /// reported as uncertain, never as absent.
    pub fn inspect(&self) -> Result<JournalSnapshot, ApplyError> {
        let metadata = match fs::metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(JournalSnapshot {
                    state: JournalState::Absent,
                    record: None,
                    events: 0,
                });
            }
            Err(_) => {
                return Ok(JournalSnapshot {
                    state: JournalState::Uncertain {
                        package: "unknown".to_owned(),
                    },
                    record: None,
                    events: 0,
                });
            }
        };
        if metadata.len() > MAX_JOURNAL_BYTES {
            return Ok(JournalSnapshot {
                state: JournalState::Uncertain {
                    package: "unknown".to_owned(),
                },
                record: None,
                events: 0,
            });
        }
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(_) => {
                return Ok(JournalSnapshot {
                    state: JournalState::Uncertain {
                        package: "unknown".to_owned(),
                    },
                    record: None,
                    events: 0,
                });
            }
        };
        let value: Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(_) => {
                return Ok(JournalSnapshot {
                    state: JournalState::Uncertain {
                        package: "unknown".to_owned(),
                    },
                    record: None,
                    events: 0,
                });
            }
        };
        let events = value
            .get("events")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let Some(last) = events.last() else {
            return Ok(JournalSnapshot {
                state: JournalState::Uncertain {
                    package: "unknown".to_owned(),
                },
                record: None,
                events: 0,
            });
        };
        let record = JournalRecord::from_json(last);
        let package = record
            .as_ref()
            .map(|record| record.package.clone())
            .unwrap_or_else(|| "unknown".to_owned());
        let state = match last.get("state").and_then(Value::as_str) {
            Some("cleared") => JournalState::Cleared,
            Some("started") => JournalState::Started { package },
            Some("uncertain") => JournalState::Uncertain { package },
            _ => JournalState::Uncertain { package },
        };
        Ok(JournalSnapshot {
            state,
            record,
            events: events.len(),
        })
    }

    fn read_document(&self) -> Result<Value, ApplyError> {
        match fs::read_to_string(&self.path) {
            Ok(text) => {
                let value: Value = serde_json::from_str(&text)
                    .map_err(|error| ApplyError::Journal(error.to_string()))?;
                if value.get("events").and_then(Value::as_array).is_none() {
                    return Err(ApplyError::Journal("journal has no events".to_owned()));
                }
                Ok(value)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(json!({
                "schema": APPLY_JOURNAL_SCHEMA,
                "events": []
            })),
            Err(error) => Err(ApplyError::Journal(error.to_string())),
        }
    }

    fn append(&self, state: &str, record: &JournalRecord) -> Result<(), ApplyError> {
        let mut document = self.read_document()?;
        let events = document
            .get_mut("events")
            .and_then(Value::as_array_mut)
            .ok_or_else(|| ApplyError::Journal("journal has no events".to_owned()))?;
        events.push(record.to_json(state));
        write_atomic(&self.path, document.to_string().as_bytes())
    }

    pub fn append_started(&self, record: &JournalRecord) -> Result<(), ApplyError> {
        self.append("started", record)
    }

    pub fn append_uncertain(
        &self,
        record: &JournalRecord,
        after: Option<PackageState>,
    ) -> Result<(), ApplyError> {
        let mut record = record.clone();
        record.package_after = after;
        record.timestamp = now_secs();
        self.append("uncertain", &record)
    }

    pub fn append_cleared(
        &self,
        record: &JournalRecord,
        after: Option<PackageState>,
        reconciled: bool,
    ) -> Result<(), ApplyError> {
        let mut record = record.clone();
        record.package_after = after;
        record.reconciled = reconciled;
        record.timestamp = now_secs();
        self.append("cleared", &record)
    }

    /// Acknowledge a pending journal after checking the device identity and
    /// the package state.
    pub fn reconcile(
        &self,
        package: &str,
        identity: &PlanIdentity,
        package_state: PackageState,
    ) -> Result<(), ApplyError> {
        let snapshot = self.inspect()?;
        if !matches!(
            snapshot.state,
            JournalState::Started { .. } | JournalState::Uncertain { .. }
        ) {
            return Err(ApplyError::ReconcileMismatch {
                expected: "no pending journal".to_owned(),
                given: package.to_owned(),
            });
        }
        let record = snapshot
            .record
            .ok_or_else(|| ApplyError::ReconcileMismatch {
                expected: "unknown".to_owned(),
                given: package.to_owned(),
            })?;
        if record.package != package {
            return Err(ApplyError::ReconcileMismatch {
                expected: record.package,
                given: package.to_owned(),
            });
        }
        let Some(saved) = &record.identity else {
            return Err(ApplyError::IdentityMismatch);
        };
        if !saved.matches(identity) {
            return Err(ApplyError::IdentityMismatch);
        }
        self.append_cleared(&record, Some(package_state), true)
    }

    /// Archive a large cleared journal before a new run. History is otherwise
    /// kept in place: `cleared` is an appended event, never a truncation.
    pub fn archive_if_large(&self) -> Result<Option<PathBuf>, ApplyError> {
        let snapshot = self.inspect()?;
        if snapshot.state != JournalState::Cleared {
            return Ok(None);
        }
        let metadata = match fs::metadata(&self.path) {
            Ok(metadata) => metadata,
            Err(_) => return Ok(None),
        };
        if metadata.len() < JOURNAL_ARCHIVE_BYTES {
            return Ok(None);
        }
        let archive = self.path.with_extension(format!("history.{}", now_secs()));
        fs::rename(&self.path, &archive).map_err(|error| ApplyError::Journal(error.to_string()))?;
        if let Some(parent) = self.path.parent() {
            let directory = OpenOptions::new()
                .read(true)
                .open(parent)
                .map_err(|error| ApplyError::Journal(error.to_string()))?;
            directory
                .sync_all()
                .map_err(|error| ApplyError::Journal(error.to_string()))?;
        }
        Ok(Some(archive))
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
    fn state(&self) -> Result<DeviceInventoryState, TransportError>;

    /// True for the scripted transport, false for a real transport. The
    /// report must not claim "simulated" after a real device command.
    fn is_simulated(&self) -> bool;
}

/// Scripted, in-memory apply transport.
pub struct SimulatedApplyTransport {
    responses: RefCell<BTreeMap<String, VecDeque<ApplyResponse>>>,
    inventory: RefCell<DeviceInventoryState>,
    keep_active: BTreeSet<String>,
    state_failure_after: RefCell<Option<usize>>,
    calls: RefCell<usize>,
    state_delay: Cell<Duration>,
    response_delays: RefCell<BTreeMap<String, Duration>>,
}

impl SimulatedApplyTransport {
    pub fn new(inventory: DeviceInventoryState) -> Self {
        Self {
            responses: RefCell::new(BTreeMap::new()),
            inventory: RefCell::new(inventory),
            keep_active: BTreeSet::new(),
            state_failure_after: RefCell::new(None),
            calls: RefCell::new(0),
            state_delay: Cell::new(Duration::ZERO),
            response_delays: RefCell::new(BTreeMap::new()),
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

    /// For the post-success read-error test: after N successful reads, the
    /// state read fails.
    pub fn fail_state_after(mut self, calls: usize) -> Self {
        *self.state_failure_after.get_mut() = Some(calls);
        self
    }

    pub fn from_json(value: &Value, inventory: DeviceInventoryState) -> Result<Self, String> {
        let mut transport = Self::new(inventory);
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
        if let Some(delay) = object.get("state_delay_ms") {
            let millis = delay
                .as_u64()
                .ok_or_else(|| "'state_delay_ms' must be an integer".to_owned())?;
            if millis > 60_000 {
                return Err("'state_delay_ms' is capped at 60000".to_owned());
            }
            transport.state_delay.set(Duration::from_millis(millis));
        }
        if let Some(delays) = object.get("delays") {
            let delays = delays
                .as_object()
                .ok_or_else(|| "'delays' must be an object".to_owned())?;
            for (package, delay) in delays {
                let millis = delay
                    .as_u64()
                    .ok_or_else(|| "delay values must be integers".to_owned())?;
                if millis > 60_000 {
                    return Err("delays are capped at 60000".to_owned());
                }
                transport
                    .response_delays
                    .borrow_mut()
                    .insert(package.clone(), Duration::from_millis(millis));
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
    fn is_simulated(&self) -> bool {
        true
    }

    fn apply(&self, operation: &RevalidatedOperation) -> ApplyResponse {
        let package = operation.package().as_str().to_owned();
        if let Some(delay) = self.response_delays.borrow().get(&package).copied()
            && !delay.is_zero()
        {
            std::thread::sleep(delay);
        }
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
            let mut inventory = self.inventory.borrow().clone();
            match operation.action() {
                PlanAction::Uninstall => {
                    inventory.active = inventory.active.without(&package_id);
                    inventory.disabled = inventory.disabled.without(&package_id);
                }
                PlanAction::Disable => {
                    inventory.active = inventory.active.without(&package_id);
                    inventory.disabled = inventory.disabled.with(package_id);
                }
            }
            *self.inventory.borrow_mut() = inventory;
        }
        response
    }

    fn state(&self) -> Result<DeviceInventoryState, TransportError> {
        let delay = self.state_delay.get();
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        let mut calls = self.calls.borrow_mut();
        *calls += 1;
        if let Some(after) = *self.state_failure_after.borrow()
            && *calls > after
        {
            return Err(TransportError::Unavailable);
        }
        Ok(self.inventory.borrow().clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::BackupOutcome;
    use crate::plan::PlanInputs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use uraam_core::inventory::InstalledPackages;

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

    struct GuaranteedCode;

    impl crate::reversibility::ReversibilitySource for GuaranteedCode {
        fn evaluate(&self, _: &PackageId) -> Reversibility {
            Reversibility::Guaranteed
        }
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
            catalogue_sha256: "rev-sha",
            reversibility: &GuaranteedCode,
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

    fn inventory(all: &[&str], active: &[&str], disabled: &[&str]) -> DeviceInventoryState {
        DeviceInventoryState {
            all: installed(all),
            active: installed(active),
            disabled: installed(disabled),
        }
    }

    fn state(inventory: DeviceInventoryState) -> ApplyState {
        ApplyState {
            identity: identity("Phone"),
            inventory,
            catalogue_revision: "rev".to_owned(),
            catalogue_sha256: "rev-sha".to_owned(),
            reversibility: ["com.example.a", "com.example.b"]
                .iter()
                .map(|package| (id(package), Reversibility::Guaranteed))
                .collect(),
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
            backup_path: "backup.json",
            catalogue,
            lock_path: lock,
            journal_path: journal,
            confirmation,
            reconcile: None,
            allow_conditional: false,
        }
    }

    fn normal_setup() -> (
        TempDir,
        ApplyPlanView,
        Backup,
        Catalogue,
        DeviceInventoryState,
    ) {
        let dir = TempDir::new();
        let view = plan_view(&["com.example.a", "com.example.b"]);
        let all = installed(&["com.example.a", "com.example.b", "com.example.inactive"]);
        let saved = backup(&all, &installed(&[]));
        let inventory = inventory(
            &["com.example.a", "com.example.b", "com.example.inactive"],
            &["com.example.a", "com.example.b"],
            &[],
        );
        (dir, view, saved, catalogue(), inventory)
    }

    fn scripted() -> SimulatedApplyTransport {
        let inventory = inventory(
            &["com.example.a", "com.example.b", "com.example.inactive"],
            &["com.example.a", "com.example.b"],
            &[],
        );
        SimulatedApplyTransport::new(inventory)
            .script("com.example.a", vec![ApplyResponse::Success])
            .script("com.example.b", vec![ApplyResponse::Success])
    }

    #[test]
    fn success_appends_cleared_events_and_never_erases_history() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut transport = scripted();
        let report = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
            || Ok(state(inventory.clone())),
            &mut transport,
        )
        .unwrap();
        assert_eq!(
            report
                .entries
                .iter()
                .map(|e| e.state.as_str())
                .collect::<Vec<_>>(),
            ["APPLIED", "APPLIED"]
        );
        assert_eq!(report.journal_final, JournalState::Cleared);
        let journal = Journal::new(journal_path.clone());
        let snapshot = journal.inspect().unwrap();
        assert_eq!(snapshot.state, JournalState::Cleared);
        // started + cleared for each operation, all preserved.
        assert_eq!(snapshot.events, 4);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&journal_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn journal_records_identity_hash_plan_backup_and_before_state() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut transport = scripted();
        apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
            || Ok(state(inventory.clone())),
            &mut transport,
        )
        .unwrap();
        let text = fs::read_to_string(&journal_path).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        let first = &value["events"][0];
        assert_eq!(first["state"], "started");
        assert_eq!(first["package_before"], "ACTIVE");
        assert_eq!(first["identity"]["model"], "Phone");
        // The serial itself is never stored.
        assert!(!text.contains("SERIAL\""));
        assert!(first["identity"]["serial_sha256"].is_string());
        assert!(first["plan_sha256"].is_string());
        assert_eq!(first["backup"]["path"], "backup.json");
        assert!(first["backup"]["sha256"].is_string());
    }

    #[test]
    fn failures_stop_and_leave_an_uncertain_journal() {
        for response in [
            ApplyResponse::Failure {
                status: 1,
                message: "denied".to_owned(),
            },
            ApplyResponse::Timeout,
            ApplyResponse::Disconnected,
            ApplyResponse::Truncated,
        ] {
            let (dir, view, saved, catalogue, inventory) = normal_setup();
            let lock = dir.path().join("apply.lock");
            let journal_path = dir.path().join("journal.json");
            let mut transport = SimulatedApplyTransport::new(inventory.clone())
                .script("com.example.a", vec![response.clone()])
                .script("com.example.b", vec![ApplyResponse::Success]);
            let report = apply(
                request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
                || Ok(state(inventory.clone())),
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
    fn state_mismatch_is_uncertain() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut transport = SimulatedApplyTransport::new(inventory.clone())
            .script("com.example.a", vec![ApplyResponse::Success])
            .keep_active("com.example.a");
        let report = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1"),
            || Ok(state(inventory.clone())),
            &mut transport,
        );
        // APPLY 1 does not match the two-operation plan: cancellation first.
        assert!(report.unwrap().cancelled());
    }

    #[test]
    fn state_mismatch_after_success_is_uncertain_with_a_report() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut transport = SimulatedApplyTransport::new(inventory.clone())
            .script("com.example.a", vec![ApplyResponse::Success])
            .script("com.example.b", vec![ApplyResponse::Success])
            .keep_active("com.example.a");
        let report = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
            || Ok(state(inventory.clone())),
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
    fn post_success_state_read_error_is_reported_not_lost() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut transport = SimulatedApplyTransport::new(inventory.clone())
            .script("com.example.a", vec![ApplyResponse::Success])
            .script("com.example.b", vec![ApplyResponse::Success])
            .fail_state_after(1);
        let report = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
            || Ok(state(inventory.clone())),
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
    fn journal_write_failure_still_produces_a_report() {
        let (_dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = std::env::temp_dir().join(format!("uraam-lock-{}", std::process::id()));
        // /proc is read-only: the journal cannot be written there.
        let journal_path = Path::new("/proc/uraam-apply-test-journal.json");
        let mut transport = scripted();
        let report = apply(
            request(&view, &saved, &catalogue, &lock, journal_path, "APPLY 2"),
            || Ok(state(inventory.clone())),
            &mut transport,
        )
        .unwrap();
        assert_eq!(report.entries[0].state.as_str(), "UNCERTAIN");
        assert!(report.journal_error.is_some());
    }

    #[test]
    fn wrong_confirmation_cancels_without_effect() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        for confirmation in ["", "APPLY", "APPLY 1", "apply 2", "APPLY 2 ", "yes"] {
            let mut transport = scripted();
            let report = apply(
                request(
                    &view,
                    &saved,
                    &catalogue,
                    &lock,
                    &journal_path,
                    confirmation,
                ),
                || Ok(state(inventory.clone())),
                &mut transport,
            )
            .unwrap();
            assert!(report.cancelled(), "{confirmation:?}");
            assert_eq!(
                Journal::new(journal_path.clone()).inspect().unwrap().state,
                JournalState::Absent
            );
        }
    }

    #[test]
    fn a_cancel_after_reconcile_reports_the_cleared_journal() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        Journal::new(journal_path.clone())
            .append_started(&record())
            .unwrap();
        let mut transport = scripted();
        let mut request = request(&view, &saved, &catalogue, &lock, &journal_path, "nope");
        request.reconcile = Some("com.example.a");
        let report = apply(request, || Ok(state(inventory.clone())), &mut transport).unwrap();
        assert!(report.cancelled());
        assert_eq!(report.journal_final(), &JournalState::Cleared);
        let snapshot = Journal::new(journal_path).inspect().unwrap();
        assert_eq!(snapshot.events, 2);
        assert!(snapshot.record.unwrap().reconciled);
    }

    #[test]
    fn journal_is_inspected_before_confirmation() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let journal = Journal::new(journal_path.clone());
        let record = record();
        journal.append_uncertain(&record, None).unwrap();
        let mut transport = scripted();
        let error = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "nope"),
            || Ok(state(inventory.clone())),
            &mut transport,
        )
        .unwrap_err();
        assert!(matches!(error, ApplyError::JournalBlocked { .. }));
    }

    fn record() -> JournalRecord {
        JournalRecord {
            package: "com.example.a".to_owned(),
            action: Some("uninstall".to_owned()),
            index: 1,
            total: 1,
            identity: Some(JournalIdentity::from_plan(&identity("Phone"))),
            catalogue_revision: Some("rev".to_owned()),
            catalogue_sha256: Some("rev-sha".to_owned()),
            plan_sha256: Some("p".to_owned()),
            backup_path: Some("b".to_owned()),
            backup_sha256: Some("h".to_owned()),
            package_before: Some(PackageState::Active),
            package_after: None,
            reconciled: false,
            timestamp: 0,
        }
    }

    #[test]
    fn reconcile_checks_package_identity_and_records_the_state() {
        let dir = TempDir::new();
        let journal_path = dir.path().join("journal.json");
        let journal = Journal::new(journal_path.clone());
        journal.append_started(&record()).unwrap();

        assert!(matches!(
            journal.reconcile(
                "com.example.a",
                &identity("Other"),
                PackageState::UninstalledForUser
            ),
            Err(ApplyError::IdentityMismatch)
        ));
        assert!(matches!(
            journal.reconcile(
                "com.example.b",
                &identity("Phone"),
                PackageState::UninstalledForUser
            ),
            Err(ApplyError::ReconcileMismatch { .. })
        ));
        journal
            .reconcile(
                "com.example.a",
                &identity("Phone"),
                PackageState::UninstalledForUser,
            )
            .unwrap();
        let snapshot = journal.inspect().unwrap();
        assert_eq!(snapshot.state, JournalState::Cleared);
        assert_eq!(snapshot.events, 2);
        assert_eq!(
            snapshot.record.unwrap().package_after,
            Some(PackageState::UninstalledForUser)
        );
    }

    #[test]
    fn interruption_boundaries_are_recovered_from_persisted_states() {
        let dir = TempDir::new();
        let journal_path = dir.path().join("journal.json");
        let journal = Journal::new(journal_path.clone());
        // Before started: absent, nothing to recover.
        assert_eq!(journal.inspect().unwrap().state, JournalState::Absent);
        // After started fsync / during the operation: pending, blocks.
        journal.append_started(&record()).unwrap();
        assert!(matches!(
            journal.inspect().unwrap().state,
            JournalState::Started { .. }
        ));
        // After success, before cleared: still pending with a known before state.
        let snapshot = journal.inspect().unwrap();
        assert_eq!(
            snapshot.record.unwrap().package_before,
            Some(PackageState::Active)
        );
        // After cleared: history kept, no block.
        journal
            .reconcile("com.example.a", &identity("Phone"), PackageState::Absent)
            .unwrap();
        let snapshot = journal.inspect().unwrap();
        assert_eq!(snapshot.state, JournalState::Cleared);
        assert_eq!(snapshot.events, 2);
    }

    #[test]
    fn stale_plan_and_backup_are_refused() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut transport = scripted();
        let mut moved = state(inventory.clone());
        moved.identity.model = "Other".to_owned();
        assert!(matches!(
            apply(
                request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
                || Ok(moved),
                &mut transport
            ),
            Err(ApplyError::PlanStale(_))
        ));

        let mut changed = state(inventory.clone());
        changed.inventory.all = installed(&["com.example.a", "com.example.b"]);
        assert!(matches!(
            apply(
                request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
                || Ok(changed),
                &mut transport
            ),
            Err(ApplyError::BackupStale(_))
        ));
    }

    #[test]
    fn legacy_backup_is_refused() {
        let (dir, view, mut saved, catalogue, inventory) = normal_setup();
        saved.identity = None;
        saved.integrity = IntegrityState::LegacyUnverified;
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut transport = scripted();
        assert_eq!(
            apply(
                request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
                || Ok(state(inventory.clone())),
                &mut transport
            )
            .unwrap_err(),
            ApplyError::BackupLegacy
        );
    }

    #[test]
    fn concurrent_apply_is_excluded() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let held = ApplyLock::acquire(&lock).unwrap();
        let mut transport = scripted();
        assert_eq!(
            apply(
                request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
                || Ok(state(inventory.clone())),
                &mut transport
            )
            .unwrap_err(),
            ApplyError::Locked
        );
        drop(held);
    }

    #[test]
    fn forged_saved_plans_cannot_reach_a_reserved_package() {
        let valid = plan_view(&["com.example.a"]);
        let mut document = json!({
            "identity": valid.snapshot().identity.to_json(),
            "inventory": valid.snapshot().inventory.to_json(),
            "catalogue": {
                "revision": valid.snapshot().catalogue_revision,
                "sha256": valid.snapshot().catalogue_sha256
            },
            "operations": [{"package": "android", "action": "uninstall"}]
        });
        assert!(matches!(
            ApplyPlanView::from_json(&document),
            Err(ApplyError::InvalidPlan(_))
        ));
        document["operations"] = json!([{
            "package": "com.example.a", "action": "uninstall",
            "reversibility": {"status": "guaranteed"}
        }]);
        assert!(ApplyPlanView::from_json(&document).is_ok());
        // A plan without the reversal verdict is refused: fail closed.
        document["operations"] = json!([{"package": "com.example.a", "action": "uninstall"}]);
        assert!(matches!(
            ApplyPlanView::from_json(&document),
            Err(ApplyError::InvalidPlan(_))
        ));
    }

    fn conditional_state(inventory: DeviceInventoryState) -> ApplyState {
        let mut state = state(inventory);
        for package in ["com.example.a", "com.example.b"] {
            state.reversibility.insert(
                id(package),
                Reversibility::Conditional {
                    reason: "WRITABLE_APK".to_owned(),
                },
            );
        }
        state
    }

    fn conditional_view(selected: &[&str]) -> ApplyPlanView {
        let mut view = plan_view(selected);
        let packages: Vec<PackageId> = view
            .operations
            .iter()
            .map(|(package, _)| package.clone())
            .collect();
        for package in packages {
            view.reversibility.insert(
                package,
                Reversibility::Conditional {
                    reason: "WRITABLE_APK".to_owned(),
                },
            );
        }
        view
    }

    #[test]
    fn conditional_reversibility_is_refused_by_default() {
        let (dir, _view, saved, catalogue, inventory) = normal_setup();
        let view = conditional_view(&["com.example.a", "com.example.b"]);
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut transport = scripted();
        let error = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
            || Ok(conditional_state(inventory.clone())),
            &mut transport,
        )
        .unwrap_err();
        assert_eq!(
            error,
            ApplyError::ConditionalNotAllowed {
                packages: vec!["com.example.a".to_owned(), "com.example.b".to_owned()]
            }
        );
        assert!(!journal_path.exists());
    }

    #[test]
    fn conditional_reversibility_needs_the_reinforced_confirmation() {
        let (dir, _view, saved, catalogue, inventory) = normal_setup();
        let view = conditional_view(&["com.example.a", "com.example.b"]);
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut transport = scripted();
        let mut run_request = request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2");
        run_request.allow_conditional = true;
        let report = apply(
            run_request,
            || Ok(conditional_state(inventory.clone())),
            &mut transport,
        )
        .unwrap();
        assert!(report.cancelled());
        assert!(!journal_path.exists());

        let mut transport = scripted();
        let mut run_request = request(
            &view,
            &saved,
            &catalogue,
            &lock,
            &journal_path,
            "APPLY 2 CONDITIONAL",
        );
        run_request.allow_conditional = true;
        let report = apply(
            run_request,
            || Ok(conditional_state(inventory.clone())),
            &mut transport,
        )
        .unwrap();
        assert!(!report.cancelled());
        assert_eq!(report.to_json()["summary"]["applied"], 2);
        assert_eq!(*report.journal_final(), JournalState::Cleared);
    }

    #[test]
    fn guaranteed_keeps_the_ordinary_confirmation() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut transport = scripted();
        let mut run_request = request(
            &view,
            &saved,
            &catalogue,
            &lock,
            &journal_path,
            "APPLY 2 CONDITIONAL",
        );
        run_request.allow_conditional = true;
        let report = apply(run_request, || Ok(state(inventory)), &mut transport).unwrap();
        assert!(report.cancelled());
    }

    #[test]
    fn the_conditional_flag_never_accepts_an_unavailable_verdict() {
        let (dir, _view, saved, catalogue, inventory) = normal_setup();
        let view = conditional_view(&["com.example.a", "com.example.b"]);
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut fresh = state(inventory.clone());
        fresh.reversibility.insert(
            id("com.example.a"),
            Reversibility::Unavailable {
                reason: "APK_MISSING".to_owned(),
            },
        );
        let mut transport = scripted();
        let mut run_request = request(
            &view,
            &saved,
            &catalogue,
            &lock,
            &journal_path,
            "APPLY 2 CONDITIONAL",
        );
        run_request.allow_conditional = true;
        assert!(matches!(
            apply(run_request, || Ok(fresh), &mut transport),
            Err(ApplyError::ReversibilityLost { .. })
        ));
        assert!(!journal_path.exists());
    }

    #[test]
    fn an_unavailable_or_changed_reversibility_is_refused() {
        let (dir, mut view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");

        // The device says the code may not survive the uninstall.
        let mut changed = state(inventory.clone());
        changed.reversibility.insert(
            id("com.example.a"),
            Reversibility::Conditional {
                reason: "WRITABLE_APK".to_owned(),
            },
        );
        let mut transport = scripted();
        assert!(matches!(
            apply(
                request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
                || Ok(changed),
                &mut transport
            ),
            Err(ApplyError::ReversibilityLost { .. })
        ));
        assert!(!journal_path.exists());

        // The plan itself carries an unavailable verdict.
        view.reversibility.insert(
            id("com.example.a"),
            Reversibility::Unavailable {
                reason: "APK_MISSING".to_owned(),
            },
        );
        let mut transport = scripted();
        assert!(matches!(
            apply(
                request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
                || Ok(state(inventory.clone())),
                &mut transport
            ),
            Err(ApplyError::ReversibilityLost { .. })
        ));
        assert!(!journal_path.exists());
    }

    #[test]
    fn a_forged_protected_operation_is_refused_at_revalidation() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        // Plan snapshot is fresh; the forged operation is what is refused.
        let all = installed(&["com.example.a"]);
        let mut view = plan_view(&["com.example.a"]);
        view.operations = vec![(id("com.android.systemui"), PlanAction::Uninstall)];
        let saved = backup(&all, &installed(&[]));
        let catalogue = catalogue();
        let inventory = inventory(&["com.example.a"], &["com.example.a"], &[]);
        let mut transport = SimulatedApplyTransport::new(inventory.clone());
        let error = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 1"),
            || Ok(state(inventory.clone())),
            &mut transport,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ApplyError::OperationNoLongerSelectable { .. }
        ));
    }

    struct RealLike(SimulatedApplyTransport);

    impl ApplyTransport for RealLike {
        fn apply(&self, operation: &RevalidatedOperation) -> ApplyResponse {
            self.0.apply(operation)
        }

        fn state(&self) -> Result<DeviceInventoryState, TransportError> {
            self.0.state()
        }

        fn is_simulated(&self) -> bool {
            false
        }
    }

    #[test]
    fn a_real_transport_is_not_reported_as_simulated() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");
        let mut transport = RealLike(scripted());
        let report = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
            || Ok(state(inventory.clone())),
            &mut transport,
        )
        .unwrap();
        let value = report.to_json();
        assert_eq!(value["simulated"], false);
        assert_eq!(value["device_mutation"]["status"], "confirmed");

        let mut transport = RealLike(scripted());
        let report = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "nope"),
            || Ok(state(inventory)),
            &mut transport,
        )
        .unwrap();
        let value = report.to_json();
        assert_eq!(value["simulated"], false);
        assert_eq!(value["device_mutation"]["status"], "none");
    }

    #[test]
    fn flags_are_correct_for_success_cancel_partial_and_uncertain() {
        let (dir, view, saved, catalogue, inventory) = normal_setup();
        let lock = dir.path().join("apply.lock");
        let journal_path = dir.path().join("journal.json");

        // Simulated success: never a device mutation.
        let mut transport = scripted();
        let value = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
            || Ok(state(inventory.clone())),
            &mut transport,
        )
        .unwrap()
        .to_json();
        assert_eq!(value["simulated"], true);
        assert_eq!(value["device_mutation"]["status"], "none");

        // Real partial apply (a applied, b timed out): the device was mutated.
        let partial_journal = dir.path().join("journal-partial.json");
        let mut transport = RealLike(
            SimulatedApplyTransport::new(inventory.clone())
                .script("com.example.a", vec![ApplyResponse::Success])
                .script("com.example.b", vec![ApplyResponse::Timeout]),
        );
        let value = apply(
            request(
                &view,
                &saved,
                &catalogue,
                &lock,
                &partial_journal,
                "APPLY 2",
            ),
            || Ok(state(inventory.clone())),
            &mut transport,
        )
        .unwrap()
        .to_json();
        assert_eq!(value["summary"]["applied"], 1);
        assert_eq!(value["summary"]["uncertain"], 1);
        assert_eq!(value["simulated"], false);
        // One mutation is confirmed, one is only potential: both are named.
        assert_eq!(value["device_mutation"]["status"], "potential");
        assert_eq!(
            value["device_mutation"]["confirmed"],
            json!(["com.example.a"])
        );
        assert_eq!(
            value["device_mutation"]["potential"],
            json!(["com.example.b"])
        );

        // Real uncertain on the very first operation: the mutation may have
        // happened, so it is never reported as a certain absence.
        let uncertain_journal = dir.path().join("journal-uncertain.json");
        let mut transport = RealLike(
            SimulatedApplyTransport::new(inventory.clone())
                .script("com.example.a", vec![ApplyResponse::Timeout])
                .script("com.example.b", vec![ApplyResponse::Success]),
        );
        let value = apply(
            request(
                &view,
                &saved,
                &catalogue,
                &lock,
                &uncertain_journal,
                "APPLY 2",
            ),
            || Ok(state(inventory.clone())),
            &mut transport,
        )
        .unwrap()
        .to_json();
        assert_eq!(value["entries"][0]["state"], "UNCERTAIN");
        assert_eq!(value["simulated"], false);
        // Never a certain absence of mutation.
        assert_eq!(value["device_mutation"]["status"], "potential");
        assert_eq!(
            value["device_mutation"]["potential"],
            json!(["com.example.a"])
        );

        // Simulated uncertain: still no real device mutation.
        let mut transport = SimulatedApplyTransport::new(inventory.clone())
            .script("com.example.a", vec![ApplyResponse::Timeout]);
        let value = apply(
            request(&view, &saved, &catalogue, &lock, &journal_path, "APPLY 2"),
            || Ok(state(inventory)),
            &mut transport,
        )
        .unwrap()
        .to_json();
        assert_eq!(value["simulated"], true);
        assert_eq!(value["device_mutation"]["status"], "none");
    }

    #[test]
    fn revalidated_argv_matches_the_engine() {
        let operation = RevalidatedOperation {
            package: ProfileAddressableId::try_from(id("com.example.a")).unwrap(),
            action: PlanAction::Uninstall,
        };
        assert_eq!(
            operation.shell_argv(),
            ["pm", "uninstall", "-k", "--user", "0", "com.example.a"]
        );
        let operation = RevalidatedOperation {
            package: ProfileAddressableId::try_from(id("com.example.a")).unwrap(),
            action: PlanAction::Disable,
        };
        assert_eq!(
            operation.shell_argv(),
            ["pm", "disable-user", "--user", "0", "com.example.a"]
        );
    }
}
