//! Restore planning (dry-run) and simulated restore execution.
//!
//! A restore plan classifies every package named by a backup against the
//! current session, the catalogue and URAAM protection. Only a package that
//! is present-but-inactive, unprotected and with a safe catalogue label can
//! become a [`RestoreOperation`]; its private field is the
//! [`ProfileAddressableId`] proof.
//!
//! The simulated executor is driven by a script of responses. It never calls a
//! device, `pm`, or a process: the "install" is data consumed from the script.
//! Real restoration would require a mutating command that this step
//! deliberately does not add.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{Value, json};

use uraam_core::catalogue::Catalogue;
use uraam_core::inventory::InstalledPackages;
use uraam_core::package::{PackageGrammar, PackageId, ProfileAddressableId};
use uraam_core::protection::Protection;
use uraam_core::risk::RiskLevel;

use crate::backup::{Backup, BackupState};
use crate::plan::{InventorySnapshot, PlanIdentity, StaleReason};

pub const RESTORE_PLAN_SCHEMA: &str = "uraam-restore-plan-1";
pub const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;

/// Classification of one backup entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RestoreVerdict {
    Restorable,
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
    pub already_present: usize,
    pub absent_from_device: usize,
    pub protected: usize,
    pub unsafe_blocked: usize,
    pub unknown_blocked: usize,
    pub absent_from_catalogue: usize,
    pub single_segment: usize,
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
        allow_legacy: bool,
    ) -> Result<Self, RestorePlanError> {
        let inventory = InventorySnapshot::from_installed(all);
        let state = backup.check(identity, &inventory, catalogue.revision());
        match &state {
            BackupState::Stale(reasons) => {
                return Err(RestorePlanError::Stale(reasons.clone()));
            }
            BackupState::LegacyUnverified if !allow_legacy => {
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
                    _ if all.contains(package) => RestoreVerdict::Restorable,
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
            })).collect::<Vec<_>>(),
            "operations": self.operations.iter().map(|operation| json!({
                "package": operation.package.as_str(),
                "action": "restore_existing"
            })).collect::<Vec<_>>(),
            "summary": {
                "entries": self.summary.entries,
                "restorable": self.summary.restorable,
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

/// Scripted responses and an optional identity change.
#[derive(Clone, Debug, Default)]
pub struct RestoreScript {
    responses: BTreeMap<String, VecDeque<RestoreResponse>>,
    identity_change_after: Option<usize>,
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
        Ok(Self {
            responses,
            identity_change_after,
        })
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
            false,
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
            false,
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
                false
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
                true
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
            false,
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
            false,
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
