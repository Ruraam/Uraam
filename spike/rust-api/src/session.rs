//! Transport selection shared by the API and plan binaries.

use std::path::Path;
use std::time::Duration;

use crate::contract::ENGINE_VERSION;
use crate::fixture::{Fixture, FixtureError};
use crate::limits::Limits;
use crate::transport::{Transport, UnavailableTransport};
use crate::transport_adb::AdbTransport;

/// The transport chosen for this invocation.
pub enum ActiveTransport {
    Fixture(Fixture),
    Adb(AdbTransport),
    Unavailable(UnavailableTransport),
}

impl ActiveTransport {
    /// Precedence: explicit fixture, explicit ADB, environment fixture,
    /// otherwise real ADB. Matches the documented CLI behaviour.
    pub fn open(fixture: Option<String>, adb: bool) -> Result<Self, SessionError> {
        let fixture = match fixture {
            Some(path) => Some(path),
            None if adb => None,
            None => std::env::var("URAAM_API_FIXTURE")
                .ok()
                .filter(|path| !path.is_empty()),
        };
        if let Some(path) = fixture {
            return Fixture::load(Path::new(&path))
                .map(Self::Fixture)
                .map_err(|error| SessionError::Fixture { path, error });
        }
        match AdbTransport::discover(Limits::from_env()) {
            Ok(Some(adb)) => Ok(Self::Adb(adb)),
            Ok(None) | Err(_) => Ok(Self::Unavailable(UnavailableTransport {
                engine_version: ENGINE_VERSION.to_owned(),
            })),
        }
    }

    pub fn transport(&self) -> &dyn Transport {
        match self {
            ActiveTransport::Fixture(fixture) => fixture,
            ActiveTransport::Adb(adb) => adb,
            ActiveTransport::Unavailable(unavailable) => unavailable,
        }
    }

    /// Accumulated ADB time, when the real transport was used.
    pub fn transport_time(&self) -> Option<Duration> {
        match self {
            ActiveTransport::Adb(adb) => Some(adb.transport_time()),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum SessionError {
    Fixture { path: String, error: FixtureError },
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionError::Fixture { path, error } => {
                write!(f, "URAAM API fixture unavailable ({path}): {error}")
            }
        }
    }
}

impl std::error::Error for SessionError {}
