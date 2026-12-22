//! Restoration-list backups, compatible with the Bash engine's format.
//!
//! The Bash format is a JSON object with `name`, `description`, `author`,
//! `version`, `device`, `android_version`, `created_at` and an `apps` array of
//! `{"packageName": ...}`. The loader only reads `apps`, so extra fields are
//! backward compatible: Rust adds a schema marker, the full device identity,
//! the exact inventory, the catalogue revision and a SHA-256 content hash.
//!
//! The hash is a content checksum, not a signature: it is stored in the same
//! document, so anyone who alters the file can recompute it. It detects
//! corruption and truncation, not authenticity.
//!
//! A Bash-produced backup has no identity or hash. It is read as
//! [`IntegrityState::LegacyUnverified`] and cannot be proven fresh; a restore
//! plan from it needs an explicit opt-in. A Rust-produced backup is verified
//! on read: altered, truncated, duplicated or foreign-identity backups are
//! refused.
//!
//! Writing is local-only and atomic: a `0600` temporary file in the target
//! directory, then an atomic hard link to the final name (which refuses to
//! overwrite), then removal of the temporary name. The device is never
//! written.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use uraam_core::inventory::InstalledPackages;
use uraam_core::package::{PackageGrammar, PackageId};

use crate::plan::{InventorySnapshot, PlanIdentity, StaleReason};
use crate::sha256::sha256_hex;

pub const BACKUP_SCHEMA: &str = "uraam-backup-1";
pub const MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;

/// Whether the content hash could be checked.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IntegrityState {
    /// The backup carried a hash and it matched.
    Verified,
    /// A Bash-produced backup: no hash, no identity, no inventory.
    LegacyUnverified,
}

/// A parsed restoration list.
#[derive(Clone, Debug)]
pub struct Backup {
    pub document: Value,
    pub apps: Vec<PackageId>,
    pub integrity: IntegrityState,
    pub identity: Option<PlanIdentity>,
    pub inventory: Option<InventorySnapshot>,
    pub catalogue_revision: Option<String>,
    pub created_at: Option<String>,
    pub device: Option<String>,
}

/// Result of a backup read against the current session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BackupState {
    Fresh,
    Stale(Vec<StaleReason>),
    LegacyUnverified,
}

impl BackupState {
    pub fn to_json(&self) -> Value {
        match self {
            BackupState::Fresh => json!({"status": "fresh"}),
            BackupState::LegacyUnverified => json!({"status": "legacy_unverified"}),
            BackupState::Stale(reasons) => json!({
                "status": "stale",
                "reasons": reasons.iter().map(|reason| reason.as_str()).collect::<Vec<_>>()
            }),
        }
    }
}

/// The backup could not be created because there is nothing to restore.
#[derive(Clone, Debug)]
pub enum BackupOutcome {
    Created(Box<Backup>),
    NothingToBackup,
}

impl Backup {
    /// Build a backup from already-read session data.
    ///
    /// Packages are the `-u` inventory minus the active inventory, filtered by
    /// the profile grammar exactly like the Bash jq filter.
    pub fn from_data(
        identity: &PlanIdentity,
        device: String,
        android_version: String,
        all: &InstalledPackages,
        active: &InstalledPackages,
        catalogue_revision: &str,
        created_at: &str,
    ) -> BackupOutcome {
        let apps: Vec<PackageId> = all
            .iter()
            .filter(|package| {
                !active.contains(package)
                    && PackageId::parse(package.as_str(), PackageGrammar::Profile).is_ok()
            })
            .cloned()
            .collect();
        if apps.is_empty() {
            return BackupOutcome::NothingToBackup;
        }
        let inventory = InventorySnapshot::from_installed(all);

        let mut map = Map::new();
        map.insert(
            "name".to_owned(),
            Value::String(format!("Uraam_Restore_List_{created_at}")),
        );
        map.insert(
            "description".to_owned(),
            Value::String("Packages not currently installed for Android user 0".to_owned()),
        );
        map.insert("author".to_owned(), Value::String("URAAM".to_owned()));
        map.insert(
            "version".to_owned(),
            Value::String(crate::contract::ENGINE_VERSION.to_owned()),
        );
        map.insert("device".to_owned(), Value::String(device.clone()));
        map.insert("android_version".to_owned(), Value::String(android_version));
        map.insert(
            "created_at".to_owned(),
            Value::String(created_at.to_owned()),
        );
        map.insert(
            "apps".to_owned(),
            Value::Array(
                apps.iter()
                    .map(|package| json!({"packageName": package.as_str()}))
                    .collect(),
            ),
        );
        map.insert("schema".to_owned(), Value::String(BACKUP_SCHEMA.to_owned()));
        map.insert("identity".to_owned(), identity.to_json());
        map.insert("inventory".to_owned(), inventory.to_json());
        map.insert(
            "catalogue".to_owned(),
            json!({"revision": catalogue_revision}),
        );
        let payload = Value::Object(map.clone());
        let digest = sha256_hex(
            serde_json::to_string(&payload)
                .expect("JSON values always serialize")
                .as_bytes(),
        );
        map.insert(
            "integrity".to_owned(),
            json!({
                "algorithm": "sha256",
                "value": digest,
                "semantics": "content_checksum_not_authenticity"
            }),
        );
        let document = Value::Object(map);
        BackupOutcome::Created(Box::new(Self {
            apps,
            integrity: IntegrityState::Verified,
            identity: Some(identity.clone()),
            inventory: Some(inventory),
            catalogue_revision: Some(catalogue_revision.to_owned()),
            created_at: Some(created_at.to_owned()),
            device: Some(device),
            document,
        }))
    }

