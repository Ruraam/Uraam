//! URAAM's built-in safety protection, ported from `uraam.sh`.
//!
//! The Bash engine has two layers: an exact whitelist (`SAFETY_WHITELIST`)
//! and six POSIX-ERE patterns (`SAFETY_PACKAGE_PATTERNS`). The patterns are
//! translated here into explicit predicates over dot-separated segments
//! instead of pulling in a regex engine. Each predicate carries the original
//! expression so the two can be reviewed side by side, and the differential
//! harness compares this module against the Bash oracle on a corpus.
//!
//! Inputs are expected to be package identifiers (no newline). `uraam.sh`
//! only calls `is_whitelisted` on identifiers that already passed a package
//! grammar, so the predicates do not model ERE's "`$` matches before a
//! trailing newline" corner.

/// The exact package names from `SAFETY_WHITELIST` in `uraam.sh`, in source
/// order. Keep this list byte-for-byte in sync with the engine.
pub const SAFETY_WHITELIST: &[&str] = &[
    "android",
    "com.android.systemui",
    "com.android.settings",
    "com.android.settings.intelligence",
    "com.android.keyguard",
    "com.android.wallpaper.livepicker",
    "com.android.packageinstaller",
    "com.android.permissioncontroller",
    "com.google.android.permissioncontroller",
    "com.google.android.packageinstaller",
    "com.android.phone",
    "com.android.server.telecom",
    "com.android.providers.telephony",
    "com.android.emergency",
    "com.android.providers.settings",
    "com.android.providers.media",
    "com.android.providers.downloads",
    "com.android.providers.contacts",
    "com.android.keychain",
    "com.android.certinstaller",
    "com.android.inputdevices",
    "com.google.android.gms",
    "com.google.android.gsf",
    "com.android.vending",
];

/// How a package name matched the protection rules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProtectionMatch {
    /// Exact entry in `SAFETY_WHITELIST`.
    Exact,
    /// One of `SAFETY_PACKAGE_PATTERNS`, by 1-based index.
    Pattern(usize),
    /// A single-segment framework identity: always reserved.
    Reserved,
    /// Not protected.
    None,
}

/// The protection policy. Currently fixed to URAAM's built-in rules, but a
/// value type so the policy core never reads global state.
#[derive(Clone, Copy, Debug, Default)]
pub struct Protection;

impl Protection {
    pub const URAAM: Protection = Protection;

    /// Same decision as `is_whitelisted` in `uraam.sh`.
    pub fn is_protected(self, package: &str) -> bool {
        self.classify(package) != ProtectionMatch::None
    }

    /// Diagnostic form that says *why* a package is protected.
    pub fn classify(self, package: &str) -> ProtectionMatch {
        if SAFETY_WHITELIST.contains(&package) {
            return ProtectionMatch::Exact;
        }
        if pattern_1_provider(package) {
            return ProtectionMatch::Pattern(1);
        }
        if pattern_2_telecom(package) {
            return ProtectionMatch::Pattern(2);
        }
        if pattern_3_core_ui(package) {
            return ProtectionMatch::Pattern(3);
        }
        if pattern_4_connectivity(package) {
            return ProtectionMatch::Pattern(4);
        }
        if pattern_5_overlay(package) {
            return ProtectionMatch::Pattern(5);
        }
        if pattern_6_knox(package) {
            return ProtectionMatch::Pattern(6);
        }
        if !package.contains('.') {
            return ProtectionMatch::Reserved;
        }
        ProtectionMatch::None
    }
}

fn segments(package: &str) -> impl Iterator<Item = &str> {
    package.split('.')
}

fn has_exact_segment(package: &str, names: &[&str]) -> bool {
    segments(package).any(|segment| names.contains(&segment))
}

fn starts_with_segment_and_boundary(package: &str, prefix: &str, names: &[&str]) -> bool {
    let Some(rest) = package.strip_prefix(prefix) else {
        return false;
    };
    names
        .iter()
        .any(|name| rest == *name || rest.starts_with(&format!("{name}.")))
}

/// `^com\.android\.providers\.(settings|telephony|media|downloads|contacts)(\.|$)`
fn pattern_1_provider(package: &str) -> bool {
    starts_with_segment_and_boundary(
        package,
        "com.android.providers.",
        &["settings", "telephony", "media", "downloads", "contacts"],
    )
}

/// `(^|\.)(telephony[^.]*|telecom|ims|imsservice|ril)(\.|$)`
fn pattern_2_telecom(package: &str) -> bool {
    segments(package).any(|segment| {
        segment.starts_with("telephony")
            || matches!(segment, "telecom" | "ims" | "imsservice" | "ril")
    })
}

/// `(^|\.)(setupwizard|permissioncontroller|packageinstaller|systemui|keyguard|emergency)(\.|$)`
fn pattern_3_core_ui(package: &str) -> bool {
    has_exact_segment(
        package,
        &[
            "setupwizard",
            "permissioncontroller",
            "packageinstaller",
            "systemui",
            "keyguard",
            "emergency",
        ],
    )
}

