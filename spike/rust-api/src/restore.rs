//! Restore planning (dry-run) and simulated restore execution.
//!
//! A restore plan classifies every package named by a backup against the
//! current session, the catalogue and URAAM protection. Only a package that
//! is present-but-inactive, unprotected and with a safe catalogue label can
//! become a [`RestoreOperation`]; its private field is the
//! [`ProfileAddressableId`] proof.
//!
//! The executable path is [`execute_guarded`]: shared mutation lock, durable
//! journal, explicit confirmation and a typed [`RestoreTransport`]. The
//! simulated transport is driven by a script; the real one is
//! `AdbRestoreTransport` and runs only `pm install-existing --user 0`.
//!
//! **Limit, observed on a real device:** `install-existing` restores a package
//! only while its APK code survives the uninstall. A per-user uninstall of the
//! last user deletes a data app's code, while the package record stays in
//! `pm list packages -u`; the restore then fails. The plan therefore carries a
//! code-availability verdict (`APK_MISSING`) and the executor revalidates it
//! under the lock. Backing up user APKs is a separate, tracked question; it is
//! never the same thing as backing up app data.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

use serde_json::{Value, json};

use uraam_core::catalogue::Catalogue;
use uraam_core::inventory::InstalledPackages;
use uraam_core::package::{PackageGrammar, PackageId, ProfileAddressableId};
use uraam_core::protection::Protection;
use uraam_core::risk::RiskLevel;

use crate::apply::{
    ApplyError, ApplyLock, ApplyResponse, Journal, JournalIdentity, JournalRecord, JournalState,
};
use crate::backup::{Backup, BackupState};
use crate::mutation::MutationSummary;
use crate::plan::{InventorySnapshot, PlanIdentity, StaleReason};
use crate::reversibility::{Reversibility, ReversibilitySource};
use crate::sha256::sha256_hex;
use crate::state::{DeviceInventoryState, PackageState};
use crate::transport::TransportError;

pub const RESTORE_PLAN_SCHEMA: &str = "uraam-restore-plan-1";
pub const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;

/// Classification of one backup entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestoreVerdict {
    Restorable,
    ApkMissing,
    AlreadyPresent,
    AbsentFromDevice,
    Protected,
    Unsafe,
    Unknown,
    AbsentFromCatalogue,
    SingleSegment,
}

impl RestoreVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            RestoreVerdict::Restorable => "RESTORABLE",
            RestoreVerdict::ApkMissing => "APK_MISSING",
            RestoreVerdict::AlreadyPresent => "ALREADY_PRESENT",
            RestoreVerdict::AbsentFromDevice => "ABSENT_FROM_DEVICE",
            RestoreVerdict::Protected => "PROTECTED",
            RestoreVerdict::Unsafe => "UNSAFE",
            RestoreVerdict::Unknown => "UNKNOWN",
            RestoreVerdict::AbsentFromCatalogue => "ABSENT_FROM_CATALOGUE",
            RestoreVerdict::SingleSegment => "SINGLE_SEGMENT",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestoreEntry {
    pub package: PackageId,
    pub verdict: RestoreVerdict,
    pub risk: Option<RiskLevel>,
    /// Code availability: the only proof that `install-existing` can work.
    pub code: Reversibility,
}

/// A package that may be restored. Private fields; built only in
/// [`RestorePlan::build`] after every check.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RestoreOperation {
    package: ProfileAddressableId,
}

impl RestoreOperation {
    pub fn package(&self) -> &PackageId {
        self.package.package()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RestoreSummary {
    pub entries: usize,
    pub restorable: usize,
    pub apk_missing: usize,
    pub already_present: usize,
    pub absent_from_device: usize,
    pub protected: usize,
    pub unsafe_blocked: usize,
    pub unknown_blocked: usize,
    pub absent_from_catalogue: usize,
    pub single_segment: usize,
}

/// The checks that are not device inventory: APK code availability and the
/// legacy opt-in.
#[derive(Clone)]
pub struct RestoreCheck<'a> {
    pub code: &'a dyn ReversibilitySource,
    pub allow_legacy: bool,
}

#[derive(Clone, Debug)]
pub struct RestorePlan {
    entries: Vec<RestoreEntry>,
    operations: Vec<RestoreOperation>,
    summary: RestoreSummary,
    state: BackupState,
    integrity: crate::backup::IntegrityState,
}

impl RestorePlan {
    /// Compute the dry-run restoration plan.
    ///
    /// A stale or legacy backup is refused unless `allow_legacy` is set (and
    /// legacy backups can never be proven fresh).
    ///
    /// Policy, deliberately conservative: a package is refused when it is a
    /// single segment (not an app), protected (system identity), labelled
    /// Unsafe (re-enabling a package Android flags as harmful), unknown or
    /// absent from the catalogue (safety cannot be proven), already present
    /// (nothing to do) or absent from the device (`install-existing` cannot
    /// help). Only present-but-inactive packages with a safe known label are
    /// restorable. Restoring is not the same risk as uninstalling, but there
    /// is no better pinned label today; a differentiated policy needs Rom's
    /// decision and no relaxation is made unilaterally.
    pub fn build(
        backup: &Backup,
        identity: &PlanIdentity,
        all: &InstalledPackages,
        active: &InstalledPackages,
        catalogue: &Catalogue,
        protection: Protection,
        check: &RestoreCheck<'_>,
    ) -> Result<Self, RestorePlanError> {
        let inventory = InventorySnapshot::from_installed(all);
        let state = backup.check(identity, &inventory, catalogue.revision());
        match &state {
            BackupState::Stale(reasons) => {
                return Err(RestorePlanError::Stale(reasons.clone()));
            }
            BackupState::LegacyUnverified if !check.allow_legacy => {
                return Err(RestorePlanError::LegacyUnverified);
            }
            _ => {}
        }

        let mut entries = Vec::new();
        let mut operations = Vec::new();
        let mut summary = RestoreSummary::default();
        // The Bash loader sorts and deduplicates; do the same even when a
        // caller built the Backup value directly.
        let packages: BTreeSet<&PackageId> = backup.apps.iter().collect();
        for package in packages {
            let mut risk = None;
            // Only a package that would otherwise be restorable triggers a
            // device read, and the verdict is kept for the report.
            let mut code_verdict = Reversibility::Unavailable {
                reason: "NOT_APPLICABLE".to_owned(),
            };
            let verdict = if !package.as_str().contains('.') {
                RestoreVerdict::SingleSegment
            } else if protection.is_protected(package.as_str()) {
                RestoreVerdict::Protected
            } else if let Some(metadata) = catalogue.metadata(package.as_str()) {
                risk = Some(metadata.removal);
                match metadata.removal {
                    // Security verdicts are named even when the package is
                    // currently active: presence never hides a risky label.
                    RiskLevel::Unsafe => RestoreVerdict::Unsafe,
                    RiskLevel::Unknown => RestoreVerdict::Unknown,
                    _ if active.contains(package) => RestoreVerdict::AlreadyPresent,
                    _ if all.contains(package) => {
                        code_verdict = check.code.evaluate(package);
                        // Presence in the inventory is not proof: the APK
                        // must exist on the device.
                        match code_verdict {
                            Reversibility::Unavailable { .. } => RestoreVerdict::ApkMissing,
                            _ => RestoreVerdict::Restorable,
                        }
                    }
                    _ => RestoreVerdict::AbsentFromDevice,
                }
            } else if active.contains(package) {
                RestoreVerdict::AlreadyPresent
            } else if !all.contains(package) {
                RestoreVerdict::AbsentFromDevice
            } else {
                RestoreVerdict::AbsentFromCatalogue
            };
            match verdict {
                RestoreVerdict::Restorable => {
                    let addressable =
                        ProfileAddressableId::try_from(package).expect("profile-grammar package");
                    operations.push(RestoreOperation {
                        package: addressable,
                    });
                    summary.restorable += 1;
                }
                RestoreVerdict::ApkMissing => summary.apk_missing += 1,
                RestoreVerdict::AlreadyPresent => summary.already_present += 1,
                RestoreVerdict::AbsentFromDevice => summary.absent_from_device += 1,
                RestoreVerdict::Protected => summary.protected += 1,
                RestoreVerdict::Unsafe => summary.unsafe_blocked += 1,
                RestoreVerdict::Unknown => summary.unknown_blocked += 1,
                RestoreVerdict::AbsentFromCatalogue => summary.absent_from_catalogue += 1,
                RestoreVerdict::SingleSegment => summary.single_segment += 1,
            }
            summary.entries += 1;
            entries.push(RestoreEntry {
                package: package.clone(),
                verdict,
                risk,
                code: std::mem::replace(
                    &mut code_verdict,
                    Reversibility::Unavailable {
                        reason: "NOT_APPLICABLE".to_owned(),
                    },
                ),
            });
        }
        Ok(Self {
            entries,
            operations,
            summary,
            state,
            integrity: backup.integrity,
        })
    }

