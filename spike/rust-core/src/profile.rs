//! Offline profile validator, ported from
//! `scripts/validate-debloat-json.py`.
//!
//! The Python validator is the compatibility target: same file selection,
//! same structural checks, same package grammar, same Safe-* catalogue
//! constraints, and the same summary text. Differences are limited to the
//! wording of underlying I/O and JSON-parser errors; the differential harness
//! compares verdicts, error counts and error categories on real and
//! adversarial inputs.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::Value;

use crate::catalogue::{package_records, revision_from_manifest};
use crate::package::PackageId;

/// Filesystem layout used by the validator. The Python script derives these
/// from its own location; the Rust CLI can point them at a fixture root.
#[derive(Clone, Debug)]
pub struct ValidatorPaths {
    pub root: PathBuf,
    pub config_dir: PathBuf,
    pub uad_file: PathBuf,
    pub manifest: PathBuf,
}

impl ValidatorPaths {
    pub fn for_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            config_dir: root.join("Configs").join("debloat"),
            uad_file: root.join("Configs").join("uad").join("uad_lists.json"),
            manifest: root.join("Configs").join("uad").join("source.json"),
            root,
        }
    }
}

/// Result of a validator run. `errors` empty means success.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidationOutcome {
    pub errors: Vec<String>,
    pub validated: usize,
    pub safe_profiles: usize,
    pub revision: String,
}

impl ValidationOutcome {
    pub fn is_success(&self) -> bool {
        self.errors.is_empty()
    }

    /// The exact summary the Python validator prints on success.
    pub fn summary(&self) -> String {
        format!(
            "Validated {} selected JSON profiles offline; {} Safe profiles checked against bundled UAD-NG revision {}.",
            self.validated, self.safe_profiles, self.revision
        )
    }
}

/// A failure before any profile could be inspected.
#[derive(Debug)]
pub enum ValidatorError {
    ConfigDirMissing(PathBuf),
    Catalogue(String),
    NoCatalogueRecords,
}

impl fmt::Display for ValidatorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValidatorError::ConfigDirMissing(path) => {
                write!(
                    f,
                    "ERROR: configuration directory not found: {}",
                    path.display()
                )
            }
            ValidatorError::Catalogue(message) => {
                write!(f, "ERROR: cannot load bundled UAD-NG database: {message}")
            }
            ValidatorError::NoCatalogueRecords => {
                f.write_str("ERROR: no package records recognized in UAD-NG database")
            }
        }
    }
}

impl std::error::Error for ValidatorError {}