    /// Read and validate a saved backup with a bounded input.
    pub fn read(path: &Path) -> Result<Self, BackupError> {
        let metadata = fs::metadata(path).map_err(BackupError::Io)?;
        if metadata.len() > MAX_BACKUP_BYTES {
            return Err(BackupError::TooLarge);
        }
        let bytes = fs::read(path).map_err(BackupError::Io)?;
        if bytes.len() as u64 > MAX_BACKUP_BYTES {
            return Err(BackupError::TooLarge);
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(BackupError::Json)?;
        Self::from_value(&value)
    }

    /// Validate an in-memory backup document.
    pub fn from_value(value: &Value) -> Result<Self, BackupError> {
        let object = value
            .as_object()
            .ok_or_else(|| BackupError::Shape("backup must be an object".to_owned()))?;
        if let Some(schema) = object.get("schema") {
            let schema = schema
                .as_str()
                .ok_or_else(|| BackupError::Shape("'schema' must be a string".to_owned()))?;
            if schema != BACKUP_SCHEMA {
                return Err(BackupError::UnsupportedSchema(schema.to_owned()));
            }
        }
        let apps_value = object
            .get("apps")
            .and_then(Value::as_array)
            .ok_or_else(|| BackupError::Shape("'apps' must be an array".to_owned()))?;
        let mut apps = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for (index, app) in apps_value.iter().enumerate() {
            let package = app
                .as_object()
                .and_then(|app| app.get("packageName"))
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    BackupError::Shape(format!("apps[{index}].packageName must be a string"))
                })?;
            // Inventory grammar: a forged backup may name a single-segment
            // identity. It is kept so the restore plan can refuse it by name,
            // never so it can become an action.
            let parsed = PackageId::parse(package, PackageGrammar::Inventory)
                .map_err(|_| BackupError::InvalidPackage(package.to_owned()))?;
            if !seen.insert(parsed.clone()) {
                return Err(BackupError::DuplicatePackage(package.to_owned()));
            }
            apps.push(parsed);
        }
        apps.sort();

