//! API output ceilings, mirroring `api_limit_or_default` and
//! `api_capture_device_output` in `uraam-api.sh`.
//!
//! Only a positive decimal integer (no sign, no leading zero, no whitespace)
//! not above the maximum is accepted; anything else silently falls back to
//! the default. The captured stdout is counted in bytes, exactly the limit is
//! accepted, limit + 1 is refused, and the size check happens before the
//! command status is considered.

/// The three device-output ceilings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    pub inventory: usize,
    pub dumpsys: usize,
    pub paths: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            inventory: 1_048_576,
            dumpsys: 2_097_152,
            paths: 65_536,
        }
    }
}

impl Limits {
    /// Read the same environment variables as the Bash API.
    pub fn from_env() -> Self {
        Self {
            inventory: limit_or_default(
                std::env::var("URAAM_API_MAX_INVENTORY_BYTES")
                    .ok()
                    .as_deref(),
                1_048_576,
                8_388_608,
            ),
            dumpsys: limit_or_default(
                std::env::var("URAAM_API_MAX_DUMPSYS_BYTES").ok().as_deref(),
                2_097_152,
                8_388_608,
            ),
            paths: limit_or_default(
                std::env::var("URAAM_API_MAX_PATHS_BYTES").ok().as_deref(),
                65_536,
                1_048_576,
            ),
        }
    }

    /// Explicit values, clamped through the same grammar (used by tests).
    pub fn from_values(
        inventory: Option<&str>,
        dumpsys: Option<&str>,
        paths: Option<&str>,
    ) -> Self {
        Self {
            inventory: limit_or_default(inventory, 1_048_576, 8_388_608),
            dumpsys: limit_or_default(dumpsys, 2_097_152, 8_388_608),
            paths: limit_or_default(paths, 65_536, 1_048_576),
        }
    }
}

/// `^[1-9][0-9]*$` and `value <= maximum`, else the fallback.
pub fn limit_or_default(value: Option<&str>, fallback: usize, maximum: usize) -> usize {
    let Some(value) = value else {
        return fallback;
    };
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes[0] == b'0' || !bytes.iter().all(u8::is_ascii_digit) {
        return fallback;
    }
    match value.parse::<u64>() {
        Ok(number) if number <= maximum as u64 => number as usize,
        _ => fallback,
    }
}

/// A simulated device answer: exit status and stdout.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandOutput {
    pub status: i32,
    pub stdout: String,
}

/// Why a bounded capture produced no usable output.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaptureError {
    /// The size ceiling was exceeded (Bash returns 126).
    LimitExceeded,
    /// The command itself failed with this status.
    Status(i32),
}

impl CaptureError {
    /// The status the Bash API would observe: 126 for a size limit.
    pub fn as_status(self) -> i32 {
        match self {
            CaptureError::LimitExceeded => 126,
            CaptureError::Status(status) => status,
        }
    }
}

/// Port of `api_capture_device_output`: size first, then status.
///
/// The Bash pipeline assigns the captured bytes to a shell variable, which
/// drops NUL bytes before the length check; the caller's command substitution
/// then strips trailing newlines. Both details are reproduced here.
pub fn capture(output: &CommandOutput, limit: usize) -> Result<String, CaptureError> {
    let cleaned = output.stdout.replace('\0', "");
    if cleaned.len() > limit {
        return Err(CaptureError::LimitExceeded);
    }
    if output.status != 0 {
        return Err(CaptureError::Status(output.status));
    }
    Ok(cleaned.trim_end_matches('\n').to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grammar_accepts_only_positive_bounded_decimals() {
        assert_eq!(limit_or_default(Some("1"), 7, 10), 1);
        assert_eq!(limit_or_default(Some("10"), 7, 10), 10);
        for bad in [
            "0",
            "01",
            "-1",
            "+1",
            " 1",
            "1 ",
            "",
            "1.0",
            "abc",
            "999999999999999999999999",
        ] {
            assert_eq!(limit_or_default(Some(bad), 7, 10), 7, "{bad:?}");
        }
        assert_eq!(limit_or_default(Some("11"), 7, 10), 7);
        assert_eq!(limit_or_default(None, 7, 10), 7);
    }

    #[test]
    fn exact_limit_is_accepted_and_one_more_is_refused() {
        let ok = CommandOutput {
            status: 0,
            stdout: "a".repeat(4),
        };
        assert_eq!(capture(&ok, 4), Ok("a".repeat(4)));
        let too_big = CommandOutput {
            status: 0,
            stdout: "a".repeat(5),
        };
        assert_eq!(capture(&too_big, 4), Err(CaptureError::LimitExceeded));
    }

    #[test]
    fn size_limit_wins_over_a_failing_status() {
        let output = CommandOutput {
            status: 23,
            stdout: "a".repeat(5),
        };
        assert_eq!(capture(&output, 4), Err(CaptureError::LimitExceeded));
        let failing = CommandOutput {
            status: 23,
            stdout: "a".to_owned(),
        };
        assert_eq!(capture(&failing, 4), Err(CaptureError::Status(23)));
    }

    #[test]
    fn nul_bytes_are_dropped_before_the_length_check_and_newlines_at_the_end() {
        let output = CommandOutput {
            status: 0,
            stdout: "a\u{0}b\n\n".to_owned(),
        };
        // Four bytes after NUL removal ("ab\n\n"), trailing newlines kept
        // for the length check, then stripped for the caller.
        assert_eq!(capture(&output, 4), Ok("ab".to_owned()));
        assert_eq!(capture(&output, 3), Err(CaptureError::LimitExceeded));
    }

    #[test]
    fn byte_length_not_character_count_is_measured() {
        let output = CommandOutput {
            status: 0,
            stdout: "é".repeat(3),
        }; // 6 bytes
        assert_eq!(capture(&output, 6), Ok("é".repeat(3)));
        assert_eq!(capture(&output, 5), Err(CaptureError::LimitExceeded));
    }

    #[test]
    fn defaults_match_the_bash_api() {
        assert_eq!(Limits::from_values(None, None, None), Limits::default());
        assert_eq!(
            Limits::from_values(Some("8388608"), Some("8388609"), Some("0")),
            Limits {
                inventory: 8_388_608,
                dumpsys: 2_097_152,
                paths: 65_536,
            }
        );
    }
}
