//! Reversibility of a package removal, evaluated **before** any mutation.
//!
//! Being listed in `pm list packages -u` is never a proof: the APK code may
//! already be gone (a data app's code is deleted by a per-user uninstall of
//! the last user). The verdict names what is actually known:
//!
//! - [`Reversibility::Guaranteed`]: the code exists on a read-only partition,
//!   so it persists across a per-user uninstall. This names **APK code
//!   persistence only**: it is not an absolute guarantee that the restore
//!   succeeds, and it says nothing about application data;
//! - [`Reversibility::Conditional`]: the code exists on a writable partition,
//!   so the uninstall may delete it;
//! - [`Reversibility::Unavailable`]: no code path, a path that does not exist,
//!   an invalid path or a read error.
//!
//! `install-existing` only restores a package while its APK code survives the
//! uninstall.

use std::collections::BTreeMap;

use serde_json::{Value, json};

use uraam_core::package::PackageId;

use crate::package_info::{parse_apk_paths, parse_code_path};
use crate::transport::{DeviceCommand, Transport, TransportError, ValidatedAbsolutePath};

/// First path components that live on a read-only partition (AOSP and common
/// OEM layouts). Anything else is treated as writable.
const READ_ONLY_ROOTS: &[&str] = &[
    "system",
    "system_ext",
    "product",
    "vendor",
    "odm",
    "odm_dlkm",
    "vendor_dlkm",
    "apex",
    "cust",
    "my_product",
    "my_heytap",
    "my_stock",
    "my_bigball",
    "my_carrier",
    "my_company",
    "my_engineering",
    "my_manifest",
    "my_preload",
    "my_region",
    "my_special",
    "my_version",
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Reversibility {
    /// APK code persistence guaranteed: the code is on a read-only
    /// partition. Not a guarantee of restore success or data recovery.
    Guaranteed,
    /// Restoration conditional: the code exists on a writable partition.
    Conditional { reason: String },
    /// Restoration unavailable.
    Unavailable { reason: String },
}

impl Reversibility {
    pub fn status(&self) -> &'static str {
        match self {
            Reversibility::Guaranteed => "guaranteed",
            Reversibility::Conditional { .. } => "conditional",
            Reversibility::Unavailable { .. } => "unavailable",
        }
    }

    pub fn is_guaranteed(&self) -> bool {
        matches!(self, Reversibility::Guaranteed)
    }

    pub fn is_unavailable(&self) -> bool {
        matches!(self, Reversibility::Unavailable { .. })
    }

    pub fn to_json(&self) -> Value {
        match self {
            Reversibility::Guaranteed => json!({"status": "guaranteed"}),
            Reversibility::Conditional { reason } => {
                json!({"status": "conditional", "reason": reason})
            }
            Reversibility::Unavailable { reason } => {
                json!({"status": "unavailable", "reason": reason})
            }
        }
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        let reason = object
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        match object.get("status").and_then(Value::as_str)? {
            "guaranteed" => Some(Reversibility::Guaranteed),
            "conditional" => Some(Reversibility::Conditional { reason }),
            "unavailable" => Some(Reversibility::Unavailable { reason }),
            _ => None,
        }
    }
}

/// Where a plan gets its reversibility verdicts.
pub trait ReversibilitySource {
    fn evaluate(&self, package: &PackageId) -> Reversibility;
}

impl ReversibilitySource for BTreeMap<PackageId, Reversibility> {
    fn evaluate(&self, package: &PackageId) -> Reversibility {
        self.get(package)
            .cloned()
            .unwrap_or(Reversibility::Unavailable {
                reason: "NOT_EVALUATED".to_owned(),
            })
    }
}

/// Lazily reads and caches code availability for restore planning: only the
/// packages that would otherwise be restorable are probed.
pub struct DeviceCodeSource<'a> {
    transport: &'a dyn Transport,
    cache: std::cell::RefCell<BTreeMap<PackageId, Reversibility>>,
}

impl<'a> DeviceCodeSource<'a> {
    pub fn new(transport: &'a dyn Transport) -> Self {
        Self {
            transport,
            cache: std::cell::RefCell::new(BTreeMap::new()),
        }
    }
}

impl ReversibilitySource for DeviceCodeSource<'_> {
    fn evaluate(&self, package: &PackageId) -> Reversibility {
        if let Some(cached) = self.cache.borrow().get(package) {
            return cached.clone();
        }
        let verdict = read_for_restore(self.transport, package).unwrap_or_else(|error| {
            Reversibility::Unavailable {
                reason: format!("READ_FAILED: {error:?}"),
            }
        });
        self.cache
            .borrow_mut()
            .insert(package.clone(), verdict.clone());
        verdict
    }
}

/// Reads the verdict from the device for a package that is currently active
/// (before an uninstall).
pub struct DeviceReversibility<'a> {
    transport: &'a dyn Transport,
}

