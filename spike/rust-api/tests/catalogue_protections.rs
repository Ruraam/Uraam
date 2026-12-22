//! An approved, unpinned catalogue authorizes data, never a relaxation.
//!
//! Even when the catalogue marks protected, Unsafe, unknown and single-segment
//! packages as removable, the engine keeps blocking them: protection is in the
//! policy, not in the catalogue.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::json;

use uraam_api::backup::{Backup, IntegrityState};
use uraam_api::catalogue_source::CatalogueSource;
use uraam_api::plan::{InventorySnapshot, Plan, PlanAction, PlanIdentity, PlanInputs};
use uraam_api::restore::{RestoreCheck, RestorePlan, RestoreVerdict};
use uraam_api::reversibility::Reversibility;
use uraam_api::sha256::sha256_hex;

use uraam_core::inventory::InstalledPackages;
use uraam_core::package::{PackageGrammar, PackageId};
use uraam_core::policy::{PackageVerdict, classify};
use uraam_core::protection::Protection;

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "uraam-catalogue-protections-{}-{}",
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
    PackageId::parse(value, PackageGrammar::Inventory).unwrap()
}

fn installed(values: &[&str]) -> InstalledPackages {
    InstalledPackages::from_packages(values.iter().map(|value| id(value)))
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

const CATALOGUE: &str = r#"{
  "com.android.systemui": {"removal": "Recommended"},
  "android": {"removal": "Recommended"},
  "com.example.unsafe": {"removal": "Unsafe"},
  "com.example.unknown": {"removal": "Bogus"},
  "com.example.a": {"removal": "Recommended"}
}"#;

/// Approve an unpinned catalogue by its exact hash, as the CLI would.
fn approved_catalogue(dir: &Path) -> CatalogueSource {
    let catalogue = dir.join("uad_lists.json");
    fs::write(&catalogue, CATALOGUE).unwrap();
    let manifest = dir.join("source.json");
    fs::write(
        &manifest,
        json!({"source_revision": "experimental"}).to_string(),
    )
    .unwrap();
    let hash = sha256_hex(CATALOGUE.as_bytes());
    CatalogueSource::load(&catalogue, &manifest, Some(&hash)).unwrap()
}

#[test]
fn an_approved_catalogue_cannot_unprotect_or_relabel_packages() {
    let dir = TempDir::new();
    let source = approved_catalogue(dir.path());
    assert!(!source.pinned());
    assert!(source.approved());
    let catalogue = source.catalogue();

    let packages = installed(&[
        "android",
        "com.android.systemui",
        "com.example.unsafe",
        "com.example.unknown",
        "com.example.a",
    ]);
    let verdict = |name: &str| classify(&id(name), &packages, Some(catalogue), Protection::URAAM);

    assert_eq!(verdict("com.android.systemui"), PackageVerdict::Protected);
    // A single-segment framework identity is reserved by URAAM protection even
    // when the catalogue says it is removable.
    assert_eq!(verdict("android"), PackageVerdict::Protected);
    assert_eq!(verdict("com.example.unsafe").label(), "BLOCKED_UNSAFE");
    assert_eq!(verdict("com.example.unknown").label(), "BLOCKED_UNKNOWN");
    assert!(verdict("com.example.a").is_selectable());

    // The same catalogue without the approval is refused: approval changed
    // nothing about what the data means.
    let hash = sha256_hex(CATALOGUE.as_bytes());
    let refusal = CatalogueSource::load(
        &dir.path().join("uad_lists.json"),
        &dir.path().join("source.json"),
        None,
    )
    .unwrap_err();
    assert!(refusal.to_string().contains(&hash));
}

#[test]
fn a_plan_from_an_approved_catalogue_still_refuses_protected_and_blocked() {
    let dir = TempDir::new();
    let source = approved_catalogue(dir.path());
    let packages: Vec<PackageId> = [
        "com.android.systemui",
        "com.example.unsafe",
        "com.example.unknown",
        "com.example.a",
    ]
    .iter()
    .map(|name| id(name))
    .collect();
    let installed = installed(&[
        "com.android.systemui",
        "com.example.unsafe",
        "com.example.unknown",
        "com.example.a",
    ]);
    let code: std::collections::BTreeMap<_, _> = installed
        .iter()
        .map(|package| (package.clone(), Reversibility::Guaranteed))
        .collect();
    let plan = Plan::build(PlanInputs {
        profile: Some("profile.json".to_owned()),
        packages: &packages,
        installed: &installed,
        catalogue: source.catalogue(),
        catalogue_sha256: source.sha256(),
        reversibility: &code,
        protection: Protection::URAAM,
        action: PlanAction::Uninstall,
        selection: Some("1"),
        identity: identity(),
    })
    .unwrap();
    let operations: Vec<&str> = plan
        .operations()
        .iter()
        .map(|operation| operation.package().as_str())
        .collect();
    assert_eq!(operations, ["com.example.a"]);
}

#[test]
fn a_restore_from_an_approved_catalogue_keeps_every_category_blocked() {
    let dir = TempDir::new();
    let source = approved_catalogue(dir.path());
    let all = installed(&[
        "android",
        "com.android.systemui",
        "com.example.unsafe",
        "com.example.unknown",
        "com.example.a",
    ]);
    let backup = Backup {
        document: json!({}),
        apps: [
            "android",
            "com.android.systemui",
            "com.example.unsafe",
            "com.example.unknown",
            "com.example.a",
        ]
        .iter()
        .map(|name| id(name))
        .collect(),
        integrity: IntegrityState::Verified,
        identity: Some(identity()),
        inventory: Some(InventorySnapshot::from_installed(&all)),
        catalogue_revision: Some(source.revision().to_owned()),
        created_at: Some("20260101_000000".to_owned()),
        device: Some("Phone".to_owned()),
    };
    let code: std::collections::BTreeMap<_, _> = [
        "android",
        "com.android.systemui",
        "com.example.unsafe",
        "com.example.unknown",
        "com.example.a",
    ]
    .iter()
    .map(|name| (id(name), Reversibility::Guaranteed))
    .collect();
    let plan = RestorePlan::build(
        &backup,
        &identity(),
        &all,
        &installed(&[]),
        source.catalogue(),
        Protection::URAAM,
        &RestoreCheck {
            code: &code,
            allow_legacy: false,
        },
    )
    .unwrap();
    let verdicts: Vec<(&str, RestoreVerdict)> = plan
        .entries()
        .iter()
        .map(|entry| (entry.package.as_str(), entry.verdict))
        .collect();
    assert_eq!(
        verdicts,
        vec![
            ("android", RestoreVerdict::SingleSegment),
            ("com.android.systemui", RestoreVerdict::Protected),
            ("com.example.a", RestoreVerdict::Restorable),
            ("com.example.unknown", RestoreVerdict::Unknown),
            ("com.example.unsafe", RestoreVerdict::Unsafe),
        ]
    );
    let operations: Vec<&str> = plan
        .operations()
        .iter()
        .map(|operation| operation.package().as_str())
        .collect();
    assert_eq!(operations, ["com.example.a"]);
}
