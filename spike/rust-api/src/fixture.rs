//! Simulated device session.
//!
//! The Rust API never talks to a device. A fixture file supplies the backend
//! identity and the raw stdout/status that a transport would have returned
//! for each device command. The Bash oracle is driven with a mock `adb` that
//! reads the same fixture, so both implementations see identical bytes.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::Path;

use serde_json::Value;

use crate::limits::{CommandOutput, limit_or_default};

pub const DEFAULT_MAX_FIXTURE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_FIXTURE_BYTES: usize = 64 * 1024 * 1024;

/// Rust-specific input bound: the fixture is the API's only input, so it is
/// capped before parsing to keep memory use bounded.
pub fn max_fixture_bytes_from_env() -> usize {
    limit_or_default(
        std::env::var("URAAM_API_MAX_FIXTURE_BYTES").ok().as_deref(),
        DEFAULT_MAX_FIXTURE_BYTES,
        MAX_FIXTURE_BYTES,
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackendKind {
    Adb,
    Root,
    Shizuku,
}

impl BackendKind {
    pub fn as_str(self) -> &'static str {
        match self {
            BackendKind::Adb => "ADB",
            BackendKind::Root => "ROOT",
            BackendKind::Shizuku => "SHIZUKU",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "ADB" => Some(BackendKind::Adb),
            "ROOT" => Some(BackendKind::Root),
            "SHIZUKU" => Some(BackendKind::Shizuku),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Backend {
    pub kind: BackendKind,
    pub serial: Option<String>,
    pub available: bool,
}

#[derive(Clone, Debug)]
pub struct Fixture {
    engine_version: String,
    backend: Option<Backend>,
    responses: BTreeMap<String, CommandOutput>,
}

impl Fixture {
    /// Read a fixture with the bounded-input rule.
    pub fn load(path: &Path) -> Result<Self, FixtureError> {
        Self::load_with_limit(path, max_fixture_bytes_from_env())
    }

    /// Bounded load with an explicit ceiling (tests, embedders).
    pub fn load_with_limit(path: &Path, limit: usize) -> Result<Self, FixtureError> {
        let metadata = fs::metadata(path).map_err(FixtureError::Io)?;
        if metadata.len() > limit as u64 {
            return Err(FixtureError::TooLarge {
                actual: metadata.len() as usize,
                limit,
            });
        }
        let bytes = fs::read(path).map_err(FixtureError::Io)?;
        if bytes.len() > limit {
            return Err(FixtureError::TooLarge {
                actual: bytes.len(),
                limit,
            });
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(FixtureError::Json)?;
        Self::from_value(&value)
    }

    /// Build from parsed JSON. Unknown top-level fields are ignored; wrong
    /// types are refused.
    pub fn from_value(value: &Value) -> Result<Self, FixtureError> {
        let object = value
            .as_object()
            .ok_or_else(|| FixtureError::Shape("fixture must be a JSON object".to_owned()))?;
        let engine_version = object
            .get("engine_version")
            .and_then(Value::as_str)
            .ok_or_else(|| FixtureError::Shape("'engine_version' must be a string".to_owned()))?
            .to_owned();
        let backend = match object.get("backend") {
            None | Some(Value::Null) => None,
            Some(value) => Some(parse_backend(value)?),
        };
        let mut responses = BTreeMap::new();
        match object.get("responses") {
            None | Some(Value::Null) => {}
            Some(Value::Object(map)) => {
                for (command, response) in map {
                    responses.insert(command.clone(), parse_response(response)?);
                }
            }
            Some(_) => {
                return Err(FixtureError::Shape(
                    "'responses' must be an object".to_owned(),
                ));
            }
        }
        Ok(Self {
            engine_version,
            backend,
            responses,
        })
    }

    pub fn engine_version(&self) -> &str {
        &self.engine_version
    }

    pub fn backend(&self) -> Option<&Backend> {
        self.backend.as_ref()
    }

    /// The backend if it is present and reachable.
    pub fn usable_backend(&self) -> Option<&Backend> {
        self.backend.as_ref().filter(|backend| backend.available)
    }

    /// Answer a device command; an absent command behaves like a missing
    /// command (status 127, empty stdout).
    pub fn run(&self, command: &str) -> CommandOutput {
        self.responses
            .get(command)
            .cloned()
            .unwrap_or(CommandOutput {
                status: 127,
                stdout: String::new(),
            })
    }

    /// `$(getprop <prop>)`: status is ignored, trailing newlines are removed
    /// and NUL bytes are dropped like Bash command substitution.
    pub fn getprop(&self, property: &str) -> String {
        command_substitution(&self.run(&format!("getprop {property}")).stdout)
    }
}

/// Bash command substitution semantics for text captured from a command.
pub fn command_substitution(value: &str) -> String {
    value.replace('\0', "").trim_end_matches('\n').to_owned()
}

fn parse_backend(value: &Value) -> Result<Backend, FixtureError> {
    let object = value
        .as_object()
        .ok_or_else(|| FixtureError::Shape("'backend' must be an object or null".to_owned()))?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .and_then(BackendKind::parse)
        .ok_or_else(|| {
            FixtureError::Shape("'backend.type' must be ADB, ROOT or SHIZUKU".to_owned())
        })?;
    let serial = match object.get("serial") {
        None | Some(Value::Null) => None,
        Some(Value::String(serial)) => Some(serial.clone()),
        Some(_) => {
            return Err(FixtureError::Shape(
                "'backend.serial' must be a string or null".to_owned(),
            ));
        }
    };
    let available = match object.get("available") {
        None => true,
        Some(Value::Bool(available)) => *available,
        Some(_) => {
            return Err(FixtureError::Shape(
                "'backend.available' must be a boolean".to_owned(),
            ));
        }
    };
    Ok(Backend {
        kind,
        serial,
        available,
    })
}

fn parse_response(value: &Value) -> Result<CommandOutput, FixtureError> {
    let object = value
        .as_object()
        .ok_or_else(|| FixtureError::Shape("each response must be an object".to_owned()))?;
    let status = match object.get("status") {
        None => 0,
        Some(value) => {
            let number = value
                .as_i64()
                .ok_or_else(|| FixtureError::Shape("'status' must be an integer".to_owned()))?;
            if !(0..=255).contains(&number) {
                return Err(FixtureError::Shape(
                    "'status' must be between 0 and 255".to_owned(),
                ));
            }
            number as i32
        }
    };
    let stdout = match object.get("stdout") {
        None => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(_) => {
            return Err(FixtureError::Shape("'stdout' must be a string".to_owned()));
        }
    };
    Ok(CommandOutput { status, stdout })
}

#[derive(Debug)]
pub enum FixtureError {
    Io(std::io::Error),
    TooLarge { actual: usize, limit: usize },
    Json(serde_json::Error),
    Shape(String),
}

impl fmt::Display for FixtureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FixtureError::Io(error) => write!(f, "cannot read fixture: {error}"),
            FixtureError::TooLarge { actual, limit } => {
                write!(f, "fixture is {actual} bytes, above the {limit}-byte limit")
            }
            FixtureError::Json(error) => write!(f, "invalid fixture JSON: {error}"),
            FixtureError::Shape(message) => write!(f, "invalid fixture: {message}"),
        }
    }
}

impl std::error::Error for FixtureError {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(value: Value) -> Fixture {
        Fixture::from_value(&value).expect("fixture")
    }

    #[test]
    fn minimal_fixture_has_no_backend_and_missing_commands_are_127() {
        let fixture = fixture(json!({"engine_version": "5.3.0"}));
        assert_eq!(fixture.engine_version(), "5.3.0");
        assert!(fixture.backend().is_none());
        assert_eq!(
            fixture.run("anything"),
            CommandOutput {
                status: 127,
                stdout: String::new()
            }
        );
    }

    #[test]
    fn backend_identity_is_parsed() {
        let fixture = fixture(json!({
            "engine_version": "5.3.0",
            "backend": {"type": "ADB", "serial": "S", "available": true}
        }));
        let backend = fixture.backend().unwrap();
        assert_eq!(backend.kind, BackendKind::Adb);
        assert_eq!(backend.serial.as_deref(), Some("S"));
        assert!(backend.available);
    }

    #[test]
    fn unavailable_backend_is_not_usable() {
        let fixture = fixture(json!({
            "engine_version": "5.3.0",
            "backend": {"type": "ROOT", "available": false}
        }));
        assert!(fixture.backend().is_some());
        assert!(fixture.usable_backend().is_none());
    }

    #[test]
    fn responses_carry_status_and_stdout() {
        let fixture = fixture(json!({
            "engine_version": "5.3.0",
            "responses": {
                "pm list packages --user 0": {"status": 0, "stdout": "package:a.b\n"},
                "dumpsys package a.b": {"status": 23}
            }
        }));
        assert_eq!(
            fixture.run("pm list packages --user 0").stdout,
            "package:a.b\n"
        );
        assert_eq!(
            fixture.run("dumpsys package a.b"),
            CommandOutput {
                status: 23,
                stdout: String::new()
            }
        );
    }

    #[test]
    fn getprop_mimics_command_substitution() {
        let fixture = fixture(json!({
            "engine_version": "5.3.0",
            "responses": {
                "getprop a": {"status": 1, "stdout": "value\n\n"},
                "getprop b": {"status": 0, "stdout": "x\u{0}y\n"}
            }
        }));
        assert_eq!(fixture.getprop("a"), "value");
        assert_eq!(fixture.getprop("b"), "xy");
        assert_eq!(fixture.getprop("missing"), "");
    }

    #[test]
    fn malformed_fixtures_are_refused_with_a_verdict() {
        for value in [
            json!([]),
            json!({}),
            json!({"engine_version": 3}),
            json!({"engine_version": "5", "backend": {"type": "MAGIC"}}),
            json!({"engine_version": "5", "backend": {"type": "ADB", "serial": 3}}),
            json!({"engine_version": "5", "backend": {"type": "ADB", "available": "yes"}}),
            json!({"engine_version": "5", "responses": []}),
            json!({"engine_version": "5", "responses": {"x": {"status": -1}}}),
            json!({"engine_version": "5", "responses": {"x": {"status": 256}}}),
            json!({"engine_version": "5", "responses": {"x": {"stdout": 3}}}),
        ] {
            assert!(Fixture::from_value(&value).is_err(), "{value}");
        }
    }

    #[test]
    fn fixture_input_bound_is_bounded() {
        assert_eq!(max_fixture_bytes_from_env(), DEFAULT_MAX_FIXTURE_BYTES);
    }
}