impl<'a> DeviceReversibility<'a> {
    pub fn new(transport: &'a dyn Transport) -> Self {
        Self { transport }
    }
}

impl ReversibilitySource for DeviceReversibility<'_> {
    fn evaluate(&self, package: &PackageId) -> Reversibility {
        match read_for_apply(self.transport, package) {
            Ok(verdict) => verdict,
            Err(error) => Reversibility::Unavailable {
                reason: format!("READ_FAILED: {error:?}"),
            },
        }
    }
}

/// Is `path` under a read-only mount point?
pub fn is_read_only(path: &str) -> bool {
    let root = path
        .strip_prefix('/')
        .and_then(|rest| rest.split('/').next())
        .unwrap_or("");
    READ_ONLY_ROOTS.contains(&root)
}

fn exists(transport: &dyn Transport, path: &str) -> Result<bool, TransportError> {
    let path = ValidatedAbsolutePath::parse(path).ok_or(TransportError::Unavailable)?;
    let output = transport.run(&DeviceCommand::path_exists(path))?;
    match output.status {
        0 => Ok(true),
        1 => Ok(false),
        _ => Err(TransportError::Unavailable),
    }
}

/// Classify code paths for a package that is active now (apply planning).
///
/// An empty path list, a path that does not exist, an invalid path or a read
/// error is `Unavailable`; every existing path on a read-only partition is
/// `Guaranteed`; otherwise `Conditional`.
pub fn read_for_apply(
    transport: &dyn Transport,
    package: &PackageId,
) -> Result<Reversibility, TransportError> {
    let output = transport.run(&DeviceCommand::package_paths(package.clone()))?;
    if output.status != 0 {
        return Err(TransportError::Unavailable);
    }
    let paths = parse_apk_paths(&output.stdout);
    if paths.is_empty() {
        return Ok(Reversibility::Unavailable {
            reason: "NO_APK_PATH".to_owned(),
        });
    }
    for path in &paths {
        if !exists(transport, path)? {
            return Ok(Reversibility::Unavailable {
                reason: "APK_MISSING".to_owned(),
            });
        }
    }
    if paths.iter().all(|path| is_read_only(path)) {
        return Ok(Reversibility::Guaranteed);
    }
    Ok(Reversibility::Conditional {
        reason: "WRITABLE_APK".to_owned(),
    })
}

