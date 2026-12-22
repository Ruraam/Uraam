//! Dry-run operation plans.
//!
//! A plan is the ordered result of the same decisions the Bash preview makes:
//! every profile package is classified as selectable, or refused with a named
//! reason, in the engine's group order (selectable, Unsafe, unknown,
//! protected, absent). A manual selection turns some selectable entries into
//! [`PlannedOperation`]s.
//!
//! Fail-closed by types: [`PlannedOperation`] can only be built from a
//! [`SelectablePackage`] (which already carries a [`SafeRisk`] and a
//! [`ProfileAddressableId`]). A refused entry is a different enum variant and
//! has no operation field, so Unsafe, unknown, protected or single-segment
//! packages cannot enter the operation list.
//!
//! A plan also carries the identity and the exact inventory it was computed
//! from, so presenting it against another device or inventory is detectable
//! ([`Plan::check`]) instead of silently reusable.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::reversibility::{Reversibility, ReversibilitySource};

use uraam_core::catalogue::Catalogue;
use uraam_core::inventory::InstalledPackages;
use uraam_core::package::{PackageId, ProfileAddressableId};
use uraam_core::policy::{PackageVerdict, SelectablePackage, classify};
use uraam_core::protection::Protection;
use uraam_core::risk::{BlockReason, SafeRisk};
use uraam_core::selection::{Selection, SelectionError};

use crate::api::DeviceIdentity;
use crate::transport::Backend;

pub const PLAN_SCHEMA: &str = "uraam-plan-1";

/// What an apply would do to a selected package.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlanAction {
    Uninstall,
    Disable,
}

impl PlanAction {
    pub fn as_str(self) -> &'static str {
        match self {
            PlanAction::Uninstall => "uninstall",
            PlanAction::Disable => "disable",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "uninstall" => Some(PlanAction::Uninstall),
            "disable" => Some(PlanAction::Disable),
            _ => None,
        }
    }
}

/// Why a package is in the refused section.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RefusalReason {
    SingleSegment,
    Protected,
    NotInstalled,
    Unsafe,
    Unknown,
}

impl RefusalReason {
    pub fn as_str(self) -> &'static str {
        match self {
            RefusalReason::SingleSegment => "SINGLE_SEGMENT",
            RefusalReason::Protected => "PROTECTED",
            RefusalReason::NotInstalled => "NOT_INSTALLED",
            RefusalReason::Unsafe => "UNSAFE",
            RefusalReason::Unknown => "UNKNOWN",
        }
    }
}

/// A selected operation. Private fields, no public constructor: the only
/// source is a [`SelectablePackage`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlannedOperation {
    package: ProfileAddressableId,
    risk: SafeRisk,
    action: PlanAction,
    reversibility: Reversibility,
}

impl PlannedOperation {
    fn from_selection(
        selected: &SelectablePackage,
        action: PlanAction,
        reversibility: Reversibility,
    ) -> Self {
        Self {
            package: selected.addressable().clone(),
            risk: selected.risk(),
            action,
            reversibility,
        }
    }

    pub fn package(&self) -> &PackageId {
        self.package.package()
    }

    pub fn risk(&self) -> SafeRisk {
        self.risk
    }

    pub fn action(&self) -> PlanAction {
        self.action
    }

    pub fn reversibility(&self) -> &Reversibility {
        &self.reversibility
    }

    fn to_json(&self) -> Value {
        json!({
            "package": self.package.as_str(),
            "action": self.action.as_str(),
            "risk": self.risk.label(),
            "reversibility": self.reversibility.to_json()
        })
    }
}

/// One ordered plan entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlanEntry {
    Selectable {
        selectable: SelectablePackage,
        selected: bool,
        operation: Option<PlannedOperation>,
    },
    Refused {
        package: PackageId,
        reason: RefusalReason,
    },
}

impl PlanEntry {
    pub fn package(&self) -> &PackageId {
        match self {
            PlanEntry::Selectable { selectable, .. } => selectable.package(),
            PlanEntry::Refused { package, .. } => package,
        }
    }

