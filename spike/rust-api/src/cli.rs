//! Command-line shape: exactly one API command, plus the Rust-specific
//! `--fixture` option. Kept in the library so it can be tested without
//! spawning a process (the crate forbids process execution).

/// One parsed invocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CliInvocation {
    pub fixture: Option<String>,
    pub adb: bool,
    pub command: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CliError {
    /// Zero or several positional arguments.
    ArgumentCount,
    /// `--fixture` without a value.
    FixtureValueMissing,
    /// `--fixture` and `--adb` are mutually exclusive.
    ConflictingSources,
}

impl CliError {
    pub fn message(&self) -> &'static str {
        match self {
            CliError::ArgumentCount => "Expected exactly one API command. Use --help for usage.",
            CliError::FixtureValueMissing => "--fixture needs a value",
            CliError::ConflictingSources => "--fixture and --adb are mutually exclusive",
        }
    }
}

/// Strip `--fixture FILE` / `--fixture=FILE`; the remaining positional
/// arguments must be exactly one command. A repeated `--fixture` keeps the
/// last value (documented Rust-only behaviour).
pub fn parse(args: &[String]) -> Result<CliInvocation, CliError> {
    let mut fixture = None;
    let mut adb = false;
    let mut rest = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--fixture" {
            let value = args.get(index + 1).ok_or(CliError::FixtureValueMissing)?;
            fixture = Some(value.clone());
            index += 2;
        } else if let Some(value) = arg.strip_prefix("--fixture=") {
            fixture = Some(value.to_owned());
            index += 1;
        } else if arg == "--adb" {
            adb = true;
            index += 1;
        } else {
            rest.push(arg.clone());
            index += 1;
        }
    }
    if rest.len() != 1 {
        return Err(CliError::ArgumentCount);
    }
    if adb && fixture.is_some() {
        return Err(CliError::ConflictingSources);
    }
    Ok(CliInvocation {
        fixture,
        adb,
        command: rest.remove(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn one_command_is_required() {
        assert_eq!(
            parse(&args(&["device-info"])),
            Ok(CliInvocation {
                fixture: None,
                adb: false,
                command: "device-info".to_owned()
            })
        );
        assert_eq!(parse(&args(&[])), Err(CliError::ArgumentCount));
        assert_eq!(
            parse(&args(&["device-info", "extra"])),
            Err(CliError::ArgumentCount)
        );
        assert_eq!(
            parse(&args(&["--help", "extra"])),
            Err(CliError::ArgumentCount)
        );
    }

    #[test]
    fn adb_is_an_option_and_conflicts_with_fixture() {
        assert_eq!(
            parse(&args(&["--adb", "device-info"])),
            Ok(CliInvocation {
                fixture: None,
                adb: true,
                command: "device-info".to_owned()
            })
        );
        assert_eq!(
            parse(&args(&["--adb", "--fixture", "f", "device-info"])),
            Err(CliError::ConflictingSources)
        );
    }

    #[test]
    fn fixture_option_is_not_a_command() {
        assert_eq!(
            parse(&args(&["--fixture", "f.json", "list-packages"])),
            Ok(CliInvocation {
                fixture: Some("f.json".to_owned()),
                adb: false,
                command: "list-packages".to_owned()
            })
        );
        assert_eq!(
            parse(&args(&["list-packages", "--fixture=f.json"])),
            Ok(CliInvocation {
                fixture: Some("f.json".to_owned()),
                adb: false,
                command: "list-packages".to_owned()
            })
        );
        assert_eq!(
            parse(&args(&["--fixture", "a", "--fixture", "b", "device-info"])),
            Ok(CliInvocation {
                fixture: Some("b".to_owned()),
                adb: false,
                command: "device-info".to_owned()
            })
        );
        assert_eq!(
            parse(&args(&["device-info", "--fixture"])),
            Err(CliError::FixtureValueMissing)
        );
    }
}
