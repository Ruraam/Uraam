//! Native cycle through the public API: an apply uninstalls for user 0, then a
//! guarded restore brings the package back to ACTIVE, on one lock and one
//! journal. The transport is simulated; no device is touched.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use uraam_api::apply::{
    ApplyPlanView, ApplyRequest, ApplyResponse, ApplyState, JournalState, SimulatedApplyTransport,
    apply,
};
use uraam_api::backup::{Backup, BackupOutcome};
use uraam_api::plan::{InventorySnapshot, PlanIdentity, PlanSnapshot};
use uraam_api::restore::{
    RestoreCheck, RestorePlan, RestoreRunRequest, RestoreScript, RestoreState, execute_guarded,
};
use uraam_api::reversibility::Reversibility;
use uraam_api::state::DeviceInventoryState;

use uraam_core::catalogue::Catalogue;
use uraam_core::inventory::InstalledPackages;
use uraam_core::package::{PackageGrammar, PackageId};
use uraam_core::protection::Protection;

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "uraam-restore-cycle-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn id(value: &str) -> PackageId {
    PackageId::parse(value, PackageGrammar::Profile).unwrap()
}

fn installed(values: &[&str]) -> InstalledPackages {
    InstalledPackages::from_packages(values.iter().map(|value| id(value)))
}

fn inventory(all: &[&str], active: &[&str]) -> DeviceInventoryState {
    DeviceInventoryState {
        all: installed(all),
        active: installed(active),
        disabled: InstalledPackages::default(),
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

fn catalogue() -> Catalogue {
    Catalogue::from_json(&json!({"com.example.a": {"removal": "Recommended"}}), "rev").unwrap()
}

fn backup() -> Backup {
    match Backup::from_data(
        &identity(),
        "Phone".to_owned(),
        "16".to_owned(),
        // A restoration list: `com.example.a` is in the full inventory but not
        // active for user 0, which is exactly what a restore can bring back.
        &installed(&["com.example.a"]),
        &installed(&[]),
        "rev",
        "20260101_000000",
    ) {
        BackupOutcome::Created(backup) => *backup,
        BackupOutcome::NothingToBackup => panic!("expected a backup"),
    }
}

#[test]
fn active_uninstalled_active_cycle_shares_one_lock_and_one_journal() {
    let dir = TempDir::new();
    let lock = dir.path().join("apply.lock");
    let journal = dir.path().join("active-operation.json");
    let catalogue = catalogue();
    let identity = identity();
    let backup = backup();

    // 1. Apply: ACTIVE -> UNINSTALLED_FOR_USER.
    let before = inventory(&["com.example.a"], &["com.example.a"]);
    let snapshot = PlanSnapshot {
        identity: identity.clone(),
        inventory: InventorySnapshot::from_installed(&before.active),
        catalogue_revision: "rev".to_owned(),
        catalogue_sha256: "rev-sha".to_owned(),
    };
    let mut plan_document = snapshot.to_json();
    plan_document["operations"] = json!([{
        "package": "com.example.a",
        "action": "uninstall",
        "reversibility": {"status": "guaranteed"}
    }]);
    let plan = ApplyPlanView::from_json(&plan_document).unwrap();
    let mut transport = SimulatedApplyTransport::new(before.clone())
        .script("com.example.a", vec![ApplyResponse::Success]);
    let report = apply(
        ApplyRequest {
            plan: &plan,
            backup: &backup,
            backup_path: "backup.json",
            catalogue: &catalogue,
            lock_path: &lock,
            journal_path: &journal,
            confirmation: "APPLY 1",
            reconcile: None,
            allow_conditional: false,
        },
        || {
            Ok(ApplyState {
                identity: identity.clone(),
                inventory: before.clone(),
                catalogue_revision: "rev".to_owned(),
                catalogue_sha256: "rev-sha".to_owned(),
                reversibility: std::collections::BTreeMap::from([(
                    id("com.example.a"),
                    Reversibility::Guaranteed,
                )]),
            })
        },
        &mut transport,
    )
    .unwrap();
    assert_eq!(
        report.entries()[0].after,
        Some(uraam_api::state::PackageState::UninstalledForUser)
    );
    assert_eq!(*report.journal_final(), JournalState::Cleared);

    // 2. Restore plan from the post-apply state: UNINSTALLED_FOR_USER -> ACTIVE.
    let after = inventory(&["com.example.a"], &[]);
    let mut code = std::collections::BTreeMap::new();
    code.insert(id("com.example.a"), Reversibility::Guaranteed);
    let restore_plan = RestorePlan::build(
        &backup,
        &identity,
        &after.all,
        &after.active,
        &catalogue,
        Protection::URAAM,
        &RestoreCheck {
            code: &code,
            allow_legacy: false,
        },
    )
    .unwrap();
    assert_eq!(restore_plan.operations().len(), 1);
    let mut script = RestoreScript::from_json(&json!({
        "initial": {
            "all": ["com.example.a"],
            "active": [],
            "disabled": []
        },
        "responses": {"com.example.a": [{"result": "success"}]}
    }))
    .unwrap();
    assert_eq!(
        script.state().package_state(&id("com.example.a")),
        uraam_api::state::PackageState::UninstalledForUser
    );
    let observed = script.state().clone();
    let report = execute_guarded(
        RestoreRunRequest {
            plan: &restore_plan,
            lock_path: &lock,
            journal_path: &journal,
            identity: &identity,
            catalogue_revision: "rev",
            catalogue_sha256: "rev-sha",
            backup_path: "backup.json",
            backup_sha256: None,
            code: &std::collections::BTreeMap::from([(
                id("com.example.a"),
                Reversibility::Guaranteed,
            )]),
            reconcile: None,
            confirmation: "RESTORE 1",
        },
        || {
            Ok(RestoreState {
                identity: identity.clone(),
                inventory: observed.clone(),
            })
        },
        &mut script,
    )
    .unwrap();
    assert_eq!(report.to_json()["counts"]["restored"], 1);
    assert_eq!(*report.journal_final(), JournalState::Cleared);
    assert_eq!(
        script.state().package_state(&id("com.example.a")),
        uraam_api::state::PackageState::Active
    );

    // 3. One journal kept both histories: apply started/cleared then restore
    //    started/cleared, with the precise states around the restore.
    let document: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&journal).unwrap()).unwrap();
    let events = document["events"].as_array().unwrap();
    assert_eq!(events.len(), 4, "{document}");
    assert_eq!(events[0]["state"], "started");
    assert_eq!(events[0]["action"], "uninstall");
    assert_eq!(events[1]["state"], "cleared");
    assert_eq!(events[1]["package_after"], "UNINSTALLED_FOR_USER");
    assert_eq!(events[2]["state"], "started");
    assert_eq!(events[2]["action"], "restore_existing");
    assert_eq!(events[2]["package_before"], "UNINSTALLED_FOR_USER");
    assert_eq!(events[3]["state"], "cleared");
    assert_eq!(events[3]["package_after"], "ACTIVE");
}