    pub fn verdict(&self) -> &'static str {
        match self {
            PlanEntry::Selectable { .. } => "SELECTABLE",
            PlanEntry::Refused { .. } => "REFUSED",
        }
    }

    pub fn refusal_reason(&self) -> Option<RefusalReason> {
        match self {
            PlanEntry::Refused { reason, .. } => Some(*reason),
            PlanEntry::Selectable { .. } => None,
        }
    }

    fn to_json(&self) -> Value {
        match self {
            PlanEntry::Selectable {
                selectable,
                selected,
                operation,
            } => json!({
                "package": selectable.package().as_str(),
                "verdict": "SELECTABLE",
                "risk": selectable.risk().label(),
                "category": selectable.category(),
                "selected": selected,
                "operation": operation.as_ref().map(|operation| operation.action.as_str())
            }),
            PlanEntry::Refused { package, reason } => json!({
                "package": package.as_str(),
                "verdict": "REFUSED",
                "reason": reason.as_str()
            }),
        }
    }
}

/// Device identity a plan was computed against.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanIdentity {
    pub backend: String,
    pub serial: Option<String>,
    pub model: String,
    pub oem: String,
    pub rom_name: String,
    pub rom_version: String,
}

impl PlanIdentity {
    pub fn from_parts(backend: &Backend, identity: &DeviceIdentity) -> Self {
        Self {
            backend: backend.kind.as_str().to_owned(),
            serial: backend.serial.clone().filter(|serial| !serial.is_empty()),
            model: identity.model.clone(),
            oem: identity.oem.clone(),
            rom_name: identity.rom_name.clone(),
            rom_version: identity.rom_version.clone(),
        }
    }

    /// Parse the identity object used by plans and backups.
    pub fn from_json(value: &Value) -> Result<Self, PlanError> {
        let identity = value
            .as_object()
            .ok_or_else(|| PlanError::InvalidPlan("identity must be an object".to_owned()))?;
        let backend = identity
            .get("backend")
            .and_then(Value::as_str)
            .ok_or_else(|| PlanError::InvalidPlan("missing identity.backend".to_owned()))?;
        let serial = match identity.get("serial") {
            None | Some(Value::Null) => None,
            Some(Value::String(serial)) => Some(serial.clone()),
            Some(_) => {
                return Err(PlanError::InvalidPlan(
                    "identity.serial must be a string or null".to_owned(),
                ));
            }
        };
        let model = identity
            .get("model")
            .and_then(Value::as_str)
            .ok_or_else(|| PlanError::InvalidPlan("missing identity.model".to_owned()))?;
        let oem = identity
            .get("oem")
            .and_then(Value::as_str)
            .ok_or_else(|| PlanError::InvalidPlan("missing identity.oem".to_owned()))?;
        let rom = identity
            .get("rom")
            .and_then(Value::as_object)
            .ok_or_else(|| PlanError::InvalidPlan("missing identity.rom".to_owned()))?;
        let rom_name = rom
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| PlanError::InvalidPlan("missing identity.rom.name".to_owned()))?;
        let rom_version = rom
            .get("version")
            .and_then(Value::as_str)
            .ok_or_else(|| PlanError::InvalidPlan("missing identity.rom.version".to_owned()))?;
        Ok(Self {
            backend: backend.to_owned(),
            serial,
            model: model.to_owned(),
            oem: oem.to_owned(),
            rom_name: rom_name.to_owned(),
            rom_version: rom_version.to_owned(),
        })
    }

    pub fn to_json(&self) -> Value {
        json!({
            "backend": self.backend,
            "serial": self.serial,
            "model": self.model,
            "oem": self.oem,
            "rom": {"name": self.rom_name, "version": self.rom_version}
        })
    }

    pub(crate) fn differences(&self, current: &PlanIdentity) -> Vec<StaleReason> {
        let mut reasons = Vec::new();
        if self.backend != current.backend {
            reasons.push(StaleReason::BackendChanged);
        }
        if self.serial != current.serial {
            reasons.push(StaleReason::SerialChanged);
        }
        if self.model != current.model {
            reasons.push(StaleReason::ModelChanged);
        }
        if self.oem != current.oem {
            reasons.push(StaleReason::OemChanged);
        }
        if self.rom_name != current.rom_name || self.rom_version != current.rom_version {
            reasons.push(StaleReason::RomChanged);
        }
        reasons
    }
}

/// Exact inventory a plan was computed against.
///
/// The sorted package list is the fingerprint: exact comparison, no hash
/// collision, no new cryptography dependency. It is bounded by the same
/// inventory ceiling as the API.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InventorySnapshot {
    packages: Vec<String>,
}

