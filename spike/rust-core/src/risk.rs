//! Risk labels from the pinned UAD-NG catalogue.
//!
//! The catalogue has exactly four removal labels. Anything else - a missing
//! field, a non-string value, an unknown label, an absent package - is
//! [`RiskLevel::Unknown`], and both `Unsafe` and `Unknown` are blocked.
//!
//! Selectability is carried by [`SafeRisk`], which has no `Unsafe` or
//! `Unknown` variant and whose only conversion from [`RiskLevel`] is fallible.
//! A selectable package therefore cannot be built from a blocked label by
//! accident.

use serde_json::Value;

/// The four catalogue labels plus the fail-closed "we do not know" state.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum RiskLevel {
    Recommended,
    Advanced,
    Expert,
    Unsafe,
    Unknown,
}

impl RiskLevel {
    /// Interpret a catalogue `removal` field. Only exact strings count.
    pub fn from_removal(value: Option<&Value>) -> Self {
        match value.and_then(Value::as_str) {
            Some("Recommended") => RiskLevel::Recommended,
            Some("Advanced") => RiskLevel::Advanced,
            Some("Expert") => RiskLevel::Expert,
            Some("Unsafe") => RiskLevel::Unsafe,
            _ => RiskLevel::Unknown,
        }
    }

    /// Interpret a label as text (used by fixtures and the CLI).
    pub fn from_label(value: &str) -> Self {
        match value {
            "Recommended" => RiskLevel::Recommended,
            "Advanced" => RiskLevel::Advanced,
            "Expert" => RiskLevel::Expert,
            "Unsafe" => RiskLevel::Unsafe,
            _ => RiskLevel::Unknown,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            RiskLevel::Recommended => "Recommended",
            RiskLevel::Advanced => "Advanced",
            RiskLevel::Expert => "Expert",
            RiskLevel::Unsafe => "Unsafe",
            RiskLevel::Unknown => "Unknown",
        }
    }

    /// Whether the runtime may ever offer this entry for manual selection.
    pub const fn is_blocked(self) -> bool {
        matches!(self, RiskLevel::Unsafe | RiskLevel::Unknown)
    }

    /// The only way to turn a risk into a selectable one.
    pub const fn selectable(self) -> Result<SafeRisk, BlockReason> {
        match self {
            RiskLevel::Recommended => Ok(SafeRisk::Recommended),
            RiskLevel::Advanced => Ok(SafeRisk::Advanced),
            RiskLevel::Expert => Ok(SafeRisk::Expert),
            RiskLevel::Unsafe => Err(BlockReason::Unsafe),
            RiskLevel::Unknown => Err(BlockReason::Unknown),
        }
    }
}

/// Why a package is not selectable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockReason {
    Unsafe,
    Unknown,
}

impl BlockReason {
    pub const fn label(self) -> &'static str {
        match self {
            BlockReason::Unsafe => "UNSAFE",
            BlockReason::Unknown => "UNKNOWN",
        }
    }
}

/// A risk level that is allowed to be selected manually.
///
/// There is deliberately no `From<RiskLevel>`: a blocked label cannot be
/// turned into a selectable one without handling the error.
///
/// ```compile_fail
/// use uraam_core::risk::{RiskLevel, SafeRisk};
/// let _: SafeRisk = RiskLevel::Unsafe.into();
/// ```
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum SafeRisk {
    Recommended,
    Advanced,
    Expert,
}

impl SafeRisk {
    pub const fn as_risk(self) -> RiskLevel {
        match self {
            SafeRisk::Recommended => RiskLevel::Recommended,
            SafeRisk::Advanced => RiskLevel::Advanced,
            SafeRisk::Expert => RiskLevel::Expert,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            SafeRisk::Recommended => "Recommended",
            SafeRisk::Advanced => "Advanced",
            SafeRisk::Expert => "Expert",
        }
    }
}

impl TryFrom<RiskLevel> for SafeRisk {
    type Error = BlockReason;

    fn try_from(value: RiskLevel) -> Result<Self, Self::Error> {
        value.selectable()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalogue_values_map_exactly() {
        assert_eq!(
            RiskLevel::from_removal(Some(&json!("Recommended"))),
            RiskLevel::Recommended
        );
        assert_eq!(
            RiskLevel::from_removal(Some(&json!("Advanced"))),
            RiskLevel::Advanced
        );
        assert_eq!(
            RiskLevel::from_removal(Some(&json!("Expert"))),
            RiskLevel::Expert
        );
        assert_eq!(
            RiskLevel::from_removal(Some(&json!("Unsafe"))),
            RiskLevel::Unsafe
        );
    }

    #[test]
    fn everything_else_fails_closed_to_unknown() {
        for value in [
            None,
            Some(json!(null)),
            Some(json!("")),
            Some(json!("recommended")),
            Some(json!(" Recommended")),
            Some(json!(3)),
            Some(json!(["Recommended"])),
            Some(json!({"removal": "Recommended"})),
            Some(json!("Bogus")),
        ] {
            assert_eq!(RiskLevel::from_removal(value.as_ref()), RiskLevel::Unknown);
        }
    }

    #[test]
    fn unsafe_and_unknown_are_not_selectable() {
        for risk in [RiskLevel::Unsafe, RiskLevel::Unknown] {
            assert!(risk.is_blocked());
            assert!(SafeRisk::try_from(risk).is_err());
        }
        for risk in [
            RiskLevel::Recommended,
            RiskLevel::Advanced,
            RiskLevel::Expert,
        ] {
            assert!(!risk.is_blocked());
            assert!(SafeRisk::try_from(risk).is_ok());
        }
    }

    #[test]
    fn safe_risk_round_trips_to_its_label() {
        for risk in [
            RiskLevel::Recommended,
            RiskLevel::Advanced,
            RiskLevel::Expert,
        ] {
            let safe = SafeRisk::try_from(risk).expect("selectable");
            assert_eq!(safe.as_risk(), risk);
            assert_eq!(RiskLevel::from_label(safe.label()), risk);
        }
    }
}
