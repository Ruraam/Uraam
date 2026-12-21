//! The policy decisions the Bash engine makes around a debloat preview and
//! apply.
//!
//! Invariants carried by the types:
//!
//! * [`SelectablePackage`] has private fields and no public constructor. It
//!   can only be produced by [`classify`], after protection, installation and
//!   risk have all been checked, and its risk is a [`SafeRisk`], which has no
//!   `Unsafe` or `Unknown` variant.
//! * A missing catalogue is represented by `None`; every lookup then returns
//!   `Unknown`, which is blocked. Applying additionally requires a real
//!   [`Catalogue`] (see [`require_catalogue_for_apply`]).
//! * Protection takes precedence over every other verdict, exactly as in
//!   `uraam.sh` (the whitelist check runs before installation and risk).

use crate::catalogue::Catalogue;
use crate::inventory::InstalledPackages;
use crate::package::{PackageId, ProfileAddressableId};
use crate::protection::Protection;
use crate::risk::{BlockReason, RiskLevel, SafeRisk};

/// A package that passed every policy gate and may be offered for manual
/// selection. Fields are private on purpose; [`classify`] is the only
/// constructor.
///
/// ```compile_fail
/// use uraam_core::policy::SelectablePackage;
/// let _ = SelectablePackage {
///     package: unreachable!(),
///     risk: unreachable!(),
///     category: None,
///     description: None,
/// };
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectablePackage {
    package: ProfileAddressableId,
    risk: SafeRisk,
    category: Option<String>,
    description: Option<String>,
}

impl SelectablePackage {
    pub fn package(&self) -> &PackageId {
        self.package.package()
    }

    /// The profile-addressable identity behind this selection.
    pub fn addressable(&self) -> &ProfileAddressableId {
        &self.package
    }

    pub fn risk(&self) -> SafeRisk {
        self.risk
    }

    pub fn category(&self) -> Option<&str> {
        self.category.as_deref()
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }
}

/// The preview classification of one profile entry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PackageVerdict {
    /// On URAAM's safety whitelist or matching a safety pattern.
    Protected,
    /// Not installed for Android user 0.
    Missing,
    /// Installed but UAD says Unsafe or does not know it.
    Blocked(BlockReason),
    /// Installed and manually selectable with a safe risk label.
    Selectable(SelectablePackage),
}

impl PackageVerdict {
    pub fn is_selectable(&self) -> bool {
        matches!(self, PackageVerdict::Selectable(_))
    }

    pub fn label(&self) -> &'static str {
        match self {
            PackageVerdict::Protected => "PROTECTED",
            PackageVerdict::Missing => "NOT_INSTALLED",
            PackageVerdict::Blocked(BlockReason::Unsafe) => "BLOCKED_UNSAFE",
            PackageVerdict::Blocked(BlockReason::Unknown) => "BLOCKED_UNKNOWN",
            PackageVerdict::Selectable(_) => "SELECTABLE",
        }
    }
}

/// Classify one package exactly like the UAD risk review in `uraam.sh`.
pub fn classify(
    package: &PackageId,
    installed: &InstalledPackages,
    catalogue: Option<&Catalogue>,
    protection: Protection,
) -> PackageVerdict {
    if protection.is_protected(package.as_str()) {
        return PackageVerdict::Protected;
    }
    if !installed.contains(package) {
        return PackageVerdict::Missing;
    }
    let metadata = catalogue.and_then(|catalogue| catalogue.metadata(package.as_str()));
    let risk = metadata.map_or(RiskLevel::Unknown, |metadata| metadata.removal);
    match risk.selectable() {
        Ok(risk) => match ProfileAddressableId::try_from(package) {
            Ok(addressable) => PackageVerdict::Selectable(SelectablePackage {
                package: addressable,
                risk,
                category: metadata.and_then(|metadata| metadata.category.clone()),
                description: metadata.and_then(|metadata| metadata.description.clone()),
            }),
            // Reserved identity: the inventory may contain it, but no type
            // path leads from it to a selection.
            Err(_) => PackageVerdict::Protected,
        },
        Err(reason) => PackageVerdict::Blocked(reason),
    }
}

/// Why a previously selectable package is no longer eligible.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefusalReason {
    BecameProtected,
    NoLongerInstalled,
    RiskNoLongerSelectable { observed: RiskLevel },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Refusal {
    pub package: PackageId,
    pub reason: RefusalReason,
}

