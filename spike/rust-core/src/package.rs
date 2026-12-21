//! Android package identifiers, with the two grammars URAAM already uses.
//!
//! URAAM is not consistent about this grammar, and the difference is
//! deliberate here rather than hidden:
//!
//! * [`PackageGrammar::Profile`] is the grammar of `load_packages_from_json`
//!   in `uraam.sh` and of the offline profile validator:
//!   `^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$`
//! * [`PackageGrammar::Api`] is the grammar of `package-info:` in
//!   `uraam-api.sh`: `^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+$`
//! * [`PackageGrammar::Inventory`] is the grammar of `pm list packages`
//!   output: `^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)*$` - a real Android
//!   inventory contains framework identities such as `android`.
//!
//! The inventory grammar accepts segments that start with a digit; the
//! profile grammar does not. Keeping them as separate constructors means a
//! caller cannot accidentally use the looser device grammar to validate a
//! profile.

use std::fmt;

/// Which URAAM grammar an identifier is being checked against.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageGrammar {
    /// Profile/JSON grammar (strict segment start, at least one dot).
    Profile,
    /// `package-info:` API grammar (at least one dot, later segments may
    /// start with a digit).
    Api,
    /// Device inventory grammar: zero or more dotted segments, because real
    /// Android inventories contain framework identities such as `android`.
    Inventory,
}

impl PackageGrammar {
    /// The textual grammar, useful for reports and error messages.
    pub const fn as_str(self) -> &'static str {
        match self {
            PackageGrammar::Profile => r"^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$",
            PackageGrammar::Api => r"^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+$",
            PackageGrammar::Inventory => r"^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)*$",
        }
    }
}

/// A package identifier that has passed one of the two URAAM grammars.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct PackageId(String);

impl PackageId {
    /// Parse with the strict profile grammar.
    pub fn parse_profile(value: &str) -> Result<Self, PackageIdError> {
        Self::parse(value, PackageGrammar::Profile)
    }

    /// Parse with the `package-info:` API grammar.
    pub fn parse_api(value: &str) -> Result<Self, PackageIdError> {
        Self::parse(value, PackageGrammar::Api)
    }

    /// Parse with the device-inventory grammar.
    pub fn parse_inventory(value: &str) -> Result<Self, PackageIdError> {
        Self::parse(value, PackageGrammar::Inventory)
    }

