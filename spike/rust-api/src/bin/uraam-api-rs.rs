//! `uraam-api-rs`: read-only JSON API CLI over a simulated device session.
//!
//! No command execution, no transport, no writes. The fixture file is the
//! only input.

#![forbid(unsafe_code)]

use std::path::PathBuf;
use std::process::ExitCode;

use uraam_api::api::{execute, preflight};
use uraam_api::cli::parse;
use uraam_api::contract::{EXIT_ENGINE, EXIT_USAGE, error_body};
use uraam_api::fixture::Fixture;
use uraam_api::limits::Limits;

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

    let path = match invocation
        .fixture
        .or_else(|| std::env::var("URAAM_API_FIXTURE").ok())
    {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => {
            print_json(&error_body(
                "URAAM API fixture not found: pass --fixture FILE or set URAAM_API_FIXTURE",
            ));
            return ExitCode::from(EXIT_ENGINE as u8);
        }
    };
    let fixture = match Fixture::load(&path) {
        Ok(fixture) => fixture,
        Err(error) => {
            print_json(&error_body(&format!(
                "URAAM API fixture unavailable ({}): {error}",
                path.display()
            )));
            return ExitCode::from(EXIT_ENGINE as u8);
        }
    };
    let limits = Limits::from_env();
    let output = execute(command, &fixture, &limits);
    print!("{}", output.render());
    ExitCode::from(output.code as u8)
}

fn print_json(value: &serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_owned())
    );
}
