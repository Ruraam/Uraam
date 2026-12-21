//! Android package identifiers, with the two grammars URAAM already uses.
//!
//! URAAM is not consistent about this grammar, and the difference is
//! deliberate here rather than hidden:
//!
//! * [`PackageGrammar::Profile`] is the grammar of `load_packages_from_json`
//!   in `uraam.sh` and of the offline profile validator:
//!   `^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$`
//! * [`PackageGrammar::Inventory`] is the grammar used for `pm list packages`
//!   output in `uraam.sh` and for `package-info:` in `uraam-api.sh`:
//!   `^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+$`
//!
//! The inventory grammar accepts segments that start with a digit; the
//! profile grammar does not. Keeping them as separate constructors means a
//! caller cannot accidentally use the looser device grammar to validate a
//! profile.

use std::fmt;

/// Which URAAM grammar an identifier is being checked against.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageGrammar {
    /// Profile/JSON grammar (strict segment start).
    Profile,
    /// Device inventory and API grammar.
    Inventory,
}

impl PackageGrammar {
    /// The textual grammar, useful for reports and error messages.
    pub const fn as_str(self) -> &'static str {
        match self {
            PackageGrammar::Profile => r"^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$",
            PackageGrammar::Inventory => r"^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+$",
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

    /// Parse with the device-inventory/API grammar.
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
    if later == 0 {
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
        PackageGrammar::Inventory => first.is_ascii_alphanumeric(),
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
    fn inventory_grammar_is_looser_only_for_later_segment_starts() {
        assert!(PackageId::parse_inventory("com.example.2foo").is_ok());
        assert!(PackageId::parse_inventory("com.1example").is_ok());
        assert!(PackageId::parse_inventory("com.example.foo").is_ok());
        // Still anchored and still requires a letter first and a dot.
        for value in [
            "1com.example",
            "android",
            "com..example",
            "com.example.",
            "com.example.foo bar",
        ] {
            assert!(PackageId::parse_inventory(value).is_err(), "{value:?}");
        }
        assert!(PackageId::parse_profile("com.example.2foo").is_err());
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
            PackageGrammar::Inventory.as_str(),
            r"^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+$"
        );
    }
}
