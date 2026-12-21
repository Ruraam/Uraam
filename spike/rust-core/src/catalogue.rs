//! The pinned UAD-NG catalogue, loaded offline.
//!
//! Two views exist because URAAM itself has two:
//!
//! * [`Catalogue`] mirrors the *runtime* lookup in `uraam.sh`
//!   (`uad_metadata_for_package`): a flat top-level object keyed by package
//!   name, with `removal`, `list` and `description` fields. Missing or
//!   malformed fields are `Unknown`/`Unlisted`.
//! * [`package_records`] mirrors the *offline validator* in
//!   `scripts/validate-debloat-json.py`: it walks any JSON shape and records
//!   every object that names a package and has a `removal` or `list` field.
//!
//! The revision is read from `Configs/uad/source.json`; it is metadata, never
//! a reason to touch the network.
//!
//! Ordering caveat: `serde_json` maps are sorted, while Python dicts keep
//! insertion order. For a catalogue that names the same package twice in
//! different object positions, "last record wins" can differ. The bundled
//! catalogue has no duplicate top-level keys, and profiles are validated
//! against the bundled data; the differential report records this limit.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::risk::RiskLevel;

/// What the runtime needs to know about one catalogue entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageMetadata {
    pub removal: RiskLevel,
    pub category: Option<String>,
    pub description: Option<String>,
}

impl PackageMetadata {
    fn from_value(value: &Value) -> Self {
        let object = value.as_object();
        Self {
            removal: RiskLevel::from_removal(object.and_then(|o| o.get("removal"))),
            category: object
                .and_then(|o| o.get("list"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            description: object
                .and_then(|o| o.get("description"))
                .and_then(Value::as_str)
                .map(str::to_owned),
        }
    }
}

/// A non-empty UAD-NG catalogue. The field is private: an empty catalogue is
/// not a valid value, because the runtime refuses to apply with one.
#[derive(Clone, Debug)]
pub struct Catalogue {
    revision: String,
    entries: BTreeMap<String, PackageMetadata>,
}

impl Catalogue {
    /// Load the catalogue and its pinned revision from disk.
    pub fn load(uad_file: &Path, manifest: &Path) -> Result<Self, CatalogueError> {
        let text = fs::read_to_string(uad_file).map_err(CatalogueError::Io)?;
        let value: Value = serde_json::from_str(&text).map_err(CatalogueError::Json)?;
        Self::from_json(&value, revision_from_manifest(manifest))
    }

    /// Build from an already-parsed JSON value.
    pub fn from_json(value: &Value, revision: impl Into<String>) -> Result<Self, CatalogueError> {
        let object = value.as_object().ok_or(CatalogueError::NotAnObject)?;
        if object.is_empty() {
            return Err(CatalogueError::Empty);
        }
        let entries = object
            .iter()
            .map(|(package, metadata)| (package.clone(), PackageMetadata::from_value(metadata)))
            .collect();
        Ok(Self {
            revision: revision.into(),
            entries,
        })
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn metadata(&self, package: &str) -> Option<&PackageMetadata> {
        self.entries.get(package)
    }

    /// Runtime risk for a package: absent or malformed means `Unknown`.
    pub fn risk_for(&self, package: &str) -> RiskLevel {
        self.metadata(package)
            .map_or(RiskLevel::Unknown, |metadata| metadata.removal)
    }
}

#[derive(Debug)]
pub enum CatalogueError {
    Io(std::io::Error),
    Json(serde_json::Error),
    NotAnObject,
    Empty,
}

impl fmt::Display for CatalogueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CatalogueError::Io(error) => write!(f, "cannot read catalogue: {error}"),
            CatalogueError::Json(error) => write!(f, "invalid catalogue JSON: {error}"),
            CatalogueError::NotAnObject => f.write_str("catalogue top level must be an object"),
            CatalogueError::Empty => f.write_str("catalogue contains no package records"),
        }
    }
}

impl std::error::Error for CatalogueError {}

/// Read the single pinned revision, exactly like the Python validator:
/// any problem yields `"unknown"` rather than a fallback URL or network call.
pub fn revision_from_manifest(manifest: &Path) -> String {
    let Ok(text) = fs::read_to_string(manifest) else {
        return "unknown".to_owned();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return "unknown".to_owned();
    };
    value
        .get("source_revision")
        .and_then(Value::as_str)
        .filter(|revision| !revision.is_empty())
        .unwrap_or("unknown")
        .to_owned()
}

/// Faithful port of `package_records` from the Python validator.
///
/// Python truthiness is modelled explicitly: an empty string, zero, false,
/// null, empty array or empty object does not win the `or` chain.
pub fn package_records(data: &Value) -> BTreeMap<String, Value> {
    let mut records = BTreeMap::new();
    visit_records(data, None, &mut records);
    records
}

