//! Port of `load_packages_from_json` from `uraam.sh`.
//!
//! The engine accepts a JSON object with an `apps` array, an object with a
//! `packages` array, a bare array, or a single string/object, then extracts
//! package identifiers with jq. Duplicates collapse (`sort -u`) and the
//! profile is refused if no valid identifier remains. jq's `//` operator is
//! modelled exactly: it falls through only on `null` and `false`, not on an
//! empty string.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::package::PackageId;

/// Package identifiers in the same sorted order as the engine's `sort -u`.
pub fn load_profile_packages(path: &Path) -> Result<Vec<PackageId>, ProfileLoadError> {
    let text = fs::read_to_string(path).map_err(ProfileLoadError::Io)?;
    let value: Value = serde_json::from_str(&text).map_err(ProfileLoadError::Json)?;
    let mut packages = BTreeSet::new();

    if let Value::Object(object) = &value {
        if let Some(apps) = object.get("apps").and_then(Value::as_array) {
            for item in apps {
                extract(item, &mut packages);
            }
            return finish(packages);
        }
        if let Some(list) = object.get("packages").and_then(Value::as_array) {
            for item in list {
                extract(item, &mut packages);
            }
            return finish(packages);
        }
    }
    if let Value::Array(items) = &value {
        for item in items {
            extract(item, &mut packages);
        }
        return finish(packages);
    }
    extract(&value, &mut packages);
    finish(packages)
}

fn finish(packages: BTreeSet<PackageId>) -> Result<Vec<PackageId>, ProfileLoadError> {
    if packages.is_empty() {
        Err(ProfileLoadError::NoValidPackageIds)
    } else {
        Ok(packages.into_iter().collect())
    }
}

fn extract(node: &Value, packages: &mut BTreeSet<PackageId>) {
    match node {
        Value::String(value) => {
            if let Ok(package) = PackageId::parse_profile(value) {
                packages.insert(package);
            }
        }
        Value::Object(object) => {
            // jq: (.packageName // .package // .id // empty)
            let candidate = ["packageName", "package", "id"]
                .iter()
                .filter_map(|key| object.get(*key))
                .find(|value| !value.is_null() && **value != Value::Bool(false));
            if let Some(Value::String(value)) = candidate
                && let Ok(package) = PackageId::parse_profile(value)
            {
                packages.insert(package);
            }
        }
        Value::Array(items) => {
            for item in items {
                extract(item, packages);
            }
        }
        _ => {}
    }
}

#[derive(Debug)]
pub enum ProfileLoadError {
    Io(std::io::Error),
    Json(serde_json::Error),
    NoValidPackageIds,
}

impl fmt::Display for ProfileLoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProfileLoadError::Io(error) => write!(f, "cannot read profile: {error}"),
            ProfileLoadError::Json(error) => write!(f, "invalid profile JSON: {error}"),
            ProfileLoadError::NoValidPackageIds => {
                f.write_str("no valid Android package IDs found in profile")
            }
        }
    }
}

impl std::error::Error for ProfileLoadError {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn extract_all(value: Value) -> Vec<String> {
        let mut packages = BTreeSet::new();
        match &value {
            Value::Object(object) if object.get("apps").is_some_and(Value::is_array) => {
                for item in object["apps"].as_array().unwrap() {
                    extract(item, &mut packages);
                }
            }
            Value::Object(object) if object.get("packages").is_some_and(Value::is_array) => {
                for item in object["packages"].as_array().unwrap() {
                    extract(item, &mut packages);
                }
            }
            Value::Array(items) => {
                for item in items {
                    extract(item, &mut packages);
                }
            }
            other => extract(other, &mut packages),
        }
        packages
            .into_iter()
            .map(|p| p.as_str().to_owned())
            .collect()
    }

    #[test]
    fn apps_objects_and_strings_are_extracted_and_deduplicated() {
        let value = json!({"apps": [
            {"packageName": "com.example.b"},
            {"package": "com.example.a"},
            {"id": "com.example.b"},
            "com.example.c",
            {"packageName": "bad id"},
            {"packageName": 7}
        ]});
        assert_eq!(
            extract_all(value),
            ["com.example.a", "com.example.b", "com.example.c"]
        );
    }

    #[test]
    fn jq_slash_slash_does_not_fall_through_an_empty_string() {
        // jq keeps "" (only null/false fall through), then the grammar test
        // rejects it; .package must not be consulted.
        let value = json!({"apps": [{"packageName": "", "package": "com.example.a"}]});
        assert!(extract_all(value).is_empty());
        // null does fall through.
        let value = json!({"apps": [{"packageName": null, "package": "com.example.a"}]});
        assert_eq!(extract_all(value), ["com.example.a"]);
        // false falls through; a number does not, and fails the type test.
        let value = json!({"apps": [{"packageName": false, "package": "com.example.a"}]});
        assert_eq!(extract_all(value), ["com.example.a"]);
        let value = json!({"apps": [{"packageName": 7, "package": "com.example.a"}]});
        assert!(extract_all(value).is_empty());
    }

    #[test]
    fn packages_array_and_bare_array_are_supported() {
        assert_eq!(
            extract_all(json!({"packages": ["com.example.a"]})),
            ["com.example.a"]
        );
        assert_eq!(
            extract_all(json!(["com.example.a", {"id": "com.example.b"}])),
            ["com.example.a", "com.example.b"]
        );
    }

    #[test]
    fn single_segment_identity_is_not_a_profile_package() {
        let mut packages = BTreeSet::new();
        extract(&json!({"packageName": "android"}), &mut packages);
        assert!(packages.is_empty());
        extract(&json!({"packageName": "com.example.app"}), &mut packages);
        assert_eq!(packages.len(), 1);
    }

    #[test]
    fn empty_or_invalid_input_has_no_packages() {
        let mut packages = BTreeSet::new();
        extract(&json!({"foo": 1}), &mut packages);
        assert!(packages.is_empty());
    }

    #[test]
    fn real_profile_files_load_like_the_engine() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Configs/debloat");
        let mut loaded = 0;
        let mut empty = Vec::new();
        for entry in fs::read_dir(root).unwrap().flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            match load_profile_packages(&path) {
                Ok(packages) => {
                    assert!(!packages.is_empty(), "{}", path.display());
                    loaded += 1;
                }
                Err(ProfileLoadError::NoValidPackageIds) => empty.push(path),
                Err(error) => panic!("{}: {error}", path.display()),
            }
        }
        assert_eq!(loaded + empty.len(), 31, "expected the 31 bundled profiles");
        // Safe-TCL-AndroidTV.json has an empty apps array: the *engine*
        // refuses it, while the Python validator accepts the empty array.
        // This crate ports the engine and does not "fix" the profile.
        assert_eq!(empty.len(), 1);
        assert!(empty[0].ends_with("Safe-TCL-AndroidTV.json"));
    }
}