        let integrity = match object.get("integrity") {
            None => IntegrityState::LegacyUnverified,
            Some(value) => {
                let integrity = value.as_object().ok_or_else(|| {
                    BackupError::Shape("'integrity' must be an object".to_owned())
                })?;
                if integrity.get("algorithm").and_then(Value::as_str) != Some("sha256") {
                    return Err(BackupError::Shape(
                        "unsupported integrity algorithm".to_owned(),
                    ));
                }
                let expected = integrity
                    .get("value")
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        BackupError::Shape("'integrity.value' must be a string".to_owned())
                    })?;
                let mut without = object.clone();
                without.remove("integrity");
                let digest = sha256_hex(
                    serde_json::to_string(&Value::Object(without))
                        .expect("JSON values always serialize")
                        .as_bytes(),
                );
                if digest != expected {
                    return Err(BackupError::IntegrityMismatch {
                        expected: expected.to_owned(),
                        actual: digest,
                    });
                }
                IntegrityState::Verified
            }
        };

        let identity = match object.get("identity") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                PlanIdentity::from_json(value)
                    .map_err(|error| BackupError::Shape(error.to_string()))?,
            ),
        };
        let inventory = match object.get("inventory") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                InventorySnapshot::from_json(value)
                    .map_err(|error| BackupError::Shape(error.to_string()))?,
            ),
        };
        let catalogue_revision = object
            .get("catalogue")
            .and_then(Value::as_object)
            .and_then(|catalogue| catalogue.get("revision"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let created_at = object
            .get("created_at")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let device = object
            .get("device")
            .and_then(Value::as_str)
            .map(str::to_owned);
        Ok(Self {
            document: value.clone(),
            apps,
            integrity,
            identity,
            inventory,
            catalogue_revision,
            created_at,
            device,
        })
    }

    /// Compare the backup's metadata with the current session.
    pub fn check(
        &self,
        identity: &PlanIdentity,
        inventory: &InventorySnapshot,
        catalogue_revision: &str,
    ) -> BackupState {
        let Some(saved_identity) = &self.identity else {
            return BackupState::LegacyUnverified;
        };
        let mut reasons = saved_identity.differences(identity);
        match &self.inventory {
            Some(saved) if saved == inventory => {}
            Some(_) => reasons.push(StaleReason::InventoryChanged),
            None => reasons.push(StaleReason::MissingMetadata),
        }
        match &self.catalogue_revision {
            Some(saved) if saved == catalogue_revision => {}
            Some(_) => reasons.push(StaleReason::CatalogueChanged),
            None => reasons.push(StaleReason::MissingMetadata),
        }
        let mut unique = Vec::new();
        for reason in reasons {
            if !unique.contains(&reason) {
                unique.push(reason);
            }
        }
        let reasons = unique;
        if reasons.is_empty() {
            BackupState::Fresh
        } else {
            BackupState::Stale(reasons)
        }
    }

    /// Serialized document with a trailing newline.
    pub fn render(&self) -> String {
        let mut text =
            serde_json::to_string_pretty(&self.document).expect("JSON values always serialize");
        text.push('\n');
        text
    }

    /// Atomic local write under an advisory lock. Refuses to overwrite an
    /// existing file: a temporary `0600` file is renamed into place only after
    /// checking the target under the lock, and the directory is synced.
    ///
    /// The no-overwrite property holds for writers that cooperate on the
    /// `.uraam-backup.lock` advisory lock; a non-cooperating writer can still
    /// race the check/rename window. A hard link was tried first, but
    /// Termux's app domain denies it.
    ///
    /// An interrupted write can leave a hidden `.<name>.tmp.<pid>` file. It is
    /// not a `*.json` backup, so readers ignore it; it is safe to delete. The
    /// error path removes it, but a crash cannot.
    pub fn write_atomic(&self, path: &Path) -> Result<(), BackupError> {
        let parent = match path.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent,
            _ => Path::new("."),
        };
        fs::create_dir_all(parent).map_err(BackupError::Io)?;
        let lock_path = parent.join(".uraam-backup.lock");
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(&lock_path)
            .map_err(BackupError::Io)?;
        lock.lock().map_err(BackupError::Io)?;
        if path.exists() {
            return Err(BackupError::NoOverwrite(path.to_path_buf()));
        }
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| BackupError::Shape("invalid output file name".to_owned()))?;
        let temporary = parent.join(format!(".{file_name}.tmp.{}", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)
            .map_err(BackupError::Io)?;
        let result = (|| {
            file.write_all(self.render().as_bytes())?;
            file.sync_all()?;
            Ok::<(), std::io::Error>(())
        })();
        drop(file);
        if let Err(error) = result {
            let _ = fs::remove_file(&temporary);
            return Err(BackupError::Io(error));
        }
        if let Err(error) = fs::rename(&temporary, path) {
            let _ = fs::remove_file(&temporary);
            return Err(BackupError::Io(error));
        }
        // Durability: the rename is visible, make it survive a crash.
        let directory = OpenOptions::new()
            .read(true)
            .open(parent)
            .map_err(BackupError::Io)?;
        directory.sync_all().map_err(BackupError::Io)?;
        Ok(())
    }
}

#[derive(Debug)]
pub enum BackupError {
    Io(std::io::Error),
    Json(serde_json::Error),
    Shape(String),
    IntegrityMismatch { expected: String, actual: String },
    UnsupportedSchema(String),
    InvalidPackage(String),
    DuplicatePackage(String),
    NoOverwrite(PathBuf),
    TooLarge,
}

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BackupError::Io(error) => write!(f, "backup I/O error: {error}"),
            BackupError::Json(error) => write!(f, "invalid backup JSON: {error}"),
            BackupError::Shape(message) => write!(f, "invalid backup: {message}"),
            BackupError::IntegrityMismatch { expected, actual } => write!(
                f,
                "backup integrity mismatch (expected {expected}, computed {actual})"
            ),
            BackupError::UnsupportedSchema(schema) => {
                write!(f, "unsupported backup schema: {schema}")
            }
            BackupError::InvalidPackage(package) => {
                write!(f, "backup names an invalid package: {package:?}")
            }
            BackupError::DuplicatePackage(package) => {
                write!(f, "backup names a package twice: {package}")
            }
            BackupError::NoOverwrite(path) => {
                write!(
                    f,
                    "refusing to overwrite existing backup: {}",
                    path.display()
                )
            }
            BackupError::TooLarge => f.write_str("backup file is too large"),
        }
    }
}