/// Result of re-checking a planned batch against fresh state.
///
/// `uraam.sh` compares the planned operation count with the number of still
/// eligible packages and refuses the whole batch on any mismatch. A change
/// between two *safe* risk labels is still eligible in the engine, so it is
/// not a refusal here either.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BatchRevalidation {
    planned: usize,
    eligible: usize,
    refusals: Vec<Refusal>,
}

impl BatchRevalidation {
    pub fn is_ready(&self) -> bool {
        self.planned == self.eligible
    }

    pub fn planned(&self) -> usize {
        self.planned
    }

    pub fn eligible(&self) -> usize {
        self.eligible
    }

    pub fn refusals(&self) -> &[Refusal] {
        &self.refusals
    }

    /// Turn the aggregate check into a fail-closed result.
    pub fn require_ready(&self) -> Result<(), &Self> {
        if self.is_ready() { Ok(()) } else { Err(self) }
    }
}

/// Re-check every selected package against a fresh inventory and catalogue.
pub fn revalidate_batch(
    selected: &[SelectablePackage],
    installed: &InstalledPackages,
    catalogue: Option<&Catalogue>,
    protection: Protection,
) -> BatchRevalidation {
    let mut refusals = Vec::new();
    let mut eligible = 0usize;
    for item in selected {
        let package = item.package();
        if protection.is_protected(package.as_str()) {
            refusals.push(Refusal {
                package: package.clone(),
                reason: RefusalReason::BecameProtected,
            });
            continue;
        }
        if !installed.contains(package) {
            refusals.push(Refusal {
                package: package.clone(),
                reason: RefusalReason::NoLongerInstalled,
            });
            continue;
        }
        let observed = catalogue.map_or(RiskLevel::Unknown, |catalogue| {
            catalogue.risk_for(package.as_str())
        });
        if observed.selectable().is_err() {
            refusals.push(Refusal {
                package: package.clone(),
                reason: RefusalReason::RiskNoLongerSelectable { observed },
            });
            continue;
        }
        eligible += 1;
    }
    BatchRevalidation {
        planned: selected.len(),
        eligible,
        refusals,
    }
}

/// Applying is only possible with a valid, non-empty catalogue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ApplyRefusal {
    CatalogueUnavailable,
}

pub fn require_catalogue_for_apply(
    catalogue: Option<&Catalogue>,
) -> Result<&Catalogue, ApplyRefusal> {
    catalogue.ok_or(ApplyRefusal::CatalogueUnavailable)
}

