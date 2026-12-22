//! `uraam-plan`: compute or revalidate a read-only operation plan.
//!
//! It never applies anything: the output is a dry-run plan, and the only
//! device commands it can issue are the read-only ones of the closed
//! `DeviceCommand` whitelist.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::Value;

use uraam_api::api::{read_identity, read_inventory};
use uraam_api::contract::{EXIT_BACKEND, EXIT_DEVICE, EXIT_ENGINE, EXIT_USAGE, error_body};
use uraam_api::plan::{Plan, PlanAction, PlanIdentity, PlanInputs, PlanSnapshot, current_snapshot};
use uraam_api::session::ActiveTransport;
use uraam_api::transport::Session;

use uraam_api::catalogue_source::CatalogueSource;
use uraam_api::reversibility::DeviceReversibility;
use uraam_core::catalogue::Catalogue;
use uraam_core::profile_loader::load_profile_packages;
use uraam_core::protection::Protection;

const MAX_PLAN_FILE_BYTES: u64 = 64 * 1024 * 1024;

struct Options {
    profile: Option<String>,
    catalogue: Option<String>,
    manifest: Option<String>,
    allow_unpinned: Option<String>,
    fixture: Option<String>,
    adb: bool,
    action: String,
    selection: Option<String>,
    check: Option<String>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match parse_options(&args) {
        Ok(options) => options,
        Err(message) => return fail(EXIT_USAGE, &message),
    };
    let limits = uraam_api::limits::Limits::from_env();
    let active = match ActiveTransport::open(options.fixture.clone(), options.adb) {
        Ok(active) => active,
        Err(error) => return fail(EXIT_ENGINE, &error.to_string()),
    };
    let transport = active.transport();
    let session = Session::new(transport);
    let Some(backend) = session.backend().filter(|backend| backend.available) else {
        return fail(
            EXIT_BACKEND,
            "No active Android device backend is available.",
        );
    };
    let identity = match read_identity(&session) {
        Ok(identity) => identity,
        Err(output) => return emit(output.code, output_json(&output)),
    };
    let inventory = match read_inventory(&session, &limits) {
        Ok(inventory) => inventory,
        Err(output) => return emit(output.code, output_json(&output)),
    };
    let catalogue_path = PathBuf::from(options.catalogue.as_deref().expect("required"));
    let manifest = options
        .manifest
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            catalogue_path
                .parent()
                .unwrap_or(Path::new("."))
                .join("source.json")
        });
    let source = match CatalogueSource::load(
        &catalogue_path,
        &manifest,
        options.allow_unpinned.as_deref(),
    ) {
        Ok(source) => source,
        Err(error) => return fail(EXIT_DEVICE, &error.to_string()),
    };
    let catalogue = source.catalogue();

    let plan_identity = PlanIdentity::from_parts(backend, &identity);

    let result = if let Some(plan_path) = &options.check {
        check_saved_plan(
            Path::new(plan_path),
            plan_identity,
            &inventory,
            catalogue.revision(),
            source.sha256(),
        )
    } else {
        build_plan(
            &options,
            plan_identity,
            &inventory,
            catalogue,
            source.sha256(),
            transport,
        )
    };

    let result = match result {
        Ok(result) => result,
        Err(failure) => return fail(failure.code, &failure.message),
    };
    let code = print(&result);
    print_timing(&active);
    ExitCode::from(code as u8)
}

struct Failure {
    code: i32,
    message: String,
}