    pub fn entries(&self) -> &[RestoreEntry] {
        &self.entries
    }

    pub fn operations(&self) -> &[RestoreOperation] {
        &self.operations
    }

    pub fn summary(&self) -> RestoreSummary {
        self.summary
    }

    pub fn state(&self) -> &BackupState {
        &self.state
    }

    pub fn to_json(&self) -> Value {
        json!({
            "status": "ok",
            "schema": RESTORE_PLAN_SCHEMA,
            "read_only": true,
            "dry_run": true,
            "backup_integrity": match self.integrity {
                crate::backup::IntegrityState::Verified => "verified",
                crate::backup::IntegrityState::LegacyUnverified => "legacy_unverified",
            },
            "revalidation": self.state.to_json(),
            "entries": self.entries.iter().map(|entry| json!({
                "package": entry.package.as_str(),
                "verdict": entry.verdict.as_str(),
                "risk": entry.risk.map(RiskLevel::label),
                "code": entry.code.to_json(),
            })).collect::<Vec<_>>(),
            "operations": self.operations.iter().map(|operation| json!({
                "package": operation.package.as_str(),
                "action": "restore_existing"
            })).collect::<Vec<_>>(),
            "summary": {
                "entries": self.summary.entries,
                "restorable": self.summary.restorable,
                "apk_missing": self.summary.apk_missing,
                "already_present": self.summary.already_present,
                "absent_from_device": self.summary.absent_from_device,
                "protected": self.summary.protected,
                "unsafe_blocked": self.summary.unsafe_blocked,
                "unknown_blocked": self.summary.unknown_blocked,
                "absent_from_catalogue": self.summary.absent_from_catalogue,
                "single_segment": self.summary.single_segment,
            }
        })
    }
}

#[derive(Debug)]
pub enum RestorePlanError {
    Stale(Vec<StaleReason>),
    LegacyUnverified,
    Script(String),
}

impl std::fmt::Display for RestorePlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RestorePlanError::Stale(reasons) => write!(
                f,
                "backup is stale: {}",
                reasons
                    .iter()
                    .map(|reason| reason.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            RestorePlanError::LegacyUnverified => f.write_str(
                "backup has no identity or integrity metadata; pass --allow-legacy to plan from it",
            ),
            RestorePlanError::Script(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for RestorePlanError {}

// ---------------------------------------------------------------------------
// Simulated restore
// ---------------------------------------------------------------------------

/// One scripted answer to a simulated `pm install-existing`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RestoreResponse {
    Success,
    Failure { status: i32, message: String },
    Timeout,
    Truncated,
}

/// Scripted responses, the simulated device inventory and an optional
/// identity change.
#[derive(Clone, Debug, Default)]
pub struct RestoreScript {
    responses: BTreeMap<String, VecDeque<RestoreResponse>>,
    identity_change_after: Option<usize>,
    inventory: DeviceInventoryState,
}

impl RestoreScript {
    pub fn from_json(value: &Value) -> Result<Self, RestorePlanError> {
        let object = value.as_object().ok_or_else(|| {
            RestorePlanError::Script("restore script must be an object".to_owned())
        })?;
        let mut responses = BTreeMap::new();
        match object.get("responses") {
            None | Some(Value::Null) => {}
            Some(Value::Object(map)) => {
                for (package, script) in map {
                    PackageId::parse(package, PackageGrammar::Profile).map_err(|_| {
                        RestorePlanError::Script(format!(
                            "restore script names an invalid package: {package:?}"
                        ))
                    })?;
                    let items = script.as_array().ok_or_else(|| {
                        RestorePlanError::Script(
                            "each scripted response must be an array".to_owned(),
                        )
                    })?;
                    let mut queue = VecDeque::new();
                    for item in items {
                        queue.push_back(parse_response(item)?);
                    }
                    responses.insert(package.clone(), queue);
                }
            }
            Some(_) => {
                return Err(RestorePlanError::Script(
                    "'responses' must be an object".to_owned(),
                ));
            }
        }
        let identity_change_after = match object.get("identity_change_after") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_u64().ok_or_else(|| {
                RestorePlanError::Script("'identity_change_after' must be an integer".to_owned())
            })? as usize),
        };
        let inventory = match object.get("initial") {
            Some(initial) => DeviceInventoryState {
                all: parse_packages(initial.get("all"), "initial.all")?,
                active: parse_packages(initial.get("active"), "initial.active")?,
                disabled: parse_packages(initial.get("disabled"), "initial.disabled")?,
            },
            None => {
                let active = parse_packages(object.get("initial_active"), "initial_active")?;
                DeviceInventoryState {
                    all: active.clone(),
                    active,
                    disabled: InstalledPackages::default(),
                }
            }
        };
        Ok(Self {
            responses,
            identity_change_after,
            inventory,
        })
    }

    /// The simulated device state, as the script sees it.
    pub fn state(&self) -> &DeviceInventoryState {
        &self.inventory
    }

    fn record_success(&mut self, package: &PackageId) {
        self.inventory.active = self.inventory.active.clone().with(package.clone());
        self.inventory.disabled = self.inventory.disabled.clone().without(package);
    }

    fn next(&mut self, package: &str) -> RestoreResponse {
        match self.responses.get_mut(package) {
            Some(queue) if queue.len() > 1 => queue.pop_front().expect("checked"),
            Some(queue) => queue.front().cloned().unwrap_or(RestoreResponse::Failure {
                status: 127,
                message: "no scripted response".to_owned(),
            }),
            None => RestoreResponse::Failure {
                status: 127,
                message: "no scripted response".to_owned(),
            },
        }
    }
}

fn parse_packages(
    value: Option<&Value>,
    field: &str,
) -> Result<InstalledPackages, RestorePlanError> {
    let Some(value) = value else {
        return Ok(InstalledPackages::default());
    };
    let list = value
        .as_array()
        .ok_or_else(|| RestorePlanError::Script(format!("'{field}' must be an array")))?;
    let mut packages = Vec::new();
    for item in list {
        let name = item.as_str().ok_or_else(|| {
            RestorePlanError::Script(format!("'{field}' entries must be strings"))
        })?;
        packages.push(
            PackageId::parse(name, PackageGrammar::Inventory).map_err(|_| {
                RestorePlanError::Script(format!("invalid package in {field}: {name:?}"))
            })?,
        );
    }
    Ok(InstalledPackages::from_packages(packages))
}

fn parse_response(value: &Value) -> Result<RestoreResponse, RestorePlanError> {
    let object = value
        .as_object()
        .ok_or_else(|| RestorePlanError::Script("each response must be an object".to_owned()))?;
    match object.get("result").and_then(Value::as_str) {
        Some("success") => Ok(RestoreResponse::Success),
        Some("timeout") => Ok(RestoreResponse::Timeout),
        Some("truncated") => Ok(RestoreResponse::Truncated),
        Some("failure") => {
            let status = object
                .get("status")
                .and_then(Value::as_i64)
                .ok_or_else(|| {
                    RestorePlanError::Script("failure needs an integer status".to_owned())
                })?;
            if !(-255..=255).contains(&status) {
                return Err(RestorePlanError::Script(
                    "failure status is out of range".to_owned(),
                ));
            }
            let message = object
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            Ok(RestoreResponse::Failure {
                status: status as i32,
                message,
            })
        }
        _ => Err(RestorePlanError::Script(
            "result must be success, failure, timeout or truncated".to_owned(),
        )),
    }
}

/// Outcome of one simulated package.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PackageRestoreState {
    Restored,
    Failed { status: i32, message: String },
    Skipped { reason: String },
    Uncertain { reason: String },
}