#[cfg(test)]
impl SelectablePackage {
    /// Test-only bypass used to exercise defense-in-depth branches that a
    /// correct policy can never produce.
    fn for_test(package: &str, risk: SafeRisk) -> Self {
        Self {
            package: ProfileAddressableId::try_from(
                PackageId::parse_profile(package).expect("test package id"),
            )
            .expect("profile-addressable test package"),
            risk,
            category: None,
            description: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalogue::Catalogue;
    use serde_json::json;

    fn id(value: &str) -> PackageId {
        PackageId::parse_profile(value).expect("test package id")
    }

    fn inventory(packages: &[&str]) -> InstalledPackages {
        InstalledPackages::from_packages(packages.iter().map(|p| id(p)))
    }

    fn catalogue() -> Catalogue {
        Catalogue::from_json(
            &json!({
                "com.example.rec": {"removal": "Recommended"},
                "com.example.adv": {"removal": "Advanced"},
                "com.example.exp": {"removal": "Expert"},
                "com.example.unsafe": {"removal": "Unsafe"},
                "com.example.weird": {"removal": "Bogus"},
            }),
            "rev",
        )
        .expect("catalogue")
    }

    fn selectable(package: &str) -> SelectablePackage {
        match classify(
            &id(package),
            &inventory(&[package]),
            Some(&catalogue()),
            Protection::URAAM,
        ) {
            PackageVerdict::Selectable(item) => item,
            other => panic!("expected selectable, got {other:?}"),
        }
    }

    #[test]
    fn protection_wins_even_when_the_package_is_missing() {
        let verdict = classify(
            &id("com.android.systemui"),
            &inventory(&[]),
            Some(&catalogue()),
            Protection::URAAM,
        );
        assert_eq!(verdict, PackageVerdict::Protected);
    }

    #[test]
    fn missing_packages_are_not_classified_by_risk() {
        let verdict = classify(
            &id("com.example.unsafe"),
            &inventory(&[]),
            Some(&catalogue()),
            Protection::URAAM,
        );
        assert_eq!(verdict, PackageVerdict::Missing);
    }

    #[test]
    fn unsafe_unknown_and_absent_are_blocked() {
        let catalogue = catalogue();
        let installed = inventory(&[
            "com.example.unsafe",
            "com.example.weird",
            "com.example.absent",
        ]);
        assert_eq!(
            classify(
                &id("com.example.unsafe"),
                &installed,
                Some(&catalogue),
                Protection::URAAM
            ),
            PackageVerdict::Blocked(BlockReason::Unsafe)
        );
        assert_eq!(
            classify(
                &id("com.example.weird"),
                &installed,
                Some(&catalogue),
                Protection::URAAM
            ),
            PackageVerdict::Blocked(BlockReason::Unknown)
        );
        assert_eq!(
            classify(
                &id("com.example.absent"),
                &installed,
                Some(&catalogue),
                Protection::URAAM
            ),
            PackageVerdict::Blocked(BlockReason::Unknown)
        );
    }

    #[test]
    fn single_segment_and_inventory_only_ids_are_never_selectable() {
        let catalogue = Catalogue::from_json(
            &json!({
                "android": {"removal": "Recommended"},
                "com.example.2foo": {"removal": "Recommended"},
                "unknownframework": {"removal": "Recommended"}
            }),
            "rev",
        )
        .unwrap();
        for package in ["android", "unknownframework", "com.example.2foo"] {
            let parsed = PackageId::parse_inventory(package).unwrap();
            let installed = InstalledPackages::from_packages([parsed.clone()]);
            let verdict = classify(&parsed, &installed, Some(&catalogue), Protection::URAAM);
            assert_eq!(verdict, PackageVerdict::Protected, "{package}");
            assert!(!verdict.is_selectable(), "{package}");
        }
    }

    #[test]
    fn no_catalogue_means_everything_unknown_is_blocked() {
        let installed = inventory(&["com.example.rec"]);
        assert_eq!(
            classify(&id("com.example.rec"), &installed, None, Protection::URAAM),
            PackageVerdict::Blocked(BlockReason::Unknown)
        );
    }

    #[test]
    fn only_safe_labels_produce_a_selectable_value() {
        for package in ["com.example.rec", "com.example.adv", "com.example.exp"] {
            let item = selectable(package);
            assert!(!item.risk().as_risk().is_blocked());
        }
        for package in ["com.example.unsafe", "com.example.weird"] {
            let verdict = classify(
                &id(package),
                &inventory(&[package]),
                Some(&catalogue()),
                Protection::URAAM,
            );
            assert!(!verdict.is_selectable(), "{package}");
        }
    }

    #[test]
    fn revalidation_accepts_a_still_safe_batch() {
        let selected = vec![selectable("com.example.rec"), selectable("com.example.exp")];
        let result = revalidate_batch(
            &selected,
            &inventory(&["com.example.rec", "com.example.exp"]),
            Some(&catalogue()),
            Protection::URAAM,
        );
        assert!(result.is_ready());
        assert_eq!(result.planned(), 2);
        assert_eq!(result.eligible(), 2);
        assert!(result.refusals().is_empty());
        assert!(result.require_ready().is_ok());
    }

    #[test]
    fn revalidation_refuses_protected_missing_and_blocked() {
        let selected = vec![
            // Defense in depth: a whitelist can only change between preview
            // and apply if policy is reconfigured, which the field cannot do
            // today, so build the value explicitly for this test.
            SelectablePackage::for_test("com.android.systemui", SafeRisk::Recommended),
            selectable("com.example.rec"),
            selectable("com.example.adv"),
            selectable("com.example.exp"),
        ];
        let result = revalidate_batch(
            &selected,
            &inventory(&["com.example.rec"]),
            Some(&catalogue()),
            Protection::URAAM,
        );
        assert!(!result.is_ready());
        assert_eq!(result.planned(), 4);
        assert_eq!(result.eligible(), 1);
        assert_eq!(result.refusals().len(), 3);
        assert!(result.require_ready().is_err());
    }

    #[test]
    fn a_change_between_safe_labels_is_still_eligible_like_the_engine() {
        let item = selectable("com.example.rec");
        let reclassified =
            Catalogue::from_json(&json!({"com.example.rec": {"removal": "Expert"}}), "rev2")
                .unwrap();
        let result = revalidate_batch(
            std::slice::from_ref(&item),
            &inventory(&["com.example.rec"]),
            Some(&reclassified),
            Protection::URAAM,
        );
        assert!(result.is_ready());
    }

    #[test]
    fn apply_requires_an_available_catalogue() {
        assert_eq!(
            require_catalogue_for_apply(None).map(|_| ()),
            Err(ApplyRefusal::CatalogueUnavailable)
        );
        let catalogue = catalogue();
        assert!(require_catalogue_for_apply(Some(&catalogue)).is_ok());
    }
}