fn failure(code: i32, message: impl Into<String>) -> Failure {
    Failure {
        code,
        message: message.into(),
    }
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        profile: None,
        catalogue: None,
        manifest: None,
        allow_unpinned: None,
        fixture: None,
        adb: false,
        action: "uninstall".to_owned(),
        selection: None,
        check: None,
    };
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--profile" => options.profile = Some(next_value(args, &mut index, "--profile")?),
            "--catalogue" => options.catalogue = Some(next_value(args, &mut index, "--catalogue")?),
            "--manifest" => options.manifest = Some(next_value(args, &mut index, "--manifest")?),
            "--allow-unpinned-catalogue" => {
                options.allow_unpinned =
                    Some(next_value(args, &mut index, "--allow-unpinned-catalogue")?)
            }
            "--fixture" => options.fixture = Some(next_value(args, &mut index, "--fixture")?),
            "--selection" => options.selection = Some(next_value(args, &mut index, "--selection")?),
            "--action" => options.action = next_value(args, &mut index, "--action")?,
            "--check" => options.check = Some(next_value(args, &mut index, "--check")?),
            "--adb" => options.adb = true,
            other => return Err(format!("unknown option: {other}")),
        }
        index += 1;
    }
    if options.fixture.is_some() && options.adb {
        return Err("--fixture and --adb are mutually exclusive".to_owned());
    }
    if options.catalogue.is_none() {
        return Err("--catalogue is required".to_owned());
    }
    if options.check.is_none() && options.profile.is_none() {
        return Err("--profile is required unless --check is used".to_owned());
    }
    if PlanAction::parse(&options.action).is_none() {
        return Err(format!("invalid action: {}", options.action));
    }
    Ok(options)
}

fn next_value(args: &[String], index: &mut usize, name: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{name} needs a value"))
}

fn build_plan(
    options: &Options,
    identity: PlanIdentity,
    inventory: &uraam_core::inventory::InstalledPackages,
    catalogue: &Catalogue,
    catalogue_sha256: &str,
    transport: &dyn uraam_api::transport::Transport,
) -> Result<Value, Failure> {
    let profile = options.profile.as_deref().expect("checked");
    let packages = load_profile_packages(Path::new(profile))
        .map_err(|error| failure(EXIT_DEVICE, format!("cannot load profile: {error}")))?;
    let action = PlanAction::parse(&options.action).expect("checked");
    let plan = Plan::build(PlanInputs {
        profile: Some(profile.to_owned()),
        packages: &packages,
        installed: inventory,
        catalogue,
        catalogue_sha256,
        reversibility: &DeviceReversibility::new(transport),
        protection: Protection::URAAM,
        action,
        selection: options.selection.as_deref(),
        identity,
    })
    .map_err(|error| failure(EXIT_USAGE, error.to_string()))?;
    Ok(plan.to_json())
}

fn check_saved_plan(
    path: &Path,
    identity: PlanIdentity,
    inventory: &uraam_core::inventory::InstalledPackages,
    catalogue_revision: &str,
    catalogue_sha256: &str,
) -> Result<Value, Failure> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| failure(EXIT_DEVICE, format!("cannot read saved plan: {error}")))?;
    if metadata.len() > MAX_PLAN_FILE_BYTES {
        return Err(failure(EXIT_DEVICE, "saved plan is too large"));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| failure(EXIT_DEVICE, format!("cannot read saved plan: {error}")))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| failure(EXIT_DEVICE, format!("invalid saved plan JSON: {error}")))?;
    let saved =
        PlanSnapshot::from_json(&value).map_err(|error| failure(EXIT_DEVICE, error.to_string()))?;
    let current = current_snapshot(identity, inventory, catalogue_revision, catalogue_sha256);
    let state = saved.check(&current);
    Ok(state.to_json())
}

fn print(value: &Value) -> i32 {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_owned())
    );
    match value.get("status").and_then(Value::as_str) {
        Some("stale") => 1,
        _ => 0,
    }
}

fn print_timing(active: &ActiveTransport) {
    if std::env::var("URAAM_API_TIMING").as_deref() == Ok("1")
        && let Some(time) = active.transport_time()
    {
        eprintln!("transport_us={}", time.as_micros());
    }
}

fn emit(code: i32, value: Value) -> ExitCode {
    print(&value);
    ExitCode::from(code as u8)
}

fn fail(code: i32, message: &str) -> ExitCode {
    print_json(&error_body(message));
    ExitCode::from(code as u8)
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_owned())
    );
}

fn output_json(output: &uraam_api::api::ApiOutput) -> Value {
    match &output.body {
        uraam_api::api::Body::Json(value) => value.clone(),
        uraam_api::api::Body::Text(text) => Value::String(text.clone()),
    }
}