impl PackageRestoreState {
    pub fn as_str(&self) -> &'static str {
        match self {
            PackageRestoreState::Restored => "RESTORED",
            PackageRestoreState::Failed { .. } => "FAILED",
            PackageRestoreState::Skipped { .. } => "SKIPPED",
            PackageRestoreState::Uncertain { .. } => "UNCERTAIN",
        }
    }
}

#[derive(Clone, Debug)]
pub struct RestoreReport {
    entries: Vec<(PackageId, PackageRestoreState)>,
    stopped: Option<String>,
}

impl RestoreReport {
    pub fn to_json(&self) -> Value {
        json!({
            "status": "ok",
            "schema": "uraam-restore-report-1",
            "simulated": true,
            "read_only": true,
            "stopped": self.stopped,
            "entries": self.entries.iter().map(|(package, state)| match state {
                PackageRestoreState::Restored => json!({"package": package.as_str(), "state": "RESTORED"}),
                PackageRestoreState::Failed { status, message } => json!({"package": package.as_str(), "state": "FAILED", "status": status, "message": message}),
                PackageRestoreState::Skipped { reason } => json!({"package": package.as_str(), "state": "SKIPPED", "reason": reason}),
                PackageRestoreState::Uncertain { reason } => json!({"package": package.as_str(), "state": "UNCERTAIN", "reason": reason}),
            }).collect::<Vec<_>>(),
            "counts": {
                "restored": self.entries.iter().filter(|(_, state)| matches!(state, PackageRestoreState::Restored)).count(),
                "failed": self.entries.iter().filter(|(_, state)| matches!(state, PackageRestoreState::Failed { .. })).count(),
                "skipped": self.entries.iter().filter(|(_, state)| matches!(state, PackageRestoreState::Skipped { .. })).count(),
                "uncertain": self.entries.iter().filter(|(_, state)| matches!(state, PackageRestoreState::Uncertain { .. })).count(),
            }
        })
    }
}

/// Run the plan against scripted responses. No process, no device, no retry.
pub fn execute_simulated(plan: &RestorePlan, script: &mut RestoreScript) -> RestoreReport {
    let mut entries = Vec::new();
    let mut stopped = None;
    for (index, operation) in plan.operations.iter().enumerate() {
        if script
            .identity_change_after
            .is_some_and(|after| index >= after)
        {
            entries.push((
                operation.package().clone(),
                PackageRestoreState::Skipped {
                    reason: "IDENTITY_CHANGED".to_owned(),
                },
            ));
            stopped = Some("IDENTITY_CHANGED".to_owned());
            continue;
        }
        if stopped.is_some() {
            entries.push((
                operation.package().clone(),
                PackageRestoreState::Skipped {
                    reason: stopped.clone().unwrap_or_default(),
                },
            ));
            continue;
        }
        match script.next(operation.package().as_str()) {
            RestoreResponse::Success => {
                entries.push((operation.package().clone(), PackageRestoreState::Restored))
            }
            RestoreResponse::Failure { status, message } => entries.push((
                operation.package().clone(),
                PackageRestoreState::Failed { status, message },
            )),
            RestoreResponse::Timeout => {
                entries.push((
                    operation.package().clone(),
                    PackageRestoreState::Failed {
                        status: 124,
                        message: "timed out".to_owned(),
                    },
                ));
                stopped = Some("TIMEOUT".to_owned());
            }
            RestoreResponse::Truncated => {
                entries.push((
                    operation.package().clone(),
                    PackageRestoreState::Uncertain {
                        reason: "TRUNCATED_OUTPUT".to_owned(),
                    },
                ));
                stopped = Some("TRUNCATED_OUTPUT".to_owned());
            }
        }
    }
    RestoreReport { entries, stopped }
}

// ---------------------------------------------------------------------------
// Guarded restore: shared lock, journal, confirmation and revalidation
// ---------------------------------------------------------------------------

/// A restore operation that survived revalidation under the lock.
///
/// Private field, no public constructor: [`execute_guarded`] creates it.
///
/// ```compile_fail
/// use uraam_api::restore::RevalidatedRestoreOperation;
/// let _ = RevalidatedRestoreOperation { package: unreachable!() };
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RevalidatedRestoreOperation {
    package: ProfileAddressableId,
}

impl RevalidatedRestoreOperation {
    pub fn package(&self) -> &PackageId {
        self.package.package()
    }

    /// The engine's exact argv for this operation.
    pub fn shell_argv(&self) -> Vec<String> {
        let mut argv: Vec<String> = ["pm", "install-existing", "--user", "0"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        argv.push(self.package.as_str().to_owned());
        argv
    }
}

/// The only transport allowed to answer a restore. There is no implementation
/// for Shizuku or root.
pub trait RestoreTransport {
    fn restore(&mut self, operation: &RevalidatedRestoreOperation) -> ApplyResponse;
    fn state(&self) -> Result<DeviceInventoryState, TransportError>;
    fn is_simulated(&self) -> bool;
}

/// The scripted restore transport. It answers restores only: it has no
/// `ApplyTransport` implementation, and the apply simulator has no
/// `RestoreTransport` one.
impl RestoreTransport for RestoreScript {
    fn restore(&mut self, operation: &RevalidatedRestoreOperation) -> ApplyResponse {
        match self.next(operation.package().as_str()) {
            RestoreResponse::Success => {
                self.record_success(operation.package());
                ApplyResponse::Success
            }
            RestoreResponse::Failure { status, message } => {
                ApplyResponse::Failure { status, message }
            }
            RestoreResponse::Timeout => ApplyResponse::Timeout,
            RestoreResponse::Truncated => ApplyResponse::Truncated,
        }
    }

    fn state(&self) -> Result<DeviceInventoryState, TransportError> {
        Ok(self.inventory.clone())
    }

    fn is_simulated(&self) -> bool {
        true
    }
}

/// Fresh device state read under the lock.
pub struct RestoreState {
    pub identity: PlanIdentity,
    pub inventory: DeviceInventoryState,
}

/// What a guarded restore needs besides the plan and the transport.
pub struct RestoreRunRequest<'a> {
    pub plan: &'a RestorePlan,
    /// The same lock file as the apply engine: apply and restore exclude each
    /// other.
    pub lock_path: &'a Path,
    /// The same journal as the apply engine.
    pub journal_path: &'a Path,
    pub identity: &'a PlanIdentity,
    pub catalogue_revision: &'a str,
    pub catalogue_sha256: &'a str,
    pub backup_path: &'a str,
    pub backup_sha256: Option<&'a str>,
    /// APK code availability, evaluated again under the lock.
    pub code: &'a dyn ReversibilitySource,
    /// Acknowledge a pending journal for exactly this package.
    pub reconcile: Option<&'a str>,
    /// The exact `RESTORE N` confirmation.
    pub confirmation: &'a str,
}