impl InventorySnapshot {
    pub fn from_installed(installed: &InstalledPackages) -> Self {
        Self {
            packages: installed.iter().map(|p| p.as_str().to_owned()).collect(),
        }
    }

    pub fn packages(&self) -> &[String] {
        &self.packages
    }

    pub fn len(&self) -> usize {
        self.packages.len()
    }

    pub fn is_empty(&self) -> bool {
        self.packages.is_empty()
    }

    /// Parse the exact inventory object used by plans and backups.
    pub fn from_json(value: &Value) -> Result<Self, PlanError> {
        let inventory = value
            .as_object()
            .ok_or_else(|| PlanError::InvalidPlan("inventory must be an object".to_owned()))?;
        let packages: Vec<String> = inventory
            .get("packages")
            .and_then(Value::as_array)
            .ok_or_else(|| PlanError::InvalidPlan("missing inventory.packages".to_owned()))?
            .iter()
            .map(|item| {
                item.as_str().map(str::to_owned).ok_or_else(|| {
                    PlanError::InvalidPlan("inventory.packages entries must be strings".to_owned())
                })
            })
            .collect::<Result<_, _>>()?;
        if inventory.get("count").and_then(Value::as_u64) != Some(packages.len() as u64) {
            return Err(PlanError::InvalidPlan(
                "inventory.count does not match inventory.packages".to_owned(),
            ));
        }
        Ok(Self { packages })
    }

    pub fn to_json(&self) -> Value {
        json!({"count": self.packages.len(), "packages": self.packages})
    }
}

/// A saved plan's revalidation data.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanSnapshot {
    pub identity: PlanIdentity,
    pub inventory: InventorySnapshot,
    pub catalogue_revision: String,
    /// Content hash of the catalogue: two catalogues with the same revision
    /// string are still different.
    pub catalogue_sha256: String,
}

/// Why a plan is no longer usable against the current session.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StaleReason {
    BackendChanged,
    SerialChanged,
    ModelChanged,
    OemChanged,
    RomChanged,
    InventoryChanged,
    CatalogueChanged,
    MissingMetadata,
}

