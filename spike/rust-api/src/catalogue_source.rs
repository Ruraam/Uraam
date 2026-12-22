//! Catalogue identity and substitution policy.
//!
//! A catalogue is pinned when its adjacent manifest carries the exact
//! SHA-256 of the catalogue file. A pinned catalogue is accepted. Anything
//! else is *unpinned*: it is refused unless the caller approves that exact
//! hash explicitly (`--allow-unpinned-catalogue <sha256>`), and its revision
//! is named from its content, never the bare `unknown` fallback. The hash is
//! always available to be reported and journaled.

use std::fs;
use std::path::Path;

use serde_json::{Value, json};

use uraam_core::catalogue::{Catalogue, CatalogueError};

use crate::sha256::sha256_hex;

/// The UAD catalogue is a few MiB; refuse an absurd file before parsing.
pub const MAX_CATALOGUE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct CatalogueSource {
    catalogue: Catalogue,
    sha256: String,
    revision: String,
    pinned: bool,
    approved: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CatalogueSourceError {
    Read(String),
    TooLarge,
    Invalid(String),
    /// The manifest pins a hash that the file does not have: a substitution.
    HashMismatch {
        expected: String,
        actual: String,
    },
    /// An approval was given for another hash: never silently ignored.
    ApprovalMismatch {
        approved: String,
        actual: String,
    },
    /// Unpinned and not approved.
    NotApproved {
        revision: String,
        sha256: String,
    },
}

impl std::fmt::Display for CatalogueSourceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CatalogueSourceError::Read(error) => write!(f, "cannot read catalogue: {error}"),
            CatalogueSourceError::TooLarge => {
                write!(f, "catalogue is larger than {MAX_CATALOGUE_BYTES} bytes")
            }
            CatalogueSourceError::Invalid(error) => write!(f, "invalid catalogue: {error}"),
            CatalogueSourceError::HashMismatch { expected, actual } => write!(
                f,
                "catalogue hash {actual} does not match the pinned manifest hash {expected}; refusing a substituted catalogue"
            ),
            CatalogueSourceError::ApprovalMismatch { approved, actual } => write!(
                f,
                "approved catalogue hash {approved} does not match the actual hash {actual}"
            ),
            CatalogueSourceError::NotApproved { revision, sha256 } => write!(
                f,
                "catalogue is not pinned by its manifest (revision {revision}, sha256 {sha256}); pass --allow-unpinned-catalogue {sha256} to approve exactly this catalogue"
            ),
        }
    }
}

impl std::error::Error for CatalogueSourceError {}

impl From<CatalogueError> for CatalogueSourceError {
    fn from(error: CatalogueError) -> Self {
        CatalogueSourceError::Invalid(error.to_string())
    }
}

impl CatalogueSource {
    /// Load a catalogue and enforce the substitution policy.
    ///
    /// `approval` is the exact SHA-256 the caller accepts for an unpinned
    /// catalogue. It is never a wildcard and never an environment variable.
    pub fn load(
        path: &Path,
        manifest: &Path,
        approval: Option<&str>,
    ) -> Result<Self, CatalogueSourceError> {
        let metadata =
            fs::metadata(path).map_err(|error| CatalogueSourceError::Read(error.to_string()))?;
        if metadata.len() > MAX_CATALOGUE_BYTES {
            return Err(CatalogueSourceError::TooLarge);
        }
        let bytes =
            fs::read(path).map_err(|error| CatalogueSourceError::Read(error.to_string()))?;
        if bytes.len() as u64 > MAX_CATALOGUE_BYTES {
            return Err(CatalogueSourceError::TooLarge);
        }
        let sha256 = sha256_hex(&bytes);
        let value: Value = serde_json::from_slice(&bytes)
            .map_err(|error| CatalogueSourceError::Invalid(error.to_string()))?;

        let manifest_value = read_manifest(manifest);
        let declared_revision = manifest_value
            .get("source_revision")
            .and_then(Value::as_str)
            .filter(|revision| !revision.is_empty() && *revision != "unknown");
        let declared_hash = manifest_value
            .get("catalogue_sha256")
            .and_then(Value::as_str)
            .filter(|hash| !hash.is_empty());

        let pinned = match declared_hash {
            Some(expected) if expected.eq_ignore_ascii_case(&sha256) => true,
            Some(expected) => {
                return Err(CatalogueSourceError::HashMismatch {
                    expected: expected.to_owned(),
                    actual: sha256,
                });
            }
            None => false,
        };

        let approved = match approval {
            Some(given) if given.eq_ignore_ascii_case(&sha256) => true,
            Some(given) => {
                return Err(CatalogueSourceError::ApprovalMismatch {
                    approved: given.to_owned(),
                    actual: sha256,
                });
            }
            None => false,
        };

        // A named revision is only trusted as a name when the content is
        // pinned; otherwise the revision is derived from the content so two
        // different catalogues can never share the `unknown` fallback.
        let revision = if pinned {
            declared_revision
                .map(str::to_owned)
                .unwrap_or_else(|| format!("sha256:{sha256}"))
        } else {
            format!("unpinned+sha256:{sha256}")
        };
        if !pinned && !approved {
            return Err(CatalogueSourceError::NotApproved { revision, sha256 });
        }

        let catalogue = Catalogue::from_json(&value, revision.clone())?;
        Ok(Self {
            catalogue,
            sha256,
            revision,
            pinned,
            approved,
        })
    }