/// Report of a guarded restore.
#[derive(Clone, Debug)]
pub struct GuardedRestoreReport {
    simulated: bool,
    cancelled: bool,
    reconciled: bool,
    entries: Vec<(PackageId, PackageRestoreState)>,
    stopped: Option<String>,
    journal_final: JournalState,
}

impl GuardedRestoreReport {
    fn cancelled_report(simulated: bool, journal_final: JournalState) -> Self {
        Self {
            simulated,
            cancelled: true,
            reconciled: false,
            entries: Vec::new(),
            stopped: None,
            journal_final,
        }
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled
    }

    pub fn reconciled(&self) -> bool {
        self.reconciled
    }

    pub fn entries(&self) -> &[(PackageId, PackageRestoreState)] {
        &self.entries
    }

    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    pub fn journal_final(&self) -> &JournalState {
        &self.journal_final
    }

    /// Name every package by what is known about its device mutation. The
    /// transport is simulated, so nothing here claims a device mutation; the
    /// helper stays ready for the real one.
    pub fn mutation_summary(&self) -> MutationSummary {
        let mut summary = MutationSummary::default();
        if self.simulated {
            return summary;
        }
        for (package, state) in &self.entries {
            let package = package.as_str().to_owned();
            match state {
                PackageRestoreState::Restored => summary.confirmed.push(package),
                PackageRestoreState::Uncertain { reason } => match reason.as_str() {
                    "JOURNAL_WRITE_FAILED" => {}
                    "STATE_READ_FAILED" | "JOURNAL_CLEAR_FAILED" => summary.uncertain.push(package),
                    _ => summary.potential.push(package),
                },
                PackageRestoreState::Failed { .. } => summary.potential.push(package),
                PackageRestoreState::Skipped { .. } => {}
            }
        }
        summary
    }