/// `(^|\.)(bluetooth|bluetoothagent|bluetoothservice|nfc)(\.|$)`
fn pattern_4_connectivity(package: &str) -> bool {
    has_exact_segment(
        package,
        &["bluetooth", "bluetoothagent", "bluetoothservice", "nfc"],
    )
}

/// `^com\.android\.(providers\.(settings|telephony)|server\.telecom|emergency|systemui|permissioncontroller).*overlay`
fn pattern_5_overlay(package: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "com.android.providers.settings",
        "com.android.providers.telephony",
        "com.android.server.telecom",
        "com.android.emergency",
        "com.android.systemui",
        "com.android.permissioncontroller",
    ];
    PREFIXES.iter().any(|prefix| {
        package
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.contains("overlay"))
    })
}

/// `^com\.samsung\.android\.knox\.(attestation|containercore|kpecore)(\.|$)`
fn pattern_6_knox(package: &str) -> bool {
    starts_with_segment_and_boundary(
        package,
        "com.samsung.android.knox.",
        &["attestation", "containercore", "kpecore"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_entries_are_protected() {
        for package in SAFETY_WHITELIST {
            assert_eq!(
                Protection::URAAM.classify(package),
                ProtectionMatch::Exact,
                "{package}"
            );
        }
        assert!(Protection::URAAM.is_protected("com.android.systemui"));
        assert!(Protection::URAAM.is_protected("android"));
    }

    #[test]
    fn single_segment_identities_are_reserved() {
        let p = Protection::URAAM;
        assert_eq!(p.classify("unknownframework"), ProtectionMatch::Reserved);
        assert!(p.is_protected("unknownframework"));
        assert_eq!(p.classify("android"), ProtectionMatch::Exact);
        assert_eq!(p.classify("com.example.app"), ProtectionMatch::None);
        assert!(!p.is_protected("com.example.app"));
    }

    #[test]
    fn provider_pattern_respects_the_boundary() {
        let p = Protection::URAAM;
        assert_eq!(
            p.classify("com.android.providers.settings"),
            ProtectionMatch::Exact
        );
        assert_eq!(
            p.classify("com.android.providers.settings.overlay"),
            ProtectionMatch::Pattern(1)
        );
        assert_eq!(
            p.classify("com.android.providers.media.module"),
            ProtectionMatch::Pattern(1)
        );
        assert_eq!(
            p.classify("com.android.providers.contactsX"),
            ProtectionMatch::None
        );
        assert_eq!(
            p.classify("com.android.providers.contacts2.foo"),
            ProtectionMatch::None
        );
        assert_eq!(
            p.classify("xcom.android.providers.media"),
            ProtectionMatch::None
        );
    }

    #[test]
    fn telecom_pattern_matches_whole_segments_and_telephony_prefixes() {
        let p = Protection::URAAM;
        assert!(p.is_protected("x.telephony"));
        assert!(p.is_protected("x.telephonyFoo.bar"));
        assert!(p.is_protected("x.telecom"));
        assert!(p.is_protected("x.ims.service"));
        assert!(p.is_protected("x.imsservice"));
        assert!(p.is_protected("x.ril"));
        assert!(!p.is_protected("x.xtelephony"));
        assert!(!p.is_protected("x.telecom2"));
        assert!(!p.is_protected("x.imsX"));
        // `telephony[^.]*` does match a whole segment that merely starts
        // with "telephony", including the single-segment string.
        assert!(p.is_protected("telephonyx"));
    }

    #[test]
    fn core_ui_and_connectivity_patterns_are_exact_segments() {
        let p = Protection::URAAM;
        for package in [
            "x.setupwizard",
            "x.permissioncontroller",
            "x.packageinstaller",
            "x.systemui",
            "x.keyguard",
            "x.emergency",
            "x.bluetooth",
            "x.bluetoothagent",
            "x.bluetoothservice",
            "x.nfc",
        ] {
            assert!(p.is_protected(package), "{package}");
        }
        for package in ["x.systemuix", "x.nfcx", "x.bluetooth2"] {
            assert!(!p.is_protected(package), "{package}");
        }
    }

    #[test]
    fn overlay_pattern_is_prefix_plus_contains() {
        let p = Protection::URAAM;
        assert!(p.is_protected("com.android.systemui.overlay"));
        assert!(p.is_protected("com.android.emergencyXoverlay"));
        assert!(p.is_protected("com.android.providers.telephony.foo.overlay.bar"));
        assert_eq!(p.classify("com.android.systemui"), ProtectionMatch::Exact);
        assert!(!p.is_protected("com.android.systemuiX"));
        assert!(!p.is_protected("com.android.other.overlay"));
    }

    #[test]
    fn knox_pattern_respects_the_boundary() {
        let p = Protection::URAAM;
        assert!(p.is_protected("com.samsung.android.knox.attestation"));
        assert!(p.is_protected("com.samsung.android.knox.kpecore.foo"));
        assert!(!p.is_protected("com.samsung.android.knox.attestationX"));
        assert!(!p.is_protected("com.samsung.android.knox2.attestation"));
    }
}
