//! `uraam-api-rs`: read-only JSON API CLI.
//!
//! Two data sources: a bounded fixture (simulated transport, used by tests and
//! by the Termux smoke) or the real ADB transport (`--adb`, the default).
//! Shizuku and root are not implemented here: they would need a privilege
//! path this step does not prove.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use uraam_api::api::{ApiOutput, execute, preflight};
use uraam_api::cli::parse;
use uraam_api::contract::{ENGINE_VERSION, EXIT_ENGINE, EXIT_USAGE, error_body};
use uraam_api::fixture::Fixture;
use uraam_api::limits::Limits;
use uraam_api::transport::UnavailableTransport;
use uraam_api::transport_adb::AdbTransport;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let invocation = match parse(&args) {
        Ok(invocation) => invocation,
        Err(error) => {
            print_json(&error_body(error.message()));
            return ExitCode::from(EXIT_USAGE as u8);
        }
    };
    let command = &invocation.command;

    if let Some(output) = preflight(command) {
        print!("{}", output.render());
        return ExitCode::from(output.code as u8);
    }

    let limits = Limits::from_env();
    let environment_fixture = || {
        std::env::var("URAAM_API_FIXTURE")
            .ok()
            .filter(|path| !path.is_empty())
    };
    let fixture_path = match &invocation.fixture {
        Some(path) => Some(path.clone()),
        None if invocation.adb => None,
        None => environment_fixture(),
    };

    if let Some(path) = fixture_path {
        let fixture = match Fixture::load(&PathBuf::from(&path)) {
            Ok(fixture) => fixture,
            Err(error) => {
                print_json(&error_body(&format!(
                    "URAAM API fixture unavailable ({path}): {error}"
                )));
                return ExitCode::from(EXIT_ENGINE as u8);
            }
        };
        return finish(execute(command, &fixture, &limits), None);
    }

    match AdbTransport::discover(limits) {
        Ok(Some(adb)) => {
            let output = execute(command, &adb, &limits);
            finish(output, Some(adb.transport_time()))
        }
        Ok(None) | Err(_) => {
            let unavailable = UnavailableTransport {
                engine_version: ENGINE_VERSION.to_owned(),
            };
            finish(execute(command, &unavailable, &limits), None)
        }
    }
}

fn finish(output: ApiOutput, transport_time: Option<Duration>) -> ExitCode {
    print!("{}", output.render());
    if std::env::var("URAAM_API_TIMING").as_deref() == Ok("1")
        && let Some(time) = transport_time
    {
        eprintln!("transport_us={}", time.as_micros());
    }
    ExitCode::from(output.code as u8)
}

fn print_json(value: &serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_owned())
    );
}
