//! `uraam-api-rs`: read-only JSON API CLI.
//!
//! Two data sources: a bounded fixture (simulated transport, used by tests and
//! by the Termux smoke) or the real ADB transport (`--adb`, the default).
//! Shizuku and root are not implemented here: they would need a privilege
//! path this step does not prove.

#![forbid(unsafe_code)]

use std::process::ExitCode;
use std::time::Duration;

use uraam_api::api::{ApiOutput, execute, preflight};
use uraam_api::cli::parse;
use uraam_api::contract::{EXIT_ENGINE, EXIT_USAGE, error_body};
use uraam_api::limits::Limits;
use uraam_api::session::ActiveTransport;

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
    let active = match ActiveTransport::open(invocation.fixture.clone(), invocation.adb) {
        Ok(active) => active,
        Err(error) => {
            print_json(&error_body(&error.to_string()));
            return ExitCode::from(EXIT_ENGINE as u8);
        }
    };
    let output = execute(command, active.transport(), &limits);
    finish(output, active.transport_time())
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
