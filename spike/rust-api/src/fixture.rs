//! Simulated device session.
//!
//! The Rust API never talks to a device. A fixture file supplies the backend
//! identity and the raw stdout/status that a transport would have returned for
//! each device command, plus optional scripted sequences, timeouts and
//! latency. The Bash oracle is driven with a mock `adb` that reads the same
//! fixture, so both implementations see identical bytes.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::fs;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::limits::{CommandOutput, limit_or_default};
use crate::transport::{
    Backend, DeviceCommand, DeviceProperty, Transport, TransportError, TransportKind,
    command_substitution,
};

pub const DEFAULT_MAX_FIXTURE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_FIXTURE_BYTES: usize = 64 * 1024 * 1024;
/// Latency is a simulation knob, not a transport measurement; cap it so a
/// malformed fixture cannot hang the process for hours.
pub const MAX_LATENCY_MS: u64 = 60_000;

/// Rust-specific input bound: the fixture is the API's only input, so it is
/// capped before parsing to keep memory use bounded.
pub fn max_fixture_bytes_from_env() -> usize {
    limit_or_default(
        std::env::var("URAAM_API_MAX_FIXTURE_BYTES").ok().as_deref(),
        DEFAULT_MAX_FIXTURE_BYTES,
        MAX_FIXTURE_BYTES,
    )
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Response {
    Output(CommandOutput),
    Timeout,
}

#[derive(Clone, Debug)]
pub struct Fixture {
    engine_version: String,
    backend: Option<Backend>,
    responses: BTreeMap<String, Response>,
    sequences: RefCell<BTreeMap<String, VecDeque<Response>>>,
    latency: Duration,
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
        let mut sequences = BTreeMap::new();
        match object.get("sequences") {
            None | Some(Value::Null) => {}
            Some(Value::Object(map)) => {
                for (command, script) in map {
                    let items = script.as_array().ok_or_else(|| {
                        FixtureError::Shape("each sequence must be an array".to_owned())
                    })?;
                    if items.is_empty() {
                        return Err(FixtureError::Shape(
                            "a sequence must not be empty".to_owned(),
                        ));
                    }
                    let mut queue = VecDeque::new();
                    for item in items {
                        queue.push_back(parse_response(item)?);
                    }
                    sequences.insert(command.clone(), queue);
                }
            }
            Some(_) => {
                return Err(FixtureError::Shape(
                    "'sequences' must be an object".to_owned(),
                ));
            }
        }
        let latency = match object.get("latency_ms") {
            None => Duration::ZERO,
            Some(value) => {
                let millis = value.as_u64().ok_or_else(|| {
                    FixtureError::Shape("'latency_ms' must be a non-negative integer".to_owned())
                })?;
                if millis > MAX_LATENCY_MS {
                    return Err(FixtureError::Shape(format!(
                        "'latency_ms' must be at most {MAX_LATENCY_MS}"
                    )));
                }
                Duration::from_millis(millis)
            }
        };
        Ok(Self {
            engine_version,
            backend,
            responses,
            sequences: RefCell::new(sequences),
            latency,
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

    pub fn latency(&self) -> Duration {
        self.latency
    }

    /// `$(getprop <prop>)`: status is ignored, trailing newlines are removed
    /// and NUL bytes are dropped like Bash command substitution.
    pub fn getprop(&self, property: DeviceProperty) -> String {
        match self.run(&DeviceCommand::getprop(property)) {
            Ok(output) => command_substitution(&output.stdout),
            Err(_) => String::new(),
        }
    }
}

impl Transport for Fixture {
    fn engine_version(&self) -> &str {
        &self.engine_version
    }

    fn backend(&self) -> Option<&Backend> {
        self.backend.as_ref()
    }

    fn run(&self, command: &DeviceCommand) -> Result<CommandOutput, TransportError> {
        if !self.latency.is_zero() {
            std::thread::sleep(self.latency);
        }
        let Some(read) = command.as_read() else {
            return Err(TransportError::Unavailable);
        };
        let key = read.fixture_key();
        if let Some(queue) = self.sequences.borrow_mut().get_mut(&key) {
            if queue.len() > 1 {
                if let Some(response) = queue.pop_front() {
                    return response.into_result();
                }
            } else if let Some(response) = queue.front() {
                return response.clone().into_result();
            }
        }
        match self.responses.get(&key) {
            Some(response) => response.clone().into_result(),
            None => Ok(CommandOutput {
                status: 127,
                stdout: String::new(),
            }),
        }
    }
}

impl Response {
    fn into_result(self) -> Result<CommandOutput, TransportError> {
        match self {
            Response::Output(output) => Ok(output),
            Response::Timeout => Err(TransportError::Timeout),
        }
    }
}

fn parse_backend(value: &Value) -> Result<Backend, FixtureError> {
    let object = value
        .as_object()
        .ok_or_else(|| FixtureError::Shape("'backend' must be an object or null".to_owned()))?;
    let kind = object
        .get("type")
        .and_then(Value::as_str)
        .and_then(TransportKind::parse)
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

fn parse_response(value: &Value) -> Result<Response, FixtureError> {
    let object = value
        .as_object()
        .ok_or_else(|| FixtureError::Shape("each response must be an object".to_owned()))?;
    if object.get("timeout") == Some(&Value::Bool(true)) {
        return Ok(Response::Timeout);
    }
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
    Ok(Response::Output(CommandOutput { status, stdout }))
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
    use crate::transport::{DeviceCommand, DeviceProperty, PackageListMode};
    use serde_json::json;
    use std::time::Instant;

    fn fixture(value: Value) -> Fixture {
        Fixture::from_value(&value).expect("fixture")
    }

    #[test]
    fn minimal_fixture_has_no_backend_and_missing_commands_are_127() {
        let fixture = fixture(json!({"engine_version": "5.3.0"}));
        assert_eq!(fixture.engine_version(), "5.3.0");
        assert!(fixture.backend().is_none());
        assert_eq!(
            fixture
                .run(&DeviceCommand::getprop(DeviceProperty::Model))
                .unwrap(),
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
        assert_eq!(backend.kind, TransportKind::Adb);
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
            fixture
                .run(&DeviceCommand::list_packages(PackageListMode::All))
                .unwrap()
                .stdout,
            "package:a.b\n"
        );
        assert_eq!(
            fixture
                .run(&DeviceCommand::package_dump(
                    uraam_core::package::PackageId::parse_api("a.b").unwrap()
                ))
                .unwrap(),
            CommandOutput {
                status: 23,
                stdout: String::new()
            }
        );
    }

    #[test]
    fn sequences_pop_and_then_repeat_the_last_response() {
        let fixture = fixture(json!({
            "engine_version": "5.3.0",
            "sequences": {"getprop ro.product.model": [
                {"stdout": "A\n"},
                {"stdout": "B\n"}
            ]}
        }));
        assert_eq!(fixture.getprop(DeviceProperty::Model), "A");
        assert_eq!(fixture.getprop(DeviceProperty::Model), "B");
        assert_eq!(fixture.getprop(DeviceProperty::Model), "B");
    }

    #[test]
    fn timeout_is_injectable() {
        let fixture = fixture(json!({
            "engine_version": "5.3.0",
            "responses": {"getprop ro.product.model": {"timeout": true}}
        }));
        assert_eq!(
            fixture.run(&DeviceCommand::getprop(DeviceProperty::Model)),
            Err(TransportError::Timeout)
        );
    }

    #[test]
    fn latency_is_injectable() {
        let fixture = fixture(json!({
            "engine_version": "5.3.0",
            "latency_ms": 5,
            "responses": {"getprop ro.product.model": {"stdout": "x"}}
        }));
        let start = Instant::now();
        fixture
            .run(&DeviceCommand::getprop(DeviceProperty::Model))
            .unwrap();
        assert!(start.elapsed() >= Duration::from_millis(4));
    }

    #[test]
    fn getprop_mimics_command_substitution() {
        let fixture = fixture(json!({
            "engine_version": "5.3.0",
            "responses": {
                "getprop ro.product.model": {"status": 1, "stdout": "value\n\n"},
                "getprop ro.product.brand": {"status": 0, "stdout": "x\u{0}y\n"}
            }
        }));
        assert_eq!(fixture.getprop(DeviceProperty::Model), "value");
        assert_eq!(fixture.getprop(DeviceProperty::Brand), "xy");
        assert_eq!(fixture.getprop(DeviceProperty::Nothing), "");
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
            json!({"engine_version": "5", "sequences": {"x": []}}),
            json!({"engine_version": "5", "sequences": {"x": {}}}),
            json!({"engine_version": "5", "latency_ms": -1}),
            json!({"engine_version": "5", "latency_ms": 60001}),
        ] {
            assert!(Fixture::from_value(&value).is_err(), "{value}");
        }
    }

    #[test]
    fn fixture_input_bound_is_bounded() {
        assert_eq!(max_fixture_bytes_from_env(), DEFAULT_MAX_FIXTURE_BYTES);
    }
}