/// Classify code availability for a package that is uninstalled for user 0
/// (restore planning): the code path comes from `dumpsys package`, which keeps
/// the record even when the APK is gone, and its existence is checked.
pub fn read_for_restore(
    transport: &dyn Transport,
    package: &PackageId,
) -> Result<Reversibility, TransportError> {
    let output = transport.run(&DeviceCommand::package_dump(package.clone()))?;
    if output.status != 0 {
        return Err(TransportError::Unavailable);
    }
    let Some(code_path) = parse_code_path(&output.stdout) else {
        return Ok(Reversibility::Unavailable {
            reason: "NO_CODE_PATH".to_owned(),
        });
    };
    if ValidatedAbsolutePath::parse(&code_path).is_none() {
        return Ok(Reversibility::Unavailable {
            reason: "INVALID_CODE_PATH".to_owned(),
        });
    }
    if !exists(transport, &code_path)? {
        return Ok(Reversibility::Unavailable {
            reason: "APK_MISSING".to_owned(),
        });
    }
    if is_read_only(&code_path) {
        return Ok(Reversibility::Guaranteed);
    }
    Ok(Reversibility::Conditional {
        reason: "WRITABLE_APK".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits::CommandOutput;
    use crate::transport::Backend;

    /// A transport that answers only read commands from a map.
    struct Mock {
        responses: BTreeMap<String, CommandOutput>,
    }

    impl Mock {
        fn new(responses: &[(&str, i32, &str)]) -> Self {
            Self {
                responses: responses
                    .iter()
                    .map(|(key, status, stdout)| {
                        (
                            (*key).to_owned(),
                            CommandOutput {
                                status: *status,
                                stdout: (*stdout).to_owned(),
                            },
                        )
                    })
                    .collect(),
            }
        }
    }

    impl Transport for Mock {
        fn engine_version(&self) -> &str {
            "5.3.0"
        }

        fn backend(&self) -> Option<&Backend> {
            None
        }

        fn run(&self, command: &DeviceCommand) -> Result<CommandOutput, TransportError> {
            let DeviceCommand::Read(read) = command else {
                panic!("the mock must never receive a mutation");
            };
            self.responses
                .get(&read.fixture_key())
                .cloned()
                .ok_or(TransportError::Unavailable)
        }
    }

    fn package() -> PackageId {
        PackageId::parse_inventory("com.example.a").unwrap()
    }

    #[test]
    fn split_apks_are_all_required() {
        let paths = "package:/system/app/A/A.apk\npackage:/system/app/A/split.apk\n";
        let transport = Mock::new(&[
            ("pm path --user 0 com.example.a", 0, paths),
            ("test -e /system/app/A/A.apk", 0, ""),
            ("test -e /system/app/A/split.apk", 0, ""),
        ]);
        assert_eq!(
            read_for_apply(&transport, &package()),
            Ok(Reversibility::Guaranteed)
        );
        let transport = Mock::new(&[
            ("pm path --user 0 com.example.a", 0, paths),
            ("test -e /system/app/A/A.apk", 0, ""),
            ("test -e /system/app/A/split.apk", 1, ""),
        ]);
        assert_eq!(
            read_for_apply(&transport, &package()),
            Ok(Reversibility::Unavailable {
                reason: "APK_MISSING".to_owned()
            })
        );
    }

    #[test]
    fn data_apk_is_conditional_and_empty_is_unavailable() {
        let transport = Mock::new(&[
            (
                "pm path --user 0 com.example.a",
                0,
                "package:/data/app/x/base.apk\n",
            ),
            ("test -e /data/app/x/base.apk", 0, ""),
        ]);
        assert_eq!(
            read_for_apply(&transport, &package()),
            Ok(Reversibility::Conditional {
                reason: "WRITABLE_APK".to_owned()
            })
        );
        let transport = Mock::new(&[("pm path --user 0 com.example.a", 0, "")]);
        assert_eq!(
            read_for_apply(&transport, &package()),
            Ok(Reversibility::Unavailable {
                reason: "NO_APK_PATH".to_owned()
            })
        );
    }

    #[test]
    fn a_read_error_is_never_a_guarantee() {
        // The existence probe fails with a status that is neither 0 nor 1.
        let transport = Mock::new(&[
            (
                "pm path --user 0 com.example.a",
                0,
                "package:/system/app/A/A.apk\n",
            ),
            ("test -e /system/app/A/A.apk", 2, ""),
        ]);
        assert_eq!(
            read_for_apply(&transport, &package()),
            Err(TransportError::Unavailable)
        );
        // The pm path command itself fails.
        let transport = Mock::new(&[("pm path --user 0 com.example.a", 1, "")]);
        assert_eq!(
            read_for_apply(&transport, &package()),
            Err(TransportError::Unavailable)
        );
    }

    #[test]
    fn restore_code_path_is_read_from_the_dump_and_checked() {
        let dump = "Package [com.example.a]:\n  codePath=/system/priv-app/A/A.apk\n";
        let transport = Mock::new(&[
            ("dumpsys package com.example.a", 0, dump),
            ("test -e /system/priv-app/A/A.apk", 0, ""),
        ]);
        assert_eq!(
            read_for_restore(&transport, &package()),
            Ok(Reversibility::Guaranteed)
        );

        // The dump keeps a stale code path: existence decides.
        let transport = Mock::new(&[
            ("dumpsys package com.example.a", 0, dump),
            ("test -e /system/priv-app/A/A.apk", 1, ""),
        ]);
        assert_eq!(
            read_for_restore(&transport, &package()),
            Ok(Reversibility::Unavailable {
                reason: "APK_MISSING".to_owned()
            })
        );

        let transport = Mock::new(&[("dumpsys package com.example.a", 0, "Package [a]:\n")]);
        assert_eq!(
            read_for_restore(&transport, &package()),
            Ok(Reversibility::Unavailable {
                reason: "NO_CODE_PATH".to_owned()
            })
        );
    }

    #[test]
    fn read_only_partitions_are_named_by_their_first_component() {
        for path in [
            "/system/priv-app/Foo/Foo.apk",
            "/system_ext/app/Bar/Bar.apk",
            "/product/app/Baz/Baz.apk",
            "/vendor/app/Qux/Qux.apk",
            "/apex/com.android.foo/foo.apk",
        ] {
            assert!(is_read_only(path), "{path}");
        }
        for path in [
            "/data/app/~~abc/com.example/base.apk",
            "/mnt/expand/xyz/app/base.apk",
            "/sdcard/Download/base.apk",
            "relative.apk",
        ] {
            assert!(!is_read_only(path), "{path}");
        }
    }

    #[test]
    fn verdicts_round_trip_through_json() {
        for verdict in [
            Reversibility::Guaranteed,
            Reversibility::Conditional {
                reason: "WRITABLE_APK".to_owned(),
            },
            Reversibility::Unavailable {
                reason: "APK_MISSING".to_owned(),
            },
        ] {
            assert_eq!(Reversibility::from_json(&verdict.to_json()), Some(verdict));
        }
        assert_eq!(Reversibility::from_json(&json!({"status": "magic"})), None);
    }

    #[test]
    fn a_map_source_is_fail_closed_for_an_unknown_package() {
        let package = PackageId::parse_inventory("com.example.a").unwrap();
        let empty = BTreeMap::new();
        assert!(empty.evaluate(&package).is_unavailable());
        let mut map = BTreeMap::new();
        map.insert(package.clone(), Reversibility::Guaranteed);
        assert!(map.evaluate(&package).is_guaranteed());
    }
}