fn visit_records(node: &Value, key_hint: Option<&str>, records: &mut BTreeMap<String, Value>) {
    match node {
        Value::Object(object) => {
            // Python: `pkgName or pkg_name or id or package or key_hint`.
            // The first truthy value wins even if it is not a string; there is
            // no fallback to key_hint once a truthy non-string was found.
            let candidate = ["packageName", "package_name", "id", "package"]
                .iter()
                .filter_map(|key| object.get(*key))
                .find(|value| python_truthy(value));
            let package = match candidate {
                Some(value) => value.as_str().map(str::to_owned),
                None => key_hint.map(str::to_owned),
            };

            if let Some(package) = package
                && (object.contains_key("removal") || object.contains_key("list"))
            {
                records.insert(package, node.clone());
                return;
            }
            for (key, value) in object {
                visit_records(value, Some(key), records);
            }
        }
        Value::Array(items) => {
            for item in items {
                visit_records(item, None, records);
            }
        }
        _ => {}
    }
}

fn python_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(value) => *value,
        Value::Number(number) => number.as_f64().is_some_and(|value| value != 0.0),
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

/// Convenience for callers that only need the pinned revision path.
pub fn manifest_path_for(root: &Path) -> PathBuf {
    root.join("Configs").join("uad").join("source.json")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn flat_catalogue_exposes_risk_and_metadata() {
        let value = json!({
            "com.example.a": {"removal": "Recommended", "list": "Oem", "description": "A"},
            "com.example.b": {"removal": "Unsafe"},
            "com.example.c": {"list": "Misc"},
            "com.example.d": "not an object"
        });
        let catalogue = Catalogue::from_json(&value, "rev1").expect("catalogue");
        assert_eq!(catalogue.len(), 4);
        assert_eq!(catalogue.revision(), "rev1");
        assert_eq!(catalogue.risk_for("com.example.a"), RiskLevel::Recommended);
        assert_eq!(catalogue.risk_for("com.example.b"), RiskLevel::Unsafe);
        assert_eq!(catalogue.risk_for("com.example.c"), RiskLevel::Unknown);
        assert_eq!(catalogue.risk_for("com.example.d"), RiskLevel::Unknown);
        assert_eq!(
            catalogue.risk_for("com.example.missing"),
            RiskLevel::Unknown
        );
        assert_eq!(
            catalogue
                .metadata("com.example.a")
                .unwrap()
                .category
                .as_deref(),
            Some("Oem")
        );
    }

    #[test]
    fn empty_or_non_object_catalogue_is_rejected() {
        assert!(matches!(
            Catalogue::from_json(&json!({}), "r"),
            Err(CatalogueError::Empty)
        ));
        assert!(matches!(
            Catalogue::from_json(&json!([]), "r"),
            Err(CatalogueError::NotAnObject)
        ));
        assert!(matches!(
            Catalogue::from_json(&json!(null), "r"),
            Err(CatalogueError::NotAnObject)
        ));
    }

    #[test]
    fn records_walk_nested_layouts_like_the_python_validator() {
        // `outer` names a package but has no removal/list, so it is not a
        // record and the walk continues into its children - exactly like the
        // Python validator. A node that *is* a record stops the walk.
        let value = json!({
            "outer": {
                "packageName": "com.example.named",
                "nested": [
                    {"id": "com.example.id", "list": "Oem"},
                    {"package": "com.example.pkg", "removal": null}
                ]
            },
            "record": {
                "packageName": "com.example.record",
                "removal": "Advanced",
                "ignored_child": {"id": "com.example.ignored", "removal": "Unsafe"}
            },
            "com.example.keyed": {"removal": "Recommended"}
        });
        let records = package_records(&value);
        // `outer` names a package but is not a record, so it is not stored.
        assert!(!records.contains_key("com.example.named"));
        assert!(records.contains_key("com.example.id"));
        assert!(records.contains_key("com.example.pkg"));
        assert!(records.contains_key("com.example.keyed"));
        assert!(records.contains_key("com.example.record"));
        // Children of a record are not visited (the Python `else` branch).
        assert!(!records.contains_key("com.example.ignored"));
    }

    #[test]
    fn records_require_a_removal_or_list_field() {
        let records =
            package_records(&json!({"com.example.x": {"description": "no policy field"}}));
        assert!(records.is_empty());
    }

    #[test]
    fn falsy_package_names_fall_through_to_the_key_hint() {
        let records = package_records(&json!({
            "com.example.hint": {"packageName": "", "removal": "Recommended"}
        }));
        assert!(records.contains_key("com.example.hint"));
    }

    #[test]
    fn duplicate_records_in_arrays_are_last_wins() {
        let records = package_records(&json!([
            {"packageName": "com.example.a", "removal": "Recommended"},
            {"packageName": "com.example.a", "removal": "Unsafe"}
        ]));
        assert_eq!(records["com.example.a"]["removal"], json!("Unsafe"));
    }

    #[test]
    fn manifest_revision_falls_back_to_unknown() {
        let dir = std::env::temp_dir().join(format!("uraam-cat-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let missing = dir.join("missing.json");
        assert_eq!(revision_from_manifest(&missing), "unknown");
        let bad = dir.join("bad.json");
        fs::write(&bad, "{").unwrap();
        assert_eq!(revision_from_manifest(&bad), "unknown");
        let empty = dir.join("empty.json");
        fs::write(&empty, r#"{"source_revision": ""}"#).unwrap();
        assert_eq!(revision_from_manifest(&empty), "unknown");
        let good = dir.join("good.json");
        fs::write(&good, r#"{"source_revision": "abc123"}"#).unwrap();
        assert_eq!(revision_from_manifest(&good), "abc123");
        fs::remove_dir_all(&dir).unwrap();
    }
}