impl StaleReason {
    pub fn as_str(self) -> &'static str {
        match self {
            StaleReason::BackendChanged => "BACKEND_CHANGED",
            StaleReason::SerialChanged => "SERIAL_CHANGED",
            StaleReason::ModelChanged => "MODEL_CHANGED",
            StaleReason::OemChanged => "OEM_CHANGED",
            StaleReason::RomChanged => "ROM_CHANGED",
            StaleReason::InventoryChanged => "INVENTORY_CHANGED",
            StaleReason::CatalogueChanged => "CATALOGUE_CHANGED",
            StaleReason::MissingMetadata => "MISSING_METADATA",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlanState {
    Fresh,
    Stale(Vec<StaleReason>),
}

impl PlanState {
    pub fn is_fresh(&self) -> bool {
        matches!(self, PlanState::Fresh)
    }

    pub fn reasons(&self) -> &[StaleReason] {
        match self {
            PlanState::Fresh => &[],
            PlanState::Stale(reasons) => reasons,
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            PlanState::Fresh => json!({"status": "fresh"}),
            PlanState::Stale(reasons) => json!({
                "status": "stale",
                "reasons": reasons.iter().map(|reason| reason.as_str()).collect::<Vec<_>>()
            }),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PlanSummary {
    pub entries: usize,
    pub selectable: usize,
    pub selected: usize,
    pub unsafe_blocked: usize,
    pub unknown_blocked: usize,
    pub protected: usize,
    pub single_segment: usize,
    pub missing: usize,
}

#[derive(Debug)]
pub struct Plan {
    action: PlanAction,
    profile: Option<String>,
    identity: PlanIdentity,
    inventory: InventorySnapshot,
    catalogue_revision: String,
    catalogue_sha256: String,
    entries: Vec<PlanEntry>,
    operations: Vec<PlannedOperation>,
    summary: PlanSummary,
}

/// All inputs of a plan, grouped so the builder stays a pure function.
pub struct PlanInputs<'a> {
    pub profile: Option<String>,
    pub packages: &'a [PackageId],
    pub installed: &'a InstalledPackages,
    pub catalogue: &'a Catalogue,
    pub catalogue_sha256: &'a str,
    pub reversibility: &'a dyn ReversibilitySource,
    pub protection: Protection,
    pub action: PlanAction,
    pub selection: Option<&'a str>,
    pub identity: PlanIdentity,
}

impl Plan {
    pub fn build(inputs: PlanInputs<'_>) -> Result<Self, PlanError> {
        // The profile loader already deduplicates and sorts; deduplicate
        // defensively while preserving input order.
        let mut seen = BTreeSet::new();
        let packages: Vec<&PackageId> = inputs
            .packages
            .iter()
            .filter(|package| seen.insert((*package).clone()))
            .collect();

        let mut selectable = Vec::new();
        let mut unsafe_blocked = Vec::new();
        let mut unknown_blocked = Vec::new();
        let mut protected = Vec::new();
        let mut missing = Vec::new();
        let mut single_segment = 0usize;

        for package in &packages {
            if !package.as_str().contains('.') {
                single_segment += 1;
                protected.push(PlanEntry::Refused {
                    package: (*package).clone(),
                    reason: RefusalReason::SingleSegment,
                });
                continue;
            }
            match classify(
                package,
                inputs.installed,
                Some(inputs.catalogue),
                inputs.protection,
            ) {
                PackageVerdict::Selectable(selected) => selectable.push(selected),
                PackageVerdict::Blocked(BlockReason::Unsafe) => {
                    unsafe_blocked.push(PlanEntry::Refused {
                        package: (*package).clone(),
                        reason: RefusalReason::Unsafe,
                    });
                }
                PackageVerdict::Blocked(BlockReason::Unknown) => {
                    unknown_blocked.push(PlanEntry::Refused {
                        package: (*package).clone(),
                        reason: RefusalReason::Unknown,
                    });
                }
                PackageVerdict::Protected => protected.push(PlanEntry::Refused {
                    package: (*package).clone(),
                    reason: RefusalReason::Protected,
                }),
                PackageVerdict::Missing => missing.push(PlanEntry::Refused {
                    package: (*package).clone(),
                    reason: RefusalReason::NotInstalled,
                }),
            }
        }

        // Mirror the engine's prompt: with no selectable candidate the
        // selection is never read; an empty answer or "c" cancels.
        let selection = match inputs.selection {
            _ if selectable.is_empty() => None,
            Some(text) => match Selection::parse(text, selectable.len()) {
                Ok(selection) => Some(selection),
                Err(SelectionError::Empty | SelectionError::Cancelled) => None,
                Err(error) => return Err(PlanError::Selection(error)),
            },
            None => None,
        };
        let mut operations_by_index: Vec<Option<PlannedOperation>> = vec![None; selectable.len()];
        let mut operations = Vec::new();
        if let Some(selection) = &selection {
            for index in selection.indices() {
                let operation = PlannedOperation::from_selection(
                    &selectable[*index],
                    inputs.action,
                    inputs
                        .reversibility
                        .evaluate(selectable[*index].addressable().package()),
                );
                operations_by_index[*index] = Some(operation.clone());
                operations.push(operation);
            }
        }

        let mut entries = Vec::new();
        for (index, selected) in selectable.into_iter().enumerate() {
            let operation = operations_by_index[index].clone();
            entries.push(PlanEntry::Selectable {
                selectable: selected,
                selected: operation.is_some(),
                operation,
            });
        }
        let selectable_count = entries.len();
        entries.extend(unsafe_blocked);
        entries.extend(unknown_blocked);
        entries.extend(protected);
        entries.extend(missing);

        let summary = PlanSummary {
            entries: entries.len(),
            selectable: selectable_count,
            selected: operations.len(),
            unsafe_blocked: entries
                .iter()
                .filter(|entry| entry.refusal_reason() == Some(RefusalReason::Unsafe))
                .count(),
            unknown_blocked: entries
                .iter()
                .filter(|entry| entry.refusal_reason() == Some(RefusalReason::Unknown))
                .count(),
            protected: entries
                .iter()
                .filter(|entry| {
                    matches!(
                        entry.refusal_reason(),
                        Some(RefusalReason::Protected | RefusalReason::SingleSegment)
                    )
                })
                .count(),
            single_segment,
            missing: entries
                .iter()
                .filter(|entry| entry.refusal_reason() == Some(RefusalReason::NotInstalled))
                .count(),
        };

        Ok(Self {
            action: inputs.action,
            profile: inputs.profile,
            identity: inputs.identity,
            inventory: InventorySnapshot::from_installed(inputs.installed),
            catalogue_revision: inputs.catalogue.revision().to_owned(),
            catalogue_sha256: inputs.catalogue_sha256.to_owned(),
            entries,
            operations,
            summary,
        })
    }

    pub fn identity(&self) -> &PlanIdentity {
        &self.identity
    }

    pub fn inventory(&self) -> &InventorySnapshot {
        &self.inventory
    }

    pub fn catalogue_revision(&self) -> &str {
        &self.catalogue_revision
    }

    pub fn entries(&self) -> &[PlanEntry] {
        &self.entries
    }

    pub fn operations(&self) -> &[PlannedOperation] {
        &self.operations
    }

    pub fn summary(&self) -> PlanSummary {
        self.summary
    }

    /// Revalidate against fresh session data.
    pub fn check(
        &self,
        identity: &PlanIdentity,
        inventory: &InventorySnapshot,
        catalogue_revision: &str,
        catalogue_sha256: &str,
    ) -> PlanState {
        let mut reasons = self.identity.differences(identity);
        if self.inventory != *inventory {
            reasons.push(StaleReason::InventoryChanged);
        }
        if self.catalogue_revision != catalogue_revision
            || self.catalogue_sha256 != catalogue_sha256
        {
            reasons.push(StaleReason::CatalogueChanged);
        }
        if reasons.is_empty() {
            PlanState::Fresh
        } else {
            PlanState::Stale(reasons)
        }
    }

    pub fn snapshot(&self) -> PlanSnapshot {
        PlanSnapshot {
            identity: self.identity.clone(),
            inventory: self.inventory.clone(),
            catalogue_revision: self.catalogue_revision.clone(),
            catalogue_sha256: self.catalogue_sha256.clone(),
        }
    }

    pub fn to_json(&self) -> Value {
        let refused: Vec<Value> = self
            .entries
            .iter()
            .filter(|entry| entry.refusal_reason().is_some())
            .map(|entry| {
                json!({
                    "package": entry.package().as_str(),
                    "reason": entry.refusal_reason().map(RefusalReason::as_str)
                })
            })
            .collect();
        json!({
            "status": "ok",
            "schema": PLAN_SCHEMA,
            "read_only": true,
            "dry_run": true,
            "action": self.action.as_str(),
            "profile": self.profile,
            "identity": self.identity.to_json(),
            "inventory": self.inventory.to_json(),
            "catalogue": {
                "revision": self.catalogue_revision,
                "sha256": self.catalogue_sha256
            },
            "entries": self.entries.iter().map(PlanEntry::to_json).collect::<Vec<_>>(),
            "refused": refused,
            "operations": self.operations.iter().map(PlannedOperation::to_json).collect::<Vec<_>>(),
            "summary": {
                "entries": self.summary.entries,
                "selectable": self.summary.selectable,
                "selected": self.summary.selected,
                "unsafe_blocked": self.summary.unsafe_blocked,
                "unknown_blocked": self.summary.unknown_blocked,
                "protected": self.summary.protected,
                "single_segment": self.summary.single_segment,
                "missing": self.summary.missing,
                "reversibility": {
                    "guaranteed": self.operations.iter().filter(|operation| operation.reversibility.is_guaranteed()).count(),
                    "conditional": self.operations.iter().filter(|operation| matches!(operation.reversibility, Reversibility::Conditional { .. })).count(),
                    "unavailable": self.operations.iter().filter(|operation| operation.reversibility.is_unavailable()).count()
                }
            }
        })
    }
}

impl PlanSnapshot {
    pub fn from_json(value: &Value) -> Result<Self, PlanError> {
        let identity = value
            .get("identity")
            .ok_or_else(|| PlanError::InvalidPlan("missing identity object".to_owned()))?;
        let inventory = value
            .get("inventory")
            .ok_or_else(|| PlanError::InvalidPlan("missing inventory object".to_owned()))?;
        let catalogue_revision = value
            .pointer("/catalogue/revision")
            .and_then(Value::as_str)
            .ok_or_else(|| PlanError::InvalidPlan("missing catalogue.revision".to_owned()))?;
        let catalogue_sha256 = value
            .pointer("/catalogue/sha256")
            .and_then(Value::as_str)
            .ok_or_else(|| PlanError::InvalidPlan("missing catalogue.sha256".to_owned()))?;
        Ok(Self {
            identity: PlanIdentity::from_json(identity)?,
            inventory: InventorySnapshot::from_json(inventory)?,
            catalogue_revision: catalogue_revision.to_owned(),
            catalogue_sha256: catalogue_sha256.to_owned(),
        })
    }

    /// Canonical JSON of the snapshot (used for the apply journal hash).
    pub fn to_json(&self) -> Value {
        json!({
            "identity": self.identity.to_json(),
            "inventory": self.inventory.to_json(),
            "catalogue": {
                "revision": self.catalogue_revision,
                "sha256": self.catalogue_sha256
            }
        })
    }

    pub fn check(&self, current: &PlanSnapshot) -> PlanState {
        let mut reasons = self.identity.differences(&current.identity);
        if self.inventory != current.inventory {
            reasons.push(StaleReason::InventoryChanged);
        }
        if self.catalogue_revision != current.catalogue_revision {
            reasons.push(StaleReason::CatalogueChanged);
        }
        if reasons.is_empty() {
            PlanState::Fresh
        } else {
            PlanState::Stale(reasons)
        }
    }
}

/// Build a current snapshot from session data (used by `plan-check`).
pub fn current_snapshot(
    identity: PlanIdentity,
    inventory: &InstalledPackages,
    catalogue_revision: &str,
    catalogue_sha256: &str,
) -> PlanSnapshot {
    PlanSnapshot {
        identity,
        inventory: InventorySnapshot::from_installed(inventory),
        catalogue_revision: catalogue_revision.to_owned(),
        catalogue_sha256: catalogue_sha256.to_owned(),
    }
}

#[derive(Debug)]
pub enum PlanError {
    Selection(SelectionError),
    InvalidPlan(String),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanError::Selection(error) => write!(f, "invalid selection: {error}"),
            PlanError::InvalidPlan(message) => write!(f, "invalid saved plan: {message}"),
        }
    }
}

impl std::error::Error for PlanError {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn id(value: &str) -> PackageId {
        PackageId::parse_inventory(value).unwrap()
    }

    fn make_installed(values: &[&str]) -> InstalledPackages {
        InstalledPackages::from_packages(values.iter().map(|value| id(value)))
    }

    fn catalogue() -> Catalogue {
        Catalogue::from_json(
            &json!({
                "com.example.rec": {"removal": "Recommended", "list": "Oem"},
                "com.example.adv": {"removal": "Advanced", "list": "Oem"},
                "com.example.unsafe": {"removal": "Unsafe", "list": "Oem"},
                "com.example.weird": {"removal": "Bogus", "list": "Oem"},
                "android": {"removal": "Recommended", "list": "Aosp"}
            }),
            "rev1",
        )
        .unwrap()
    }

    struct GuaranteedCode;

    impl ReversibilitySource for GuaranteedCode {
        fn evaluate(&self, _: &PackageId) -> Reversibility {
            Reversibility::Guaranteed
        }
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

    fn inputs<'a>(
        packages: &'a [PackageId],
        installed: &'a InstalledPackages,
        catalogue: &'a Catalogue,
        selection: Option<&'a str>,
    ) -> PlanInputs<'a> {
        PlanInputs {
            profile: Some("profile.json".to_owned()),
            packages,
            installed,
            catalogue,
            catalogue_sha256: "rev-sha256",
            reversibility: &GuaranteedCode,
            protection: Protection::URAAM,
            action: PlanAction::Uninstall,
            selection,
            identity: identity("Phone"),
        }
    }

    #[test]
    fn entries_are_grouped_in_engine_order_and_named() {
        let packages = vec![
            id("android"),
            id("com.android.systemui"),
            id("com.example.missing"),
            id("com.example.rec"),
            id("com.example.unknown"),
            id("com.example.unsafe"),
        ];
        let installed = make_installed(&[
            "android",
            "com.android.systemui",
            "com.example.rec",
            "com.example.unknown",
            "com.example.unsafe",
        ]);
        let catalogue = catalogue();
        let plan = Plan::build(inputs(&packages, &installed, &catalogue, None)).unwrap();
        let collected: Vec<(&str, Option<RefusalReason>)> = plan
            .entries()
            .iter()
            .map(|entry| (entry.package().as_str(), entry.refusal_reason()))
            .collect();
        assert_eq!(
            collected,
            vec![
                ("com.example.rec", None),
                ("com.example.unsafe", Some(RefusalReason::Unsafe)),
                ("com.example.unknown", Some(RefusalReason::Unknown)),
                ("android", Some(RefusalReason::SingleSegment)),
                ("com.android.systemui", Some(RefusalReason::Protected)),
                ("com.example.missing", Some(RefusalReason::NotInstalled)),
            ]
        );
        let summary = plan.summary();
        assert_eq!(summary.selectable, 1);
        assert_eq!(summary.unsafe_blocked, 1);
        assert_eq!(summary.unknown_blocked, 1);
        assert_eq!(summary.protected, 2);
        assert_eq!(summary.single_segment, 1);
        assert_eq!(summary.missing, 1);
        assert_eq!(summary.entries, 6);
    }

    #[test]
    fn selection_produces_operations_in_input_order() {
        let packages = vec![id("com.example.rec"), id("com.example.adv")];
        let installed = make_installed(&["com.example.rec", "com.example.adv"]);
        let catalogue = catalogue();
        let plan = Plan::build(inputs(&packages, &installed, &catalogue, Some("2,1"))).unwrap();
        assert_eq!(
            plan.operations()
                .iter()
                .map(|operation| operation.package().as_str())
                .collect::<Vec<_>>(),
            ["com.example.adv", "com.example.rec"]
        );
        assert_eq!(plan.summary().selected, 2);
        assert_eq!(plan.operations()[0].risk(), SafeRisk::Advanced);
    }

    #[test]
    fn invalid_and_bulk_selections_are_refused() {
        let packages = vec![id("com.example.rec")];
        let installed = make_installed(&["com.example.rec"]);
        let catalogue = catalogue();
        for selection in ["2", "0", "1,1", "all", "1;2"] {
            assert!(
                Plan::build(inputs(&packages, &installed, &catalogue, Some(selection))).is_err(),
                "{selection:?}"
            );
        }
    }

    #[test]
    fn empty_or_cancelled_selection_means_no_operation() {
        let packages = vec![id("com.example.rec")];
        let installed = make_installed(&["com.example.rec"]);
        let catalogue = catalogue();
        for selection in ["", "c"] {
            let plan =
                Plan::build(inputs(&packages, &installed, &catalogue, Some(selection))).unwrap();
            assert!(plan.operations().is_empty(), "{selection:?}");
        }
    }

    #[test]
    fn selection_is_ignored_when_nothing_is_selectable() {
        let packages = vec![id("com.example.missing")];
        let installed = make_installed(&[]);
        let catalogue = catalogue();
        let plan = Plan::build(inputs(&packages, &installed, &catalogue, Some("1"))).unwrap();
        assert!(plan.operations().is_empty());
    }

    #[test]
    fn no_selection_means_no_operation() {
        let packages = vec![id("com.example.rec")];
        let installed = make_installed(&["com.example.rec"]);
        let catalogue = catalogue();
        let plan = Plan::build(inputs(&packages, &installed, &catalogue, None)).unwrap();
        assert!(plan.operations().is_empty());
        assert_eq!(plan.summary().selected, 0);
    }

    #[test]
    fn duplicates_in_the_input_do_not_duplicate_entries() {
        let packages = vec![id("com.example.rec"), id("com.example.rec")];
        let installed = make_installed(&["com.example.rec"]);
        let catalogue = catalogue();
        let plan = Plan::build(inputs(&packages, &installed, &catalogue, None)).unwrap();
        assert_eq!(plan.summary().entries, 1);
    }

    #[test]
    fn operations_never_reference_a_refused_package() {
        let packages = vec![
            id("android"),
            id("com.android.systemui"),
            id("com.example.missing"),
            id("com.example.rec"),
            id("com.example.unknown"),
            id("com.example.unsafe"),
        ];
        let installed = make_installed(&[
            "android",
            "com.android.systemui",
            "com.example.rec",
            "com.example.unknown",
            "com.example.unsafe",
        ]);
        let catalogue = catalogue();
        let plan = Plan::build(inputs(&packages, &installed, &catalogue, Some("1"))).unwrap();
        let refused: BTreeSet<String> = plan
            .entries()
            .iter()
            .filter(|entry| entry.refusal_reason().is_some())
            .map(|entry| entry.package().as_str().to_owned())
            .collect();
        for operation in plan.operations() {
            assert!(!refused.contains(operation.package().as_str()));
        }
        assert_eq!(plan.operations().len(), 1);
        assert_eq!(plan.operations()[0].package().as_str(), "com.example.rec");
    }

    #[test]
    fn plan_json_contains_no_operation_for_refused_entries() {
        let packages = vec![id("com.example.unsafe"), id("com.example.rec")];
        let installed = make_installed(&["com.example.unsafe", "com.example.rec"]);
        let catalogue = catalogue();
        let plan = Plan::build(inputs(&packages, &installed, &catalogue, Some("1"))).unwrap();
        let value = plan.to_json();
        assert_eq!(value["dry_run"], true);
        assert_eq!(value["read_only"], true);
        assert_eq!(value["operations"].as_array().unwrap().len(), 1);
        assert_eq!(value["operations"][0]["package"], "com.example.rec");
        assert_eq!(value["refused"].as_array().unwrap().len(), 1);
        assert_eq!(value["refused"][0]["reason"], "UNSAFE");
        assert_eq!(value["summary"]["protected"], 0);
        assert_eq!(value["inventory"]["count"], 2);
    }

    #[test]
    fn revalidation_is_fresh_only_for_the_same_identity_inventory_and_catalogue() {
        let packages = vec![id("com.example.rec")];
        let installed = make_installed(&["com.example.rec"]);
        let catalogue = catalogue();
        let plan = Plan::build(inputs(&packages, &installed, &catalogue, None)).unwrap();
        assert_eq!(
            plan.check(&identity("Phone"), plan.inventory(), "rev1", "rev-sha256"),
            PlanState::Fresh
        );

        let changed_inventory =
            InventorySnapshot::from_installed(&make_installed(&["com.example.other"]));
        let cases = [
            (
                identity("Other"),
                plan.inventory().clone(),
                "rev1",
                "sha1",
                StaleReason::ModelChanged,
            ),
            (
                identity("Phone"),
                changed_inventory,
                "rev1",
                "sha1",
                StaleReason::InventoryChanged,
            ),
            (
                identity("Phone"),
                plan.inventory().clone(),
                "rev2",
                "sha1",
                StaleReason::CatalogueChanged,
            ),
            (
                identity("Phone"),
                plan.inventory().clone(),
                "rev1",
                "sha2",
                StaleReason::CatalogueChanged,
            ),
        ];
        for (identity, inventory, revision, sha, expected) in cases {
            let state = plan.check(&identity, &inventory, revision, sha);
            assert!(!state.is_fresh());
            assert!(state.reasons().contains(&expected), "{state:?}");
        }
    }

    #[test]
    fn snapshot_json_round_trips_and_detects_changes() {
        let packages = vec![id("com.example.rec")];
        let installed = make_installed(&["com.example.rec"]);
        let catalogue = catalogue();
        let plan = Plan::build(inputs(&packages, &installed, &catalogue, None)).unwrap();
        let value = plan.to_json();
        let snapshot = PlanSnapshot::from_json(&value).unwrap();
        let current = current_snapshot(identity("Phone"), &installed, "rev1", "sha1");
        assert_eq!(snapshot.check(&current), PlanState::Fresh);
        let moved = current_snapshot(identity("Other"), &installed, "rev1", "sha1");
        assert_eq!(
            snapshot.check(&moved),
            PlanState::Stale(vec![StaleReason::ModelChanged])
        );
    }

    #[test]
    fn malformed_saved_plans_are_refused() {
        for value in [
            json!({}),
            json!({"identity": {}}),
            json!({"identity": {"backend": "ADB", "serial": 3}}),
            json!({"identity": {"backend": "ADB", "model": "m", "oem": "o", "rom": {"name": "n", "version": "v"}}, "inventory": {"count": 1, "packages": []}, "catalogue": {"revision": "r"}}),
            json!({"identity": {"backend": "ADB", "model": "m", "oem": "o", "rom": {"name": "n", "version": "v"}}, "inventory": {"count": 1, "packages": []}, "catalogue": {"revision": "r", "sha256": "s"}, "operations": [{"package": "com.example.a", "action": "uninstall"}]}),
        ] {
            assert!(PlanSnapshot::from_json(&value).is_err(), "{value}");
        }
    }

    #[test]
    fn state_json_is_explicit() {
        assert_eq!(PlanState::Fresh.to_json(), json!({"status": "fresh"}));
        assert_eq!(
            PlanState::Stale(vec![StaleReason::InventoryChanged]).to_json(),
            json!({"status": "stale", "reasons": ["INVENTORY_CHANGED"]})
        );
    }
}