    pub fn to_json(&self) -> Value {
        let entries: Vec<Value> = self
            .entries
            .iter()
            .map(|(package, state)| match state {
                PackageRestoreState::Restored => {
                    json!({"package": package.as_str(), "state": "RESTORED"})
                }
                PackageRestoreState::Failed { status, message } => json!({
                    "package": package.as_str(), "state": "FAILED",
                    "status": status, "message": message
                }),
                PackageRestoreState::Skipped { reason } => json!({
                    "package": package.as_str(), "state": "SKIPPED", "reason": reason
                }),
                PackageRestoreState::Uncertain { reason } => json!({
                    "package": package.as_str(), "state": "UNCERTAIN", "reason": reason
                }),
            })
            .collect();
        json!({
            "status": "ok",
            "schema": "uraam-restore-report-1",
            "simulated": self.simulated,
            "device_mutation": self.mutation_summary().to_json(),
            "cancelled": self.cancelled,
            "reconciled": self.reconciled,
            "journal_final": self.journal_final.label(),
            "stopped": self.stopped,
            "entries": entries,
            "counts": {
                "restored": self.entries.iter().filter(|(_, state)| matches!(state, PackageRestoreState::Restored)).count(),
                "failed": self.entries.iter().filter(|(_, state)| matches!(state, PackageRestoreState::Failed { .. })).count(),
                "skipped": self.entries.iter().filter(|(_, state)| matches!(state, PackageRestoreState::Skipped { .. })).count(),
                "uncertain": self.entries.iter().filter(|(_, state)| matches!(state, PackageRestoreState::Uncertain { .. })).count(),
            }
        })
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Run a restore under the shared mutation lock.
///
/// Chain: exclusive lock (the apply one) → pending journal inspected → an
/// explicit reconcile (package, device identity, observed state) or a refusal
/// → fresh identity and inventory read under the lock and compared with the
/// plan → every operation revalidated → exact `RESTORE N` confirmation → per
/// operation: fsynced `started` journal, typed transport call, exact `ACTIVE`
/// verification, `cleared` or `uncertain` and stop. No retry. History is
/// appended, never truncated.
pub fn execute_guarded<T, F>(
    request: RestoreRunRequest<'_>,
    refresh: F,
    transport: &mut T,
) -> Result<GuardedRestoreReport, ApplyError>
where
    T: RestoreTransport,
    F: FnOnce() -> Result<RestoreState, ApplyError>,
{
    let _lock = ApplyLock::acquire(request.lock_path)?;
    let journal = Journal::new(request.journal_path.to_path_buf());
    let snapshot = journal.inspect()?;
    let mut reconciled = false;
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
                        PackageId::parse(given, PackageGrammar::Inventory).map_err(|_| {
                            ApplyError::ReconcileMismatch {
                                expected: record.package.clone(),
                                given: given.to_owned(),
                            }
                        })?;
                    let observed = transport
                        .state()
                        .map(|state| state.package_state(&package))
                        .unwrap_or(PackageState::Absent);
                    journal.reconcile(given, request.identity, observed)?;
                    reconciled = true;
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

    // Acknowledging a pending journal is its own step: this invocation records
    // the observed state and does not start a new mutation in the same run.
    if reconciled {
        let journal_final =
            journal
                .inspect()
                .map(|snapshot| snapshot.state)
                .unwrap_or(JournalState::Uncertain {
                    package: "unknown".to_owned(),
                });
        return Ok(GuardedRestoreReport {
            simulated: transport.is_simulated(),
            cancelled: false,
            reconciled: true,
            entries: Vec::new(),
            stopped: None,
            journal_final,
        });
    }

    let state = refresh()?;
    if state.identity != *request.identity {
        return Err(ApplyError::IdentityMismatch);
    }
    for operation in request.plan.operations() {
        let package = operation.package();
        if !state.inventory.all.contains(package) || state.inventory.active.contains(package) {
            return Err(ApplyError::OperationNoLongerSelectable {
                package: package.as_str().to_owned(),
            });
        }
        // The APK code is what `install-existing` reinstalls: a change since
        // planning is refused here, under the lock, before any journal write.
        if request.code.evaluate(package).is_unavailable() {
            return Err(ApplyError::ReversibilityLost {
                package: package.as_str().to_owned(),
            });
        }
    }
    let total = request.plan.operations().len();
    if request.confirmation != format!("RESTORE {total}") {
        let journal_final =
            journal
                .inspect()
                .map(|snapshot| snapshot.state)
                .unwrap_or(JournalState::Uncertain {
                    package: "unknown".to_owned(),
                });
        return Ok(GuardedRestoreReport::cancelled_report(
            transport.is_simulated(),
            journal_final,
        ));
    }

    let plan_sha256 = sha256_hex(request.plan.to_json().to_string().as_bytes());
    let mut entries = Vec::new();
    let mut stopped: Option<String> = None;

    for (index, operation) in request.plan.operations().iter().enumerate() {
        let package = operation.package().clone();
        if let Some(reason) = &stopped {
            entries.push((
                package,
                PackageRestoreState::Skipped {
                    reason: reason.clone(),
                },
            ));
            continue;
        }
        let before = match transport.state() {
            Ok(state) => state.package_state(&package),
            Err(_) => {
                entries.push((
                    package,
                    PackageRestoreState::Uncertain {
                        reason: "STATE_READ_FAILED".to_owned(),
                    },
                ));
                stopped = Some("STATE_READ_FAILED".to_owned());
                continue;
            }
        };
        // Revalidate this operation against the state just read: only a
        // present-but-inactive package can be restored.
        if !matches!(
            before,
            PackageState::UninstalledForUser | PackageState::Disabled
        ) {
            entries.push((
                package,
                PackageRestoreState::Skipped {
                    reason: format!("STATE_CHANGED: {before:?}"),
                },
            ));
            stopped = Some("STATE_CHANGED".to_owned());
            continue;
        }
        // Immediately before the mutation, under the lock: the code may have
        // disappeared since the pre-batch check.
        if request.code.evaluate(&package).is_unavailable() {
            entries.push((
                package,
                PackageRestoreState::Skipped {
                    reason: "APK_MISSING".to_owned(),
                },
            ));
            stopped = Some("APK_MISSING".to_owned());
            continue;
        }
        let revalidated = RevalidatedRestoreOperation {
            package: operation.package.clone(),
        };
        let record = JournalRecord {
            package: package.as_str().to_owned(),
            action: Some("restore_existing".to_owned()),
            index: index + 1,
            total,
            identity: Some(JournalIdentity::from_plan(request.identity)),
            catalogue_revision: Some(request.catalogue_revision.to_owned()),
            catalogue_sha256: Some(request.catalogue_sha256.to_owned()),
            plan_sha256: Some(plan_sha256.clone()),
            backup_path: Some(request.backup_path.to_owned()),
            backup_sha256: request.backup_sha256.map(str::to_owned),
            package_before: Some(before),
            package_after: None,
            reconciled: false,
            timestamp: now_secs(),
        };
        if let Err(error) = journal.append_started(&record) {
            entries.push((
                package,
                PackageRestoreState::Uncertain {
                    reason: format!("JOURNAL_WRITE_FAILED: {error}"),
                },
            ));
            stopped = Some("JOURNAL_WRITE_FAILED".to_owned());
            continue;
        }
        match transport.restore(&revalidated) {
            ApplyResponse::Success => match transport.state() {
                Err(_) => {
                    let _ = journal.append_uncertain(&record, None);
                    entries.push((
                        package,
                        PackageRestoreState::Uncertain {
                            reason: "STATE_READ_FAILED".to_owned(),
                        },
                    ));
                    stopped = Some("STATE_READ_FAILED".to_owned());
                }
                Ok(after_state) => {
                    let after = after_state.package_state(&package);
                    if after != PackageState::Active {
                        let _ = journal.append_uncertain(&record, Some(after));
                        entries.push((
                            package,
                            PackageRestoreState::Uncertain {
                                reason: "STATE_MISMATCH".to_owned(),
                            },
                        ));
                        stopped = Some("STATE_MISMATCH".to_owned());
                    } else {
                        match journal.append_cleared(&record, Some(after), false) {
                            Ok(()) => entries.push((package, PackageRestoreState::Restored)),
                            Err(error) => {
                                entries.push((
                                    package,
                                    PackageRestoreState::Uncertain {
                                        reason: format!("JOURNAL_CLEAR_FAILED: {error}"),
                                    },
                                ));
                                stopped = Some("JOURNAL_CLEAR_FAILED".to_owned());
                            }
                        }
                    }
                }
            },
            ApplyResponse::Failure { status, message } => {
                let _ = journal.append_uncertain(&record, None);
                entries.push((package, PackageRestoreState::Failed { status, message }));
                stopped = Some("FAILED".to_owned());
            }
            ApplyResponse::Timeout => {
                let _ = journal.append_uncertain(&record, None);
                entries.push((
                    package,
                    PackageRestoreState::Uncertain {
                        reason: "TIMEOUT".to_owned(),
                    },
                ));
                stopped = Some("TIMEOUT".to_owned());
            }
            ApplyResponse::Disconnected => {
                let _ = journal.append_uncertain(&record, None);
                entries.push((
                    package,
                    PackageRestoreState::Uncertain {
                        reason: "DISCONNECTED".to_owned(),
                    },
                ));
                stopped = Some("DISCONNECTED".to_owned());
            }
            ApplyResponse::Truncated => {
                let _ = journal.append_uncertain(&record, None);
                entries.push((
                    package,
                    PackageRestoreState::Uncertain {
                        reason: "TRUNCATED_OUTPUT".to_owned(),
                    },
                ));
                stopped = Some("TRUNCATED_OUTPUT".to_owned());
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
    Ok(GuardedRestoreReport {
        simulated: transport.is_simulated(),
        cancelled: false,
        reconciled: false,
        entries,
        stopped,
        journal_final,
    })
}

/// Convenience for tools that want a set of packages from a backup.
pub fn package_set(backup: &Backup) -> BTreeSet<&PackageId> {
    backup.apps.iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::{Backup, IntegrityState};
    use crate::plan::PlanIdentity;
    use serde_json::json;

    fn id(value: &str) -> PackageId {
        PackageId::parse_profile(value).unwrap()
    }

    /// Code availability for tests that are not about the APK check.
    struct Guaranteed;

    impl ReversibilitySource for Guaranteed {
        fn evaluate(&self, _: &PackageId) -> Reversibility {
            Reversibility::Guaranteed
        }
    }

    fn identity() -> PlanIdentity {
        PlanIdentity {
            backend: "ADB".to_owned(),
            serial: Some("SERIAL".to_owned()),
            model: "Phone".to_owned(),
            oem: "samsung".to_owned(),
            rom_name: "One UI".to_owned(),
            rom_version: "8".to_owned(),
        }
    }

    fn installed(values: &[&str]) -> InstalledPackages {
        InstalledPackages::from_packages(values.iter().map(|value| id(value)))
    }

    fn inventory(values: &[&str]) -> InventorySnapshot {
        InventorySnapshot::from_installed(&installed(values))
    }

    fn catalogue() -> Catalogue {
        Catalogue::from_json(
            &json!({
                "com.example.ok": {"removal": "Recommended"},
                "com.example.ok2": {"removal": "Recommended"},
                "com.example.unsafe": {"removal": "Unsafe"},
                "com.example.weird": {"removal": "Bogus"}
            }),
            "rev",
        )
        .unwrap()
    }

    fn backup(apps: &[&str]) -> Backup {
        Backup {
            document: json!({}),
            apps: apps.iter().map(|value| id(value)).collect(),
            integrity: IntegrityState::Verified,
            identity: Some(identity()),
            inventory: Some(inventory(&[
                "com.example.ok",
                "com.example.unsafe",
                "com.example.weird",
                "com.android.systemui",
                "com.example.present",
            ])),
            catalogue_revision: Some("rev".to_owned()),
            created_at: None,
            device: None,
        }
    }

    fn plan(apps: &[&str]) -> RestorePlan {
        RestorePlan::build(
            &backup(apps),
            &identity(),
            &installed(&[
                "com.example.ok",
                "com.example.unsafe",
                "com.example.weird",
                "com.android.systemui",
                "com.example.present",
            ]),
            &installed(&["com.example.present"]),
            &catalogue(),
            Protection::URAAM,
            &RestoreCheck {
                code: &Guaranteed,
                allow_legacy: false,
            },
        )
        .unwrap()
    }

    #[test]
    fn verdicts_are_named_and_only_restorable_entries_become_operations() {
        let plan = plan(&[
            "com.example.ok",
            "com.example.unsafe",
            "com.example.weird",
            "com.android.systemui",
            "com.example.absent",
            "com.example.present",
        ]);
        let verdicts: Vec<(&str, &str)> = plan
            .entries()
            .iter()
            .map(|entry| (entry.package.as_str(), entry.verdict.as_str()))
            .collect();
        assert_eq!(
            verdicts,
            vec![
                ("com.android.systemui", "PROTECTED"),
                ("com.example.absent", "ABSENT_FROM_DEVICE"),
                ("com.example.ok", "RESTORABLE"),
                ("com.example.present", "ALREADY_PRESENT"),
                ("com.example.unsafe", "UNSAFE"),
                ("com.example.weird", "UNKNOWN"),
            ]
        );
        assert_eq!(plan.operations().len(), 1);
        assert_eq!(plan.operations()[0].package().as_str(), "com.example.ok");
        assert_eq!(plan.summary().restorable, 1);
        assert_eq!(plan.summary().protected, 1);
    }

    #[test]
    fn apk_missing_is_a_distinct_restore_verdict() {
        let mut saved = backup(&["com.example.ok"]);
        saved.inventory = Some(inventory(&["com.example.ok"]));
        let all = installed(&["com.example.ok"]);
        let plan = RestorePlan::build(
            &saved,
            &identity(),
            &all,
            &installed(&[]),
            &catalogue(),
            Protection::URAAM,
            &RestoreCheck {
                code: &MissingApk,
                allow_legacy: false,
            },
        )
        .unwrap();
        let entry = &plan.entries()[0];
        assert_eq!(entry.verdict, RestoreVerdict::ApkMissing);
        assert_eq!(entry.verdict.as_str(), "APK_MISSING");
        assert_eq!(entry.code.to_json()["reason"], "APK_MISSING");
        assert!(plan.operations().is_empty());
        assert_eq!(plan.summary().apk_missing, 1);
        assert_eq!(plan.summary().restorable, 0);
        assert_eq!(plan.to_json()["summary"]["apk_missing"], 1);
    }

    #[test]
    fn read_only_and_writable_code_are_both_restorable_but_named() {
        let mut saved = backup(&["com.example.ok"]);
        saved.inventory = Some(inventory(&["com.example.ok"]));
        let all = installed(&["com.example.ok"]);
        for (source, expected) in [
            (&Guaranteed as &dyn ReversibilitySource, "guaranteed"),
            (&WritableApk, "conditional"),
        ] {
            let plan = RestorePlan::build(
                &saved,
                &identity(),
                &all,
                &installed(&[]),
                &catalogue(),
                Protection::URAAM,
                &RestoreCheck {
                    code: source,
                    allow_legacy: false,
                },
            )
            .unwrap();
            assert_eq!(plan.entries()[0].verdict, RestoreVerdict::Restorable);
            assert_eq!(plan.entries()[0].code.status(), expected);
            assert_eq!(plan.operations().len(), 1);
        }
    }

    struct MissingApk;

    impl ReversibilitySource for MissingApk {
        fn evaluate(&self, _: &PackageId) -> Reversibility {
            Reversibility::Unavailable {
                reason: "APK_MISSING".to_owned(),
            }
        }
    }

    struct WritableApk;

    /// Guaranteed for the pre-batch check, unavailable immediately before the
    /// mutation: simulates the APK disappearing between the two reads.
    struct FlakyCode(std::cell::Cell<usize>);

    impl ReversibilitySource for FlakyCode {
        fn evaluate(&self, _: &PackageId) -> Reversibility {
            let call = self.0.get();
            self.0.set(call + 1);
            if call == 0 {
                Reversibility::Guaranteed
            } else {
                Reversibility::Unavailable {
                    reason: "APK_MISSING".to_owned(),
                }
            }
        }
    }

    fn execute_with_code(
        plan: &RestorePlan,
        lock: &std::path::Path,
        journal: &std::path::Path,
        identity: &PlanIdentity,
        script: &mut RestoreScript,
        code: &dyn ReversibilitySource,
    ) -> Result<GuardedRestoreReport, ApplyError> {
        let inventory = script.state().clone();
        let observed = identity.clone();
        execute_guarded(
            RestoreRunRequest {
                plan,
                lock_path: lock,
                journal_path: journal,
                identity,
                catalogue_revision: "rev",
                catalogue_sha256: "rev-sha",
                backup_path: "backup.json",
                backup_sha256: None,
                code,
                reconcile: None,
                confirmation: "RESTORE 1",
            },
            || {
                Ok(RestoreState {
                    identity: observed.clone(),
                    inventory: inventory.clone(),
                })
            },
            script,
        )
    }

    #[test]
    fn a_code_change_after_planning_is_refused_under_the_lock() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal = dir.path().join("journal.json");
        let plan = plan(&["com.example.ok"]);
        let current = identity();

        // APK gone before the batch: refused with no journal and no mutation.
        let mut script = guarded_script("com.example.ok", json!({"result": "success"}), &[]);
        let error = execute_with_code(&plan, &lock, &journal, &current, &mut script, &MissingApk)
            .unwrap_err();
        assert!(matches!(error, ApplyError::ReversibilityLost { .. }));
        assert!(!journal.exists());
        assert_eq!(
            script.state().package_state(&id("com.example.ok")),
            PackageState::UninstalledForUser
        );

        // APK gone between the pre-batch read and the mutation: skipped, no
        // started event, no command.
        let mut script = guarded_script("com.example.ok", json!({"result": "success"}), &[]);
        let report = execute_with_code(
            &plan,
            &lock,
            &journal,
            &current,
            &mut script,
            &FlakyCode(std::cell::Cell::new(0)),
        )
        .unwrap();
        assert_eq!(report.stopped(), Some("APK_MISSING"));
        assert!(!journal.exists());
        assert_eq!(
            script.state().package_state(&id("com.example.ok")),
            PackageState::UninstalledForUser
        );
    }

    impl ReversibilitySource for WritableApk {
        fn evaluate(&self, _: &PackageId) -> Reversibility {
            Reversibility::Conditional {
                reason: "WRITABLE_APK".to_owned(),
            }
        }
    }

    #[test]
    fn stale_backup_is_refused() {
        let mut other = identity();
        other.model = "Other".to_owned();
        let result = RestorePlan::build(
            &backup(&["com.example.ok"]),
            &other,
            &installed(&["com.example.ok"]),
            &installed(&[]),
            &catalogue(),
            Protection::URAAM,
            &RestoreCheck {
                code: &Guaranteed,
                allow_legacy: false,
            },
        );
        assert!(matches!(result, Err(RestorePlanError::Stale(_))));
    }

    #[test]
    fn legacy_backup_is_refused_without_opt_in() {
        let mut legacy = backup(&["com.example.ok"]);
        legacy.identity = None;
        legacy.integrity = IntegrityState::LegacyUnverified;
        let all = installed(&["com.example.ok"]);
        let active = installed(&[]);
        assert!(matches!(
            RestorePlan::build(
                &legacy,
                &identity(),
                &all,
                &active,
                &catalogue(),
                Protection::URAAM,
                &RestoreCheck {
                    code: &Guaranteed,
                    allow_legacy: false,
                }
            ),
            Err(RestorePlanError::LegacyUnverified)
        ));
        assert!(
            RestorePlan::build(
                &legacy,
                &identity(),
                &all,
                &active,
                &catalogue(),
                Protection::URAAM,
                &RestoreCheck {
                    code: &Guaranteed,
                    allow_legacy: true,
                }
            )
            .is_ok()
        );
    }

    #[test]
    fn simulated_execution_reports_each_package_and_stops_on_timeout() {
        // Build a backup with two restorable packages.
        let mut backup = backup(&["com.example.ok", "com.example.ok2"]);
        backup.inventory = Some(inventory(&["com.example.ok", "com.example.ok2"]));
        let plan = RestorePlan::build(
            &backup,
            &identity(),
            &installed(&["com.example.ok", "com.example.ok2"]),
            &installed(&[]),
            &catalogue(),
            Protection::URAAM,
            &RestoreCheck {
                code: &Guaranteed,
                allow_legacy: false,
            },
        )
        .unwrap();
        let mut script = RestoreScript::from_json(&json!({
            "responses": {
                "com.example.ok": [{"result": "success"}],
                "com.example.ok2": [{"result": "timeout"}]
            }
        }))
        .unwrap();
        let report = execute_simulated(&plan, &mut script);
        let value = report.to_json();
        // Sorted: com.example.ok (success) then com.example.ok2 (timeout).
        assert_eq!(value["entries"][0]["state"], "RESTORED");
        assert_eq!(value["entries"][1]["state"], "FAILED");
        assert_eq!(value["stopped"], "TIMEOUT");
    }

    #[test]
    fn identity_change_mid_sequence_skips_the_rest() {
        let mut backup = backup(&["com.example.ok", "com.example.ok2"]);
        backup.inventory = Some(inventory(&["com.example.ok", "com.example.ok2"]));
        let plan = RestorePlan::build(
            &backup,
            &identity(),
            &installed(&["com.example.ok", "com.example.ok2"]),
            &installed(&[]),
            &catalogue(),
            Protection::URAAM,
            &RestoreCheck {
                code: &Guaranteed,
                allow_legacy: false,
            },
        )
        .unwrap();
        let mut script = RestoreScript::from_json(&json!({
            "identity_change_after": 1,
            "responses": {}
        }))
        .unwrap();
        let report = execute_simulated(&plan, &mut script);
        let value = report.to_json();
        assert_eq!(value["entries"][0]["state"], "FAILED");
        assert_eq!(value["entries"][1]["state"], "SKIPPED");
        assert_eq!(value["stopped"], "IDENTITY_CHANGED");
    }

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new() -> Self {
            static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "uraam-restore-test-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn guarded_script(package: &str, response: Value, active: &[&str]) -> RestoreScript {
        RestoreScript::from_json(&json!({
            "initial": {
                "all": ["com.example.ok", "com.example.ok2"],
                "active": active,
                "disabled": []
            },
            "responses": {package: [response]}
        }))
        .unwrap()
    }

    fn run_guarded(
        plan: &RestorePlan,
        lock: &std::path::Path,
        journal: &std::path::Path,
        identity: &PlanIdentity,
        reconcile: Option<&str>,
        confirmation: &str,
        script: &mut RestoreScript,
    ) -> Result<GuardedRestoreReport, ApplyError> {
        let inventory = script.state().clone();
        let observed = identity.clone();
        execute_guarded(
            RestoreRunRequest {
                plan,
                lock_path: lock,
                journal_path: journal,
                identity,
                catalogue_revision: "rev",
                catalogue_sha256: "rev-sha",
                backup_path: "backup.json",
                backup_sha256: None,
                code: &Guaranteed,
                reconcile,
                confirmation,
            },
            || {
                Ok(RestoreState {
                    identity: observed.clone(),
                    inventory: inventory.clone(),
                })
            },
            script,
        )
    }

    #[test]
    fn guarded_execution_attempts_the_same_sequence_as_simulation() {
        let mut saved = backup(&["com.example.ok", "com.example.ok2"]);
        saved.inventory = Some(inventory(&["com.example.ok", "com.example.ok2"]));
        let plan = RestorePlan::build(
            &saved,
            &identity(),
            &installed(&["com.example.ok", "com.example.ok2"]),
            &installed(&[]),
            &catalogue(),
            Protection::URAAM,
            &RestoreCheck {
                code: &Guaranteed,
                allow_legacy: false,
            },
        )
        .unwrap();
        let document = json!({
            "initial": {
                "all": ["com.example.ok", "com.example.ok2"],
                "active": [],
                "disabled": []
            },
            "responses": {
                "com.example.ok": [{"result": "success"}],
                "com.example.ok2": [{"result": "timeout"}]
            }
        });
        let mut plain = RestoreScript::from_json(&document).unwrap();
        let plain_report = execute_simulated(&plan, &mut plain);
        let plain_sequence: Vec<String> = plain_report
            .entries
            .iter()
            .map(|(package, _)| package.as_str().to_owned())
            .collect();

        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal = dir.path().join("journal.json");
        let current = identity();
        let mut guarded = RestoreScript::from_json(&document).unwrap();
        let guarded_report = run_guarded(
            &plan,
            &lock,
            &journal,
            &current,
            None,
            "RESTORE 2",
            &mut guarded,
        )
        .unwrap();
        let guarded_sequence: Vec<String> = guarded_report
            .entries()
            .iter()
            .map(|(package, _)| package.as_str().to_owned())
            .collect();
        assert_eq!(plain_sequence, guarded_sequence);
        assert_eq!(guarded_report.stopped(), Some("TIMEOUT"));
    }

    #[test]
    fn guarded_restore_uses_the_shared_apply_lock() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal = dir.path().join("journal.json");
        let held = ApplyLock::acquire(&lock).unwrap();
        let plan = plan(&["com.example.ok"]);
        let mut script = guarded_script("com.example.ok", json!({"result": "success"}), &[]);
        let error = run_guarded(
            &plan,
            &lock,
            &journal,
            &identity(),
            None,
            "RESTORE 1",
            &mut script,
        )
        .unwrap_err();
        assert_eq!(error, ApplyError::Locked);
        drop(held);
        assert!(!journal.exists());
    }

    #[test]
    fn wrong_confirmation_cancels_without_restoring() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal = dir.path().join("journal.json");
        let plan = plan(&["com.example.ok"]);
        let mut script = guarded_script("com.example.ok", json!({"result": "success"}), &[]);
        for confirmation in ["", "RESTORE", "RESTORE 2", "restore 1", "RESTORE 1 "] {
            let report = run_guarded(
                &plan,
                &lock,
                &journal,
                &identity(),
                None,
                confirmation,
                &mut script,
            )
            .unwrap();
            assert!(report.cancelled(), "{confirmation:?}");
            assert_eq!(
                script.state().package_state(&id("com.example.ok")),
                PackageState::UninstalledForUser
            );
            assert!(!journal.exists());
        }
    }

    #[test]
    fn guarded_restore_blocks_and_reconciles_with_identity_and_state() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal = dir.path().join("journal.json");
        let plan = plan(&["com.example.ok"]);
        let current = identity();

        // A timeout leaves an uncertain journal.
        let mut script = guarded_script("com.example.ok", json!({"result": "timeout"}), &[]);
        let report = run_guarded(
            &plan,
            &lock,
            &journal,
            &current,
            None,
            "RESTORE 1",
            &mut script,
        )
        .unwrap();
        assert_eq!(
            *report.journal_final(),
            JournalState::Uncertain {
                package: "com.example.ok".to_owned()
            }
        );

        // A new run without reconciliation is refused.
        let mut script = guarded_script("com.example.ok", json!({"result": "success"}), &[]);
        assert!(matches!(
            run_guarded(
                &plan,
                &lock,
                &journal,
                &current,
                None,
                "RESTORE 1",
                &mut script
            ),
            Err(ApplyError::JournalBlocked { .. })
        ));
        // Wrong package.
        assert!(matches!(
            run_guarded(
                &plan,
                &lock,
                &journal,
                &current,
                Some("com.example.ok2"),
                "RESTORE 1",
                &mut script
            ),
            Err(ApplyError::ReconcileMismatch { .. })
        ));
        // Foreign identity.
        let mut other = identity();
        other.model = "Other".to_owned();
        assert_eq!(
            run_guarded(
                &plan,
                &lock,
                &journal,
                &other,
                Some("com.example.ok"),
                "RESTORE 1",
                &mut script
            )
            .unwrap_err(),
            ApplyError::IdentityMismatch
        );

        // The exact package reconciles with the observed state, in a step that
        // does not mutate, and keeps the history.
        let report = run_guarded(
            &plan,
            &lock,
            &journal,
            &current,
            Some("com.example.ok"),
            "RESTORE 1",
            &mut script,
        )
        .unwrap();
        assert!(report.reconciled());
        assert_eq!(*report.journal_final(), JournalState::Cleared);
        let snapshot = Journal::new(journal.clone()).inspect().unwrap();
        assert_eq!(snapshot.events, 3);
        assert!(snapshot.record.unwrap().reconciled);

        // The reconciled journal no longer blocks a restore.
        let mut script = guarded_script("com.example.ok", json!({"result": "success"}), &[]);
        let report = run_guarded(
            &plan,
            &lock,
            &journal,
            &current,
            None,
            "RESTORE 1",
            &mut script,
        )
        .unwrap();
        assert_eq!(report.to_json()["counts"]["restored"], 1);
        assert_eq!(*report.journal_final(), JournalState::Cleared);
        assert_eq!(Journal::new(journal).inspect().unwrap().events, 5);
    }

    #[test]
    fn guarded_restore_verifies_uninstalled_to_active() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal = dir.path().join("journal.json");
        let plan = plan(&["com.example.ok"]);
        let mut script = guarded_script("com.example.ok", json!({"result": "success"}), &[]);
        let package = id("com.example.ok");
        assert_eq!(
            script.state().package_state(&package),
            PackageState::UninstalledForUser
        );
        let report = run_guarded(
            &plan,
            &lock,
            &journal,
            &identity(),
            None,
            "RESTORE 1",
            &mut script,
        )
        .unwrap();
        assert_eq!(script.state().package_state(&package), PackageState::Active);
        assert_eq!(report.stopped(), None);
        // The transport is simulated: no device mutation is ever claimed.
        assert_eq!(report.mutation_summary().status(), "none");
        let events = {
            let snapshot = Journal::new(journal).inspect().unwrap();
            assert_eq!(snapshot.state, JournalState::Cleared);
            assert_eq!(snapshot.events, 2);
            snapshot.record.unwrap()
        };
        assert_eq!(
            events.package_before,
            Some(PackageState::UninstalledForUser)
        );
        assert_eq!(events.package_after, Some(PackageState::Active));
        assert_eq!(events.action.as_deref(), Some("restore_existing"));
    }