    pub fn catalogue(&self) -> &Catalogue {
        &self.catalogue
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub fn pinned(&self) -> bool {
        self.pinned
    }

    pub fn approved(&self) -> bool {
        self.approved
    }

    pub fn to_json(&self) -> Value {
        json!({
            "revision": self.revision,
            "sha256": self.sha256,
            "pinned": self.pinned,
            "approved": self.approved,
        })
    }
}

fn read_manifest(manifest: &Path) -> Value {
    fs::read_to_string(manifest)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct TempDir(std::path::PathBuf);

    impl TempDir {
        fn new() -> Self {
            static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "uraam-catalogue-source-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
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

    fn write(
        dir: &Path,
        catalogue: &Value,
        manifest: &Value,
    ) -> (std::path::PathBuf, std::path::PathBuf) {
        let catalogue_path = dir.join("uad_lists.json");
        let manifest_path = dir.join("source.json");
        fs::write(&catalogue_path, catalogue.to_string()).unwrap();
        fs::write(&manifest_path, manifest.to_string()).unwrap();
        (catalogue_path, manifest_path)
    }

    fn catalogue() -> Value {
        json!({"com.example.a": {"removal": "Recommended"}})
    }

    fn hash_of(dir: &Path, value: &Value) -> String {
        let path = dir.join("probe.json");
        fs::write(&path, value.to_string()).unwrap();
        sha256_hex(&fs::read(&path).unwrap())
    }

    #[test]
    fn a_pinned_catalogue_is_accepted_and_named_by_its_revision() {
        let dir = TempDir::new();
        let hash = hash_of(dir.path(), &catalogue());
        let (catalogue_path, manifest_path) = write(
            dir.path(),
            &catalogue(),
            &json!({"source_revision": "abc123", "catalogue_sha256": hash}),
        );
        let source = CatalogueSource::load(&catalogue_path, &manifest_path, None).unwrap();
        assert!(source.pinned());
        assert!(!source.approved());
        assert_eq!(source.revision(), "abc123");
        assert_eq!(source.sha256(), hash);
        assert_eq!(source.to_json()["pinned"], true);
    }

    #[test]
    fn a_substituted_catalogue_is_refused_even_with_an_approval() {
        let dir = TempDir::new();
        let hash = hash_of(dir.path(), &catalogue());
        let (catalogue_path, manifest_path) = write(
            dir.path(),
            &json!({"com.example.a": {"removal": "Unsafe"}}),
            &json!({"source_revision": "abc123", "catalogue_sha256": hash}),
        );
        assert!(matches!(
            CatalogueSource::load(&catalogue_path, &manifest_path, Some(&hash)),
            Err(CatalogueSourceError::HashMismatch { .. })
        ));
    }

    #[test]
    fn an_unpinned_catalogue_is_refused_by_default() {
        let dir = TempDir::new();
        let (catalogue_path, manifest_path) = write(
            dir.path(),
            &catalogue(),
            &json!({"source_revision": "fixture"}),
        );
        let error = CatalogueSource::load(&catalogue_path, &manifest_path, None).unwrap_err();
        let hash = hash_of(dir.path(), &catalogue());
        assert_eq!(
            error,
            CatalogueSourceError::NotApproved {
                revision: format!("unpinned+sha256:{hash}"),
                sha256: hash.clone()
            }
        );
        // No manifest at all is the same refusal, never an `unknown` pass.
        assert!(matches!(
            CatalogueSource::load(&catalogue_path, &dir.path().join("missing.json"), None),
            Err(CatalogueSourceError::NotApproved { .. })
        ));
    }

    #[test]
    fn an_unpinned_catalogue_needs_the_exact_hash() {
        let dir = TempDir::new();
        let (catalogue_path, manifest_path) = write(
            dir.path(),
            &catalogue(),
            &json!({"source_revision": "fixture"}),
        );
        let hash = hash_of(dir.path(), &catalogue());
        assert!(matches!(
            CatalogueSource::load(&catalogue_path, &manifest_path, Some("00")),
            Err(CatalogueSourceError::ApprovalMismatch { .. })
        ));
        let source = CatalogueSource::load(&catalogue_path, &manifest_path, Some(&hash)).unwrap();
        assert!(!source.pinned());
        assert!(source.approved());
        assert_eq!(source.revision(), format!("unpinned+sha256:{hash}"));
    }

    #[test]
    fn two_unpinned_catalogues_never_share_a_revision() {
        let dir = TempDir::new();
        let hash = hash_of(dir.path(), &catalogue());
        let (catalogue_path, manifest_path) = write(
            dir.path(),
            &catalogue(),
            &json!({"source_revision": "unknown"}),
        );
        let first = CatalogueSource::load(&catalogue_path, &manifest_path, Some(&hash)).unwrap();
        let other = json!({"com.example.a": {"removal": "Advanced"}});
        let other_hash = hash_of(dir.path(), &other);
        let (other_path, other_manifest) =
            write(dir.path(), &other, &json!({"source_revision": "unknown"}));
        let second =
            CatalogueSource::load(&other_path, &other_manifest, Some(&other_hash)).unwrap();
        assert_ne!(first.revision(), second.revision());
        assert!(first.revision().starts_with("unpinned+sha256:"));
    }

    #[test]
    fn an_empty_catalogue_is_still_refused() {
        let dir = TempDir::new();
        let empty = json!({});
        let hash = hash_of(dir.path(), &empty);
        let (catalogue_path, manifest_path) = write(
            dir.path(),
            &empty,
            &json!({"source_revision": "abc", "catalogue_sha256": hash}),
        );
        assert!(matches!(
            CatalogueSource::load(&catalogue_path, &manifest_path, None),
            Err(CatalogueSourceError::Invalid(_))
        ));
    }
}