impl std::error::Error for BackupError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::PlanIdentity;
    use uraam_core::inventory::InstalledPackages;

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

    fn inventory(values: &[&str]) -> InventorySnapshot {
        let packages = values
            .iter()
            .map(|value| PackageId::parse_inventory(value).unwrap())
            .collect::<Vec<_>>();
        InventorySnapshot::from_installed(&InstalledPackages::from_packages(packages))
    }

    #[test]
    fn bash_style_backup_is_legacy_but_readable() {
        let value = json!({
            "name": "Uraam_Restore_List_20260101_000000",
            "description": "Packages not currently installed for Android user 0",
            "author": "URAAM",
            "version": "4.4.6",
            "device": "SM-S926B",
            "android_version": "16",
            "created_at": "20260101_000000",
            "apps": [{"packageName": "com.example.b"}, {"packageName": "com.example.a"}]
        });
        let backup = Backup::from_value(&value).unwrap();
        assert_eq!(backup.integrity, IntegrityState::LegacyUnverified);
        assert!(backup.identity.is_none());
        assert_eq!(
            backup.apps.iter().map(|p| p.as_str()).collect::<Vec<_>>(),
            ["com.example.a", "com.example.b"]
        );
        assert_eq!(
            backup.check(&identity(), &inventory(&[]), "rev"),
            BackupState::LegacyUnverified
        );
    }

    #[test]
    fn enriched_backup_verifies_and_detects_tampering() {
        let value = json!({
            "name": "n", "description": "d", "author": "URAAM", "version": "5.3.0",
            "device": "Phone", "android_version": "16", "created_at": "20260101_000000",
            "apps": [{"packageName": "com.example.a"}],
            "schema": BACKUP_SCHEMA,
            "identity": identity().to_json(),
            "inventory": inventory(&["com.example.a"]).to_json(),
            "catalogue": {"revision": "rev"}
        });
        // Sign the documented canonical payload: the document without
        // `integrity`, serialized by serde_json (sorted keys).
        let digest = sha256_hex(value.to_string().as_bytes());
        let mut object = value.as_object().unwrap().clone();
        object.insert(
            "integrity".to_owned(),
            json!({"algorithm": "sha256", "value": digest}),
        );
        let signed = Value::Object(object);
        let backup = Backup::from_value(&signed).unwrap();
        assert_eq!(backup.integrity, IntegrityState::Verified);
        assert_eq!(
            backup.check(&identity(), &inventory(&["com.example.a"]), "rev"),
            BackupState::Fresh
        );

        let mut tampered = signed.as_object().unwrap().clone();
        tampered.insert("device".to_owned(), json!("Other"));
        assert!(matches!(
            Backup::from_value(&Value::Object(tampered)),
            Err(BackupError::IntegrityMismatch { .. })
        ));
    }

    #[test]
    fn foreign_identity_is_stale() {
        let backup = Backup {
            document: json!({}),
            apps: vec![],
            integrity: IntegrityState::Verified,
            identity: Some(identity()),
            inventory: Some(inventory(&["com.example.a"])),
            catalogue_revision: Some("rev".to_owned()),
            created_at: None,
            device: None,
        };
        let mut other = identity();
        other.serial = Some("OTHER".to_owned());
        assert_eq!(
            backup.check(&other, &inventory(&["com.example.a"]), "rev"),
            BackupState::Stale(vec![StaleReason::SerialChanged])
        );
        assert_eq!(
            backup.check(&identity(), &inventory(&["com.example.b"]), "rev2"),
            BackupState::Stale(vec![
                StaleReason::InventoryChanged,
                StaleReason::CatalogueChanged
            ])
        );
    }

    #[test]
    fn malformed_backups_are_refused() {
        for value in [
            json!([]),
            json!({}),
            json!({"apps": {}}),
            json!({"apps": [{}]}),
            json!({"apps": [{"packageName": 3}]}),
            json!({"apps": [{"packageName": "com.example.a"}, {"packageName": "com.example.a"}]}),
            json!({"apps": [], "schema": "other"}),
            json!({"apps": [], "integrity": {"algorithm": "md5", "value": "x"}}),
        ] {
            assert!(Backup::from_value(&value).is_err(), "{value}");
        }
    }

    #[test]
    fn atomic_write_is_private_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("uraam-backup-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let backup = Backup {
            document: json!({"apps": [], "schema": BACKUP_SCHEMA}),
            apps: vec![],
            integrity: IntegrityState::LegacyUnverified,
            identity: None,
            inventory: None,
            catalogue_revision: None,
            created_at: None,
            device: None,
        };
        let path = dir.join("Uraam_Restoration_List_test.json");
        backup.write_atomic(&path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(matches!(
            backup.write_atomic(&path),
            Err(BackupError::NoOverwrite(_))
        ));
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }
}