    #[test]
    fn guarded_restore_failure_injections_leave_an_uncertain_journal() {
        for response in [
            json!({"result": "timeout"}),
            json!({"result": "truncated"}),
            json!({"result": "failure", "status": 1, "message": "boom"}),
        ] {
            let dir = TempDir::new();
            let lock = dir.path().join("apply.lock");
            let journal = dir.path().join("journal.json");
            let plan = plan(&["com.example.ok"]);
            let current = identity();
            let mut script = guarded_script("com.example.ok", response.clone(), &[]);
            let report = run_guarded(
                &plan,
                &lock,
                &journal,
                &current,
                None,
                "RESTORE 1",
                &mut script,
            )
            .unwrap();
            assert!(
                matches!(report.journal_final(), JournalState::Uncertain { .. }),
                "{response}: {:?}",
                report.journal_final()
            );
            // Simulated: no device mutation claimed, and the journal still
            // says the outcome is not certain.
            assert_eq!(report.mutation_summary().status(), "none", "{response}");
            let mut next = guarded_script("com.example.ok", json!({"result": "success"}), &[]);
            assert!(
                matches!(
                    run_guarded(
                        &plan,
                        &lock,
                        &journal,
                        &current,
                        None,
                        "RESTORE 1",
                        &mut next
                    ),
                    Err(ApplyError::JournalBlocked { .. })
                ),
                "{response} did not block the next run"
            );
        }
    }