/// Validate the requested profiles (or every `*.json` profile when none are
/// requested).
pub fn validate(
    paths: &ValidatorPaths,
    requested: &[PathBuf],
) -> Result<ValidationOutcome, ValidatorError> {
    if !paths.config_dir.is_dir() {
        return Err(ValidatorError::ConfigDirMissing(paths.config_dir.clone()));
    }

    let catalogue_text = fs::read_to_string(&paths.uad_file)
        .map_err(|error| ValidatorError::Catalogue(error.to_string()))?;
    let catalogue_value: Value = serde_json::from_str(&catalogue_text)
        .map_err(|error| ValidatorError::Catalogue(error.to_string()))?;
    let records = package_records(&catalogue_value);
    if records.is_empty() {
        return Err(ValidatorError::NoCatalogueRecords);
    }
    let revision = revision_from_manifest(&paths.manifest);

    let mut errors: Vec<String> = Vec::new();
    let mut json_files: BTreeSet<PathBuf> = BTreeSet::new();

    if requested.is_empty() {
        if let Ok(entries) = fs::read_dir(&paths.config_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                // Python's glob("*.json") never matches a leading dot.
                let hidden = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with('.'));
                if !hidden && has_json_suffix(&path) {
                    json_files.insert(path);
                }
            }
        }
    } else {
        let config_resolved = paths
            .config_dir
            .canonicalize()
            .unwrap_or_else(|_| lexical_normalize(&absolute(&paths.config_dir)));
        for item in requested {
            let path = if item.is_absolute() {
                item.clone()
            } else {
                paths.root.join(item)
            };
            let resolved = resolve_like_python(&path);
            if !resolved.starts_with(&config_resolved) {
                errors.push(format!(
                    "{}: path is outside {}",
                    item.display(),
                    paths.config_dir.display()
                ));
                continue;
            }
            if has_json_suffix(&path) && path.is_file() {
                json_files.insert(path);
            } else {
                errors.push(format!("{}: JSON file does not exist", item.display()));
            }
        }
    }

    if json_files.is_empty() {
        if errors.is_empty() {
            return Ok(ValidationOutcome {
                errors,
                validated: 0,
                safe_profiles: 0,
                revision,
            });
        }
        return Ok(ValidationOutcome {
            errors,
            validated: 0,
            safe_profiles: 0,
            revision,
        });
    }

    for path in &json_files {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => {
                errors.push(format!("{name}: invalid JSON: {error}"));
                continue;
            }
        };
        let value: Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(error) => {
                errors.push(format!("{name}: invalid JSON: {error}"));
                continue;
            }
        };
        let Some(config) = value.as_object() else {
            errors.push(format!("{name}: top-level JSON value must be an object"));
            continue;
        };

        for field in ["name", "description", "author", "version"] {
            let valid = config
                .get(field)
                .and_then(Value::as_str)
                .is_some_and(|value| !strip_python_whitespace(value).is_empty());
            if !valid {
                errors.push(format!("{name}: '{field}' must be a non-empty string"));
            }
        }

        let Some(apps) = config.get("apps").and_then(Value::as_array) else {
            errors.push(format!("{name}: 'apps' must be an array"));
            continue;
        };

        let is_safe_profile = name.starts_with("Safe-");
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for (index, app) in apps.iter().enumerate() {
            let location = format!("{name}: apps[{index}]");
            let Some(app) = app.as_object() else {
                errors.push(format!("{location} must be an object"));
                continue;
            };
            let package_value = app.get("packageName");
            let Some(package) = package_value
                .and_then(Value::as_str)
                .filter(|package| !strip_python_whitespace(package).is_empty())
            else {
                errors.push(format!("{location}.packageName must be a non-empty string"));
                continue;
            };
            if PackageId::parse_profile(package).is_err() {
                errors.push(format!(
                    "{location}.packageName is not a valid Android package ID: {}",
                    python_repr(package_value.unwrap_or(&Value::Null))
                ));
                continue;
            }
            if !seen.insert(package.to_owned()) {
                errors.push(format!("{name}: duplicate package ID '{package}'"));
            }

            // Only files explicitly named Safe-* are constrained by UAD.
            if is_safe_profile {
                match records.get(package) {
                    None => errors.push(format!(
                        "{name}: '{package}' is absent from pinned UAD-NG data"
                    )),
                    Some(metadata) => {
                        let removal = metadata.get("removal");
                        if removal.and_then(Value::as_str) != Some("Recommended") {
                            errors.push(format!(
                                "{name}: '{package}' has UAD removal={}, expected 'Recommended'",
                                removal.map_or_else(|| "None".to_owned(), python_repr)
                            ));
                        }
                    }
                }
            }
        }
    }

    Ok(ValidationOutcome {
        safe_profiles: json_files
            .iter()
            .filter(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().starts_with("Safe-"))
                    .unwrap_or(false)
            })
            .count(),
        validated: json_files.len(),
        errors,
        revision,
    })
}

fn has_json_suffix(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(path)
    }
}

/// Approximate `Path.resolve()` (strict=False): canonicalize the longest
/// existing ancestor, then normalize the rest lexically.
fn resolve_like_python(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    let absolute = absolute(path);
    let mut ancestor = absolute.as_path();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !ancestor.exists() {
        match ancestor.file_name() {
            Some(name) => {
                tail.push(name.to_owned());
                match ancestor.parent() {
                    Some(parent) => ancestor = parent,
                    None => break,
                }
            }
            None => break,
        }
    }
    let mut result = ancestor
        .canonicalize()
        .unwrap_or_else(|_| ancestor.to_path_buf());
    for part in tail.iter().rev() {
        result.push(part);
    }
    lexical_normalize(&result)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other.as_os_str()),
        }
    }
    result
}

/// Python's `str.strip()` whitespace set: Unicode whitespace plus the four
/// ASCII separators that Rust's `char::is_whitespace` does not include.
pub fn strip_python_whitespace(value: &str) -> &str {
    value.trim_matches(is_python_whitespace)
}

fn is_python_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

