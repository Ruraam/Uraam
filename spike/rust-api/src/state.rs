//! Precise package state from the read-only inventories.
//!
//! Presence in the *active* list is not enough: a package can be installed but
//! disabled, uninstalled for user 0 while still present in the full inventory,
//! or absent from the device entirely.

use uraam_core::inventory::InstalledPackages;
use uraam_core::package::PackageId;

/// The four states the apply chain distinguishes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageState {
    /// Installed and active for user 0.
    Active,
    /// Installed but disabled for user 0.
    Disabled,
    /// Still known to Package Manager but uninstalled for user 0.
    UninstalledForUser,
    /// Not in the full inventory: gone from the device.
    Absent,
}

impl PackageState {
    pub fn as_str(self) -> &'static str {
        match self {
            PackageState::Active => "ACTIVE",
            PackageState::Disabled => "DISABLED",
            PackageState::UninstalledForUser => "UNINSTALLED_FOR_USER",
            PackageState::Absent => "ABSENT",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ACTIVE" => Some(PackageState::Active),
            "DISABLED" => Some(PackageState::Disabled),
            "UNINSTALLED_FOR_USER" => Some(PackageState::UninstalledForUser),
            "ABSENT" => Some(PackageState::Absent),
            _ => None,
        }
    }
}

/// The three inventories needed to name a package state.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct DeviceInventoryState {
    /// `pm list packages -u --user 0`
    pub all: InstalledPackages,
    /// `pm list packages --user 0`
    pub active: InstalledPackages,
    /// `pm list packages -d --user 0`
    pub disabled: InstalledPackages,
}

impl DeviceInventoryState {
    pub fn package_state(&self, package: &PackageId) -> PackageState {
        if !self.all.contains(package) {
            PackageState::Absent
        } else if self.active.contains(package) {
            PackageState::Active
        } else if self.disabled.contains(package) {
            PackageState::Disabled
        } else {
            PackageState::UninstalledForUser
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(value: &str) -> PackageId {
        PackageId::parse_inventory(value).unwrap()
    }

    fn installed(values: &[&str]) -> InstalledPackages {
        InstalledPackages::from_packages(values.iter().map(|value| id(value)))
    }

    #[test]
    fn the_four_states_are_distinguished() {
        let state = DeviceInventoryState {
            all: installed(&[
                "com.example.active",
                "com.example.disabled",
                "com.example.uninstalled",
            ]),
            active: installed(&["com.example.active"]),
            disabled: installed(&["com.example.disabled"]),
        };
        assert_eq!(
            state.package_state(&id("com.example.active")),
            PackageState::Active
        );
        assert_eq!(
            state.package_state(&id("com.example.disabled")),
            PackageState::Disabled
        );
        assert_eq!(
            state.package_state(&id("com.example.uninstalled")),
            PackageState::UninstalledForUser
        );
        assert_eq!(
            state.package_state(&id("com.example.absent")),
            PackageState::Absent
        );
    }

    #[test]
    fn labels_round_trip() {
        for state in [
            PackageState::Active,
            PackageState::Disabled,
            PackageState::UninstalledForUser,
            PackageState::Absent,
        ] {
            assert_eq!(PackageState::parse(state.as_str()), Some(state));
        }
        assert_eq!(PackageState::parse("MAGIC"), None);
    }
}