    /// A scripted transport that presents itself as real, to test the
    /// three-state mutation summary without a device.
    struct RealRestore(RestoreScript);

    impl RestoreTransport for RealRestore {
        fn restore(&mut self, operation: &RevalidatedRestoreOperation) -> ApplyResponse {
            self.0.restore(operation)
        }

        fn state(&self) -> Result<DeviceInventoryState, TransportError> {
            RestoreTransport::state(&self.0)
        }

        fn is_simulated(&self) -> bool {
            false
        }
    }

    #[test]
    fn mutation_summary_names_confirmed_and_potential_on_a_real_restore() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal = dir.path().join("journal.json");
        let identity = identity();
        let inventory = DeviceInventoryState {
            all: installed(&["com.example.ok", "com.example.ok2"]),
            active: InstalledPackages::default(),
            disabled: InstalledPackages::default(),
        };
        let refresh_inventory = inventory.clone();
        let refresh_identity = identity.clone();
        let refresh = move || {
            Ok(RestoreState {
                identity: refresh_identity.clone(),
                inventory: refresh_inventory.clone(),
            })
        };
        let mut plan = plan(&["com.example.ok", "com.example.ok2"]);
        plan.operations.clear();
        for package in ["com.example.ok", "com.example.ok2"] {
            let addressable = ProfileAddressableId::try_from(id(package)).unwrap();
            plan.operations.push(RestoreOperation {
                package: addressable,
            });
        }
        let mut transport = RealRestore(
            RestoreScript::from_json(&json!({
                "initial": {
                    "all": ["com.example.ok", "com.example.ok2"],
                    "active": [],
                    "disabled": []
                },
                "responses": {
                    "com.example.ok": [{"result": "success"}],
                    "com.example.ok2": [{"result": "timeout"}]
                }
            }))
            .unwrap(),
        );
        let report = execute_guarded(
            RestoreRunRequest {
                plan: &plan,
                lock_path: &lock,
                journal_path: &journal,
                identity: &identity,
                catalogue_revision: "rev",
                catalogue_sha256: "rev-sha",
                backup_path: "backup.json",
                backup_sha256: None,
                code: &Guaranteed,
                reconcile: None,
                confirmation: "RESTORE 2",
            },
            refresh,
            &mut transport,
        )
        .unwrap();
        let summary = report.mutation_summary();
        assert_eq!(summary.status(), "potential");
        assert_eq!(summary.confirmed, vec!["com.example.ok".to_owned()]);
        assert_eq!(summary.potential, vec!["com.example.ok2".to_owned()]);
        assert!(summary.uncertain.is_empty());
    }

    #[test]
    fn guarded_restore_refuses_an_already_active_package() {
        let dir = TempDir::new();
        let lock = dir.path().join("apply.lock");
        let journal = dir.path().join("journal.json");
        let plan = plan(&["com.example.ok"]);
        let mut script = guarded_script(
            "com.example.ok",
            json!({"result": "success"}),
            &["com.example.ok"],
        );
        let error = run_guarded(
            &plan,
            &lock,
            &journal,
            &identity(),
            None,
            "RESTORE 1",
            &mut script,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            ApplyError::OperationNoLongerSelectable { .. }
        ));
        assert!(!journal.exists());
    }

    #[test]
    fn malformed_scripts_are_refused() {
        for value in [
            json!([]),
            json!({"responses": []}),
            json!({"responses": {"bad": []}}),
            json!({"responses": {"com.example.a": {}}}),
            json!({"responses": {"com.example.a": [{"result": "magic"}]}}),
            json!({"responses": {"com.example.a": [{"result": "failure"}]}}),
            json!({"responses": {"com.example.a": [{"result": "failure", "status": 999}]}}),
            json!({"identity_change_after": "soon"}),
        ] {
            assert!(RestoreScript::from_json(&value).is_err(), "{value}");
        }
    }
}