/// Best-effort Python `repr` for validator diagnostics. Verdicts never
/// depend on this text.
pub fn python_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".to_owned(),
        Value::Bool(true) => "True".to_owned(),
        Value::Bool(false) => "False".to_owned(),
        Value::Number(number) => number.to_string(),
        Value::String(string) => python_str_repr(string),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(python_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(object) => format!(
            "{{{}}}",
            object
                .iter()
                .map(|(key, value)| format!("{}: {}", python_str_repr(key), python_repr(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn python_str_repr(value: &str) -> String {
    let quote = if value.contains('\'') && !value.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(value.len() + 2);
    out.push(quote);
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if is_python_non_printable(c) => {
                let code = c as u32;
                if code <= 0xff {
                    out.push_str(&format!("\\x{code:02x}"));
                } else if code <= 0xffff {
                    out.push_str(&format!("\\u{code:04x}"));
                } else {
                    out.push_str(&format!("\\U{code:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn is_python_non_printable(c: char) -> bool {
    if c == ' ' {
        return false;
    }
    c.is_control()
        || matches!(c,
            '\u{00a0}' | '\u{1680}' | '\u{2000}'..='\u{200f}' | '\u{2028}' | '\u{2029}'
            | '\u{202f}' | '\u{205f}' | '\u{2060}'..='\u{2064}' | '\u{3000}' | '\u{feff}')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "uraam-core-validator-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(path.join("Configs/debloat")).unwrap();
            fs::create_dir_all(path.join("Configs/uad")).unwrap();
            fs::write(
                path.join("Configs/uad/uad_lists.json"),
                r#"{
                    "com.example.recommended": {"removal": "Recommended", "list": "Oem"},
                    "com.example.reclassified": {"removal": "Advanced", "list": "Oem"}
                }"#,
            )
            .unwrap();
            fs::write(
                path.join("Configs/uad/source.json"),
                r#"{"source_revision": "deadbeefcafebabe"}"#,
            )
            .unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn write(&self, name: &str, content: &str) {
            fs::write(self.0.join("Configs/debloat").join(name), content).unwrap();
        }

        fn profile(&self, _name: &str, packages: &[&str]) -> String {
            let apps: Vec<String> = packages
                .iter()
                .map(|package| format!(r#"{{"packageName": "{package}"}}"#))
                .collect();
            format!(
                r#"{{"name": "t", "description": "d", "author": "a", "version": "1", "apps": [{}]}}"#,
                apps.join(",")
            )
        }

        fn run(&self, requested: &[PathBuf]) -> ValidationOutcome {
            validate(&ValidatorPaths::for_root(self.path()), requested).expect("validator run")
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn valid_profiles_pass_with_the_python_summary() {
        let root = TestRoot::new();
        root.write(
            "Safe-Test.json",
            &root.profile("Safe-Test.json", &["com.example.recommended"]),
        );
        root.write(
            "Other.json",
            &root.profile("Other.json", &["com.example.absent"]),
        );
        let outcome = root.run(&[]);
        assert!(outcome.is_success(), "{:?}", outcome.errors);
        assert_eq!(outcome.validated, 2);
        assert_eq!(outcome.safe_profiles, 1);
        assert_eq!(
            outcome.summary(),
            "Validated 2 selected JSON profiles offline; 1 Safe profiles checked against bundled UAD-NG revision deadbeefcafebabe."
        );
    }

    #[test]
    fn reclassified_safe_package_fails() {
        let root = TestRoot::new();
        root.write(
            "Safe-Test.json",
            &root.profile("Safe-Test.json", &["com.example.reclassified"]),
        );
        let outcome = root.run(&[]);
        assert!(!outcome.is_success());
        assert!(outcome.errors[0].contains("expected 'Recommended'"));
    }

    #[test]
    fn absent_safe_package_fails_but_absent_non_safe_passes() {
        let root = TestRoot::new();
        root.write(
            "Safe-Test.json",
            &root.profile("Safe-Test.json", &["com.example.unknown"]),
        );
        assert!(!root.run(&[]).is_success());

        let root = TestRoot::new();
        root.write(
            "Other.json",
            &root.profile("Other.json", &["com.example.unknown"]),
        );
        assert!(root.run(&[]).is_success());
    }

    #[test]
    fn invalid_package_identifier_is_rejected() {
        let root = TestRoot::new();
        root.write(
            "Safe-Test.json",
            &root.profile("Safe-Test.json", &["not a package id"]),
        );
        let outcome = root.run(&[]);
        assert!(!outcome.is_success());
        assert!(outcome.errors[0].contains("not a valid Android package ID"));
    }

    #[test]
    fn digit_leading_segment_is_rejected_by_the_profile_grammar() {
        let root = TestRoot::new();
        root.write(
            "Other.json",
            &root.profile("Other.json", &["com.example.2foo"]),
        );
        assert!(!root.run(&[]).is_success());
    }

    #[test]
    fn duplicate_package_ids_are_reported_once() {
        let root = TestRoot::new();
        root.write(
            "Other.json",
            &root.profile(
                "Other.json",
                &["com.example.recommended", "com.example.recommended"],
            ),
        );
        let outcome = root.run(&[]);
        assert_eq!(outcome.errors.len(), 1);
        assert!(outcome.errors[0].contains("duplicate package ID"));
    }

    #[test]
    fn invalid_json_and_top_level_shape_are_reported() {
        let root = TestRoot::new();
        root.write("Broken.json", "{");
        root.write("Array.json", "[]");
        let outcome = root.run(&[]);
        assert_eq!(outcome.errors.len(), 2);
        assert!(outcome.errors.iter().any(|e| e.contains("invalid JSON")));
        assert!(
            outcome
                .errors
                .iter()
                .any(|e| e.contains("must be an object"))
        );
    }

    #[test]
    fn missing_metadata_and_apps_are_reported() {
        let root = TestRoot::new();
        root.write("Empty.json", "{}");
        let outcome = root.run(&[]);
        // Four metadata fields plus apps.
        assert_eq!(outcome.errors.len(), 5);
        assert!(
            outcome
                .errors
                .iter()
                .any(|e| e.contains("'apps' must be an array"))
        );
    }

    #[test]
    fn whitespace_only_metadata_is_rejected() {
        let root = TestRoot::new();
        root.write(
            "Space.json",
            r#"{"name": " ", "description": "\u001c", "author": "a", "version": "1", "apps": []}"#,
        );
        let outcome = root.run(&[]);
        assert_eq!(outcome.errors.len(), 2, "{:?}", outcome.errors);
    }

    #[test]
    fn requested_profile_outside_config_dir_is_rejected() {
        let root = TestRoot::new();
        let outside = root.path().join("outside.json");
        fs::write(&outside, "{}").unwrap();
        let outcome = root.run(&[outside]);
        assert!(!outcome.is_success());
        assert!(outcome.errors[0].contains("path is outside"));
    }

    #[test]
    fn requested_missing_or_non_json_file_is_rejected() {
        let root = TestRoot::new();
        let outcome = root.run(&[PathBuf::from("Configs/debloat/nope.json")]);
        assert!(!outcome.is_success());
        assert!(outcome.errors[0].contains("JSON file does not exist"));

        let root = TestRoot::new();
        root.write("notes.txt", "{}");
        let outcome = root.run(&[PathBuf::from("Configs/debloat/notes.txt")]);
        assert!(!outcome.is_success());
    }

    #[test]
    fn no_profiles_is_a_success_with_no_summary() {
        let root = TestRoot::new();
        let outcome = root.run(&[]);
        assert!(outcome.is_success());
        assert_eq!(outcome.validated, 0);
        assert_eq!(
            outcome.summary(),
            "Validated 0 selected JSON profiles offline; 0 Safe profiles checked against bundled UAD-NG revision deadbeefcafebabe."
        );
    }

    #[test]
    fn empty_catalogue_is_a_setup_error() {
        let root = TestRoot::new();
        fs::write(root.path().join("Configs/uad/uad_lists.json"), "{}").unwrap();
        assert!(matches!(
            validate(&ValidatorPaths::for_root(root.path()), &[]),
            Err(ValidatorError::NoCatalogueRecords)
        ));
    }

    #[test]
    fn missing_catalogue_is_a_setup_error() {
        let root = TestRoot::new();
        fs::remove_file(root.path().join("Configs/uad/uad_lists.json")).unwrap();
        assert!(matches!(
            validate(&ValidatorPaths::for_root(root.path()), &[]),
            Err(ValidatorError::Catalogue(_))
        ));
    }

    #[test]
    fn python_whitespace_includes_the_ascii_separators() {
        assert!(strip_python_whitespace("\u{1c}\u{1d}\u{1e}\u{1f}").is_empty());
        assert!(strip_python_whitespace("\u{a0}\u{3000}").is_empty());
        assert_eq!(strip_python_whitespace(" x "), "x");
    }

    #[test]
    fn python_repr_covers_the_diagnostic_values() {
        assert_eq!(python_repr(&Value::Null), "None");
        assert_eq!(python_repr(&serde_json::json!("a'b")), "\"a'b\"");
        assert_eq!(python_repr(&serde_json::json!("a\nb")), "'a\\nb'");
        assert_eq!(python_repr(&serde_json::json!(3)), "3");
    }
}
