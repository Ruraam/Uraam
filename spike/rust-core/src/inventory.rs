//! Fail-closed parsing of `pm list packages` output.
//!
//! `device_package_list` in `uraam.sh` refuses the *whole* inventory if any
//! non-blank line is malformed, and refuses an empty result unless the caller
//! explicitly allows it. That rule is the reason a truncated transport reply
//! cannot silently become an empty device inventory.

use std::collections::BTreeSet;
use std::fmt;

use crate::package::{PackageGrammar, PackageId};

/// A validated, de-duplicated set of installed package identifiers.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct InstalledPackages(BTreeSet<PackageId>);

impl InstalledPackages {
    /// Parse raw `pm list packages` output (`package:<id>` lines).
    ///
    /// * `\r` is removed everywhere, as `tr -d '\r'` does in the engine.
    /// * Blank/whitespace-only lines are ignored (awk `NF == 0`).
    /// * Any other line that is not exactly `package:` + a valid inventory
    ///   identifier rejects the entire input.
    /// * No packages at all is an error unless `allow_empty`.
    pub fn parse_pm_output(raw: &str, allow_empty: bool) -> Result<Self, InventoryError> {
        let mut packages = BTreeSet::new();
        let cleaned: String = raw.chars().filter(|c| *c != '\r').collect();
        for line in cleaned.split('\n') {
            if line.trim().is_empty() {
                continue;
            }
            let Some(identifier) = line.strip_prefix("package:") else {
                return Err(InventoryError::MalformedLine(line.to_owned()));
            };
            match PackageId::parse(identifier, PackageGrammar::Inventory) {
                Ok(package) => {
                    packages.insert(package);
                }
                Err(_) => return Err(InventoryError::MalformedLine(line.to_owned())),
            }
        }
        if packages.is_empty() && !allow_empty {
            return Err(InventoryError::Empty);
        }
        Ok(Self(packages))
    }

    /// Build from already-validated identifiers (used by policy tests).
    pub fn from_packages<I: IntoIterator<Item = PackageId>>(packages: I) -> Self {
        Self(packages.into_iter().collect())
    }

    pub fn contains(&self, package: &PackageId) -> bool {
        self.0.contains(package)
    }

    /// Sorted, de-duplicated package identifiers (the engine's `sort -u`).
    pub fn iter(&self) -> impl Iterator<Item = &PackageId> {
        self.0.iter()
    }

    /// The same inventory without one package (simulation and journal state).
    pub fn without(mut self, package: &PackageId) -> Self {
        self.0.remove(package);
        self
    }

    /// The same inventory with one package (simulation and journal state).
    pub fn with(mut self, package: PackageId) -> Self {
        self.0.insert(package);
        self
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InventoryError {
    Empty,
    MalformedLine(String),
}

impl fmt::Display for InventoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InventoryError::Empty => {
                f.write_str("Android returned an empty package inventory; refusing to continue")
            }
            InventoryError::MalformedLine(line) => write!(
                f,
                "Android returned an incomplete or malformed package inventory line: {line:?}"
            ),
        }
    }
}

impl std::error::Error for InventoryError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_deduplicates_normal_output() {
        let inventory = InstalledPackages::parse_pm_output(
            "package:com.example.a\npackage:com.example.b\npackage:com.example.a\n",
            false,
        )
        .expect("inventory");
        assert_eq!(inventory.len(), 2);
        assert!(inventory.contains(&PackageId::parse_inventory("com.example.a").unwrap()));
    }

    #[test]
    fn tolerates_crlf_and_blank_lines_only() {
        let inventory =
            InstalledPackages::parse_pm_output("\r\npackage:com.example.a\r\n  \n", false)
                .expect("inventory");
        assert_eq!(inventory.len(), 1);
    }

    #[test]
    fn one_bad_line_rejects_everything() {
        for raw in [
            "package:com.example.a\npackage:not a package\n",
            "package:com.example.a\ngarbage\n",
            "package:com.example.a\npackage:com..b\n",
            " package:com.example.a\n",
            "package:com.example.a\npackage:\n",
        ] {
            assert!(
                matches!(
                    InstalledPackages::parse_pm_output(raw, false),
                    Err(InventoryError::MalformedLine(_))
                ),
                "{raw:?}"
            );
        }
    }

    #[test]
    fn empty_is_refused_unless_explicitly_allowed() {
        assert_eq!(
            InstalledPackages::parse_pm_output("", false),
            Err(InventoryError::Empty)
        );
        assert!(
            InstalledPackages::parse_pm_output("", true)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn iterator_is_sorted_and_deduplicated() {
        let inventory =
            InstalledPackages::parse_pm_output("package:z.a\npackage:a.b\npackage:z.a\n", false)
                .unwrap();
        let names: Vec<&str> = inventory.iter().map(|p| p.as_str()).collect();
        assert_eq!(names, ["a.b", "z.a"]);
    }

    #[test]
    fn inventory_grammar_accepts_digit_leading_later_segments() {
        let inventory =
            InstalledPackages::parse_pm_output("package:com.example.2foo\n", false).unwrap();
        assert_eq!(inventory.len(), 1);
    }
}
