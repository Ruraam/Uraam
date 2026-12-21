//! Manual package-number selection, ported from the preview prompt rules in
//! `uraam.sh`.
//!
//! Accepted input is comma-separated positive indices, optionally surrounded
//! by ASCII whitespace. Bulk keywords, empty tokens, tokens longer than six
//! characters, out-of-range numbers and duplicates are refused. Indices are
//! returned zero-based, in input order, because the engine indexes its
//! candidate arrays that way.

use std::fmt;

/// A validated list of candidate indices.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selection(Vec<usize>);

impl Selection {
    /// Parse a selection for `candidate_count` candidates.
    pub fn parse(input: &str, candidate_count: usize) -> Result<Self, SelectionError> {
        if input.is_empty() {
            return Err(SelectionError::Empty);
        }
        if input.eq_ignore_ascii_case("c") {
            return Err(SelectionError::Cancelled);
        }
        if !is_comma_separated_number_list(input) {
            return Err(SelectionError::InvalidSyntax);
        }
        let mut selected = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for raw_token in input.split(',') {
            let token: String = raw_token
                .chars()
                .filter(|c| !c.is_ascii_whitespace())
                .collect();
            if token.len() > 6 {
                return Err(SelectionError::TokenTooLong);
            }
            if token.is_empty() || !token.bytes().all(|b| b.is_ascii_digit()) {
                return Err(SelectionError::InvalidToken(token));
            }
            // `10#$token` in Bash: leading zeroes are decimal, not octal.
            let number: usize = token
                .parse()
                .map_err(|_| SelectionError::InvalidToken(token.clone()))?;
            if number < 1 || number > candidate_count {
                return Err(SelectionError::OutOfRange(number));
            }
            if !seen.insert(number) {
                return Err(SelectionError::Duplicate(number));
            }
            selected.push(number - 1);
        }
        Ok(Self(selected))
    }

    pub fn indices(&self) -> &[usize] {
        &self.0
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// `^[0-9]+([[:space:]]*,[[:space:]]*[0-9]+)*$`
///
/// Whitespace is allowed only around commas: no leading or trailing space.
fn is_comma_separated_number_list(input: &str) -> bool {
    let bytes = input.as_bytes();
    let mut index = 0;
    let mut digits = 0;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
        digits += 1;
    }
    if digits == 0 {
        return false;
    }
    while index < bytes.len() {
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        if index >= bytes.len() || bytes[index] != b',' {
            return false;
        }
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_whitespace() {
            index += 1;
        }
        digits = 0;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
            digits += 1;
        }
        if digits == 0 {
            return false;
        }
    }
    true
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SelectionError {
    Empty,
    Cancelled,
    InvalidSyntax,
    TokenTooLong,
    InvalidToken(String),
    OutOfRange(usize),
    Duplicate(usize),
}

impl fmt::Display for SelectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SelectionError::Empty => f.write_str("no packages selected"),
            SelectionError::Cancelled => f.write_str("operation cancelled"),
            SelectionError::InvalidSyntax => {
                f.write_str("invalid selection: enter comma-separated package numbers only")
            }
            SelectionError::TokenTooLong => f.write_str("selection number is too long"),
            SelectionError::InvalidToken(token) => write!(f, "invalid selection token {token:?}"),
            SelectionError::OutOfRange(number) => {
                write!(f, "selection {number} is outside the available range")
            }
            SelectionError::Duplicate(number) => write!(f, "duplicate selection {number}"),
        }
    }
}

impl std::error::Error for SelectionError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_simple_and_spaced_lists_in_order() {
        assert_eq!(Selection::parse("1", 3).unwrap().indices(), &[0]);
        assert_eq!(Selection::parse("1,3", 3).unwrap().indices(), &[0, 2]);
        assert_eq!(Selection::parse("3 , 1", 3).unwrap().indices(), &[2, 0]);
        // The Bash grammar rejects leading/trailing whitespace.
        assert!(Selection::parse(" 3 , 1 ", 3).is_err());
        assert_eq!(Selection::parse("01", 3).unwrap().indices(), &[0]);
    }

    #[test]
    fn rejects_the_same_inputs_as_the_engine() {
        assert_eq!(Selection::parse("", 3), Err(SelectionError::Empty));
        assert_eq!(Selection::parse("c", 3), Err(SelectionError::Cancelled));
        for input in ["all", "1;2", "1,,2", ",1", "1,", "-1", "1.0", "1 2"] {
            assert!(Selection::parse(input, 3).is_err(), "{input:?}");
        }
        assert_eq!(Selection::parse("4", 3), Err(SelectionError::OutOfRange(4)));
        assert_eq!(Selection::parse("0", 3), Err(SelectionError::OutOfRange(0)));
        assert_eq!(
            Selection::parse("1,1", 3),
            Err(SelectionError::Duplicate(1))
        );
        assert_eq!(
            Selection::parse("0000001", 3),
            Err(SelectionError::TokenTooLong)
        );
    }
}