    /// Parse against an explicit grammar.
    pub fn parse(value: &str, grammar: PackageGrammar) -> Result<Self, PackageIdError> {
        parse_with(value, grammar).map(|()| Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A package identifier that the strict profile grammar can address.
///
/// Single-segment framework identities (`android`), and inventory-only names
/// whose later segments start with a digit, can never be converted into this
/// type. Selection is therefore impossible for them by construction.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ProfileAddressableId(PackageId);

impl ProfileAddressableId {
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    pub fn package(&self) -> &PackageId {
        &self.0
    }
}

impl TryFrom<&PackageId> for ProfileAddressableId {
    type Error = PackageIdError;

    fn try_from(package: &PackageId) -> Result<Self, Self::Error> {
        parse_with(package.as_str(), PackageGrammar::Profile)?;
        Ok(Self(package.clone()))
    }
}

impl TryFrom<PackageId> for ProfileAddressableId {
    type Error = PackageIdError;

    fn try_from(package: PackageId) -> Result<Self, Self::Error> {
        Self::try_from(&package)
    }
}

impl fmt::Display for PackageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Why an identifier was rejected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageIdError {
    Empty,
    /// At least one dot is required by both grammars.
    SingleSegment,
    /// A segment was empty (leading, trailing or doubled dot).
    EmptySegment,
    /// A segment started with a character the grammar forbids.
    InvalidSegmentStart,
    /// A segment contained a character outside `[A-Za-z0-9_]`.
    InvalidCharacter,
}

impl fmt::Display for PackageIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reason = match self {
            PackageIdError::Empty => "identifier is empty",
            PackageIdError::SingleSegment => "identifier needs at least two dot-separated segments",
            PackageIdError::EmptySegment => "identifier contains an empty segment",
            PackageIdError::InvalidSegmentStart => "a segment starts with an invalid character",
            PackageIdError::InvalidCharacter => {
                "identifier contains a non-ASCII or reserved character"
            }
        };
        f.write_str(reason)
    }
}

fn parse_with(value: &str, grammar: PackageGrammar) -> Result<(), PackageIdError> {
    if value.is_empty() {
        return Err(PackageIdError::Empty);
    }
    let mut segments = value.split('.');
    // `split` always yields at least one item on a non-empty string.
    let first = segments.next().unwrap_or_default();
    validate_first_segment(first)?;
    let mut later = 0usize;
    for segment in segments {
        later += 1;
        validate_later_segment(segment, grammar)?;
    }
    if later == 0 && grammar != PackageGrammar::Inventory {
        return Err(PackageIdError::SingleSegment);
    }
    Ok(())
}

fn validate_first_segment(segment: &str) -> Result<(), PackageIdError> {
    if segment.is_empty() {
        return Err(PackageIdError::EmptySegment);
    }
    let mut chars = segment.chars();
    let first = chars.next().unwrap_or_default();
    if !first.is_ascii_alphabetic() {
        return Err(PackageIdError::InvalidSegmentStart);
    }
    if !chars.all(is_identifier_tail) {
        return Err(PackageIdError::InvalidCharacter);
    }
    Ok(())
}

fn validate_later_segment(segment: &str, grammar: PackageGrammar) -> Result<(), PackageIdError> {
    if segment.is_empty() {
        return Err(PackageIdError::EmptySegment);
    }
    let mut chars = segment.chars();
    let first = chars.next().unwrap_or_default();
    let first_ok = match grammar {
        PackageGrammar::Profile => first.is_ascii_alphabetic(),
        PackageGrammar::Api | PackageGrammar::Inventory => first.is_ascii_alphanumeric(),
    };
    if !first_ok {
        return Err(PackageIdError::InvalidSegmentStart);
    }
    if !chars.all(is_identifier_tail) {
        return Err(PackageIdError::InvalidCharacter);
    }
    Ok(())
}

fn is_identifier_tail(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_grammar_accepts_real_package_ids() {
        for value in [
            "com.android.systemui",
            "org.lineageos.jelly",
            "a.b",
            "com.example.app_2",
            "A.B_C",
        ] {
            assert!(PackageId::parse_profile(value).is_ok(), "{value}");
        }
    }

    #[test]
    fn profile_grammar_rejects_what_the_runtime_rejects() {
        for value in [
            "",
            "android",
            "com",
            ".com.example",
            "com..example",
            "com.example.",
            "1com.example",
            "com.1example",
            "com.example.2foo",
            "com.example.foo bar",
            "com.example.foo\n",
            " com.example.foo",
            "com.example.foo-bar",
            "com.example.foo/bar",
            "com.example.fo<o",
            "com.exämple.foo",
        ] {
            assert!(PackageId::parse_profile(value).is_err(), "{value:?}");
        }
    }

    #[test]
    fn api_grammar_keeps_the_dot_but_allows_digit_leading_later_segments() {
        assert!(PackageId::parse_api("com.example.2foo").is_ok());
        assert!(PackageId::parse_api("com.1example").is_ok());
        assert!(PackageId::parse_api("com.example.foo").is_ok());
        for value in [
            "1com.example",
            "android",
            "com..example",
            "com.example.",
            "com.example.foo bar",
        ] {
            assert!(PackageId::parse_api(value).is_err(), "{value:?}");
        }
        assert!(PackageId::parse_profile("com.example.2foo").is_err());
    }

    #[test]
    fn inventory_grammar_accepts_single_segment_framework_identities() {
        assert!(PackageId::parse_inventory("android").is_ok());
        assert!(PackageId::parse_inventory("unknownframework").is_ok());
        assert!(PackageId::parse_inventory("com.example.2foo").is_ok());
        // Still anchored, still letter-first, still no empty segments.
        for value in [
            "1android",
            "com..example",
            "com.example.",
            "com.example.foo bar",
            "com.example.foo\n",
        ] {
            assert!(PackageId::parse_inventory(value).is_err(), "{value:?}");
        }
        // The profile grammar is deliberately not widened.
        assert!(PackageId::parse_profile("android").is_err());
        assert!(PackageId::parse_profile("unknownframework").is_err());
    }

    #[test]
    fn profile_addressable_ids_exclude_single_segment_and_inventory_only_names() {
        let ok = PackageId::parse_profile("com.example.app").unwrap();
        assert!(ProfileAddressableId::try_from(&ok).is_ok());
        for value in ["android", "com.example.2foo", "com.1example"] {
            let package = PackageId::parse_inventory(value).unwrap();
            assert!(ProfileAddressableId::try_from(package).is_err(), "{value}");
        }
    }

    #[test]
    fn error_reasons_are_specific() {
        assert_eq!(PackageId::parse_profile(""), Err(PackageIdError::Empty));
        assert_eq!(
            PackageId::parse_profile("android"),
            Err(PackageIdError::SingleSegment)
        );
        assert_eq!(
            PackageId::parse_profile("com..x"),
            Err(PackageIdError::EmptySegment)
        );
        assert_eq!(
            PackageId::parse_profile("com.1x"),
            Err(PackageIdError::InvalidSegmentStart)
        );
        assert_eq!(
            PackageId::parse_profile("com.x-y"),
            Err(PackageIdError::InvalidCharacter)
        );
    }

    #[test]
    fn grammars_are_documented_as_the_runtime_texts() {
        assert_eq!(
            PackageGrammar::Profile.as_str(),
            r"^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$"
        );
        assert_eq!(
            PackageGrammar::Api.as_str(),
            r"^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+$"
        );
        assert_eq!(
            PackageGrammar::Inventory.as_str(),
            r"^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)*$"
        );
    }
}
