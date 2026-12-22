//! `uraam-apply`: simulated apply over a saved plan and backup.
//!
//! It never mutates a device: the apply transport is scripted, and the real
//! ADB transport is used only to re-read identity and inventories after the
//! lock. Effective apply needs a separate Go from Rom.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::Value;

use uraam_api::api::{read_identity, read_package_list};
#[cfg(feature = "simulation")]
use uraam_api::apply::SimulatedApplyTransport;
use uraam_api::apply::{ApplyError, ApplyPlanView, ApplyRequest, ApplyState, apply};
use uraam_api::backup::Backup;
use uraam_api::catalogue_source::CatalogueSource;
use uraam_api::contract::{EXIT_ENGINE, EXIT_USAGE, error_body};
use uraam_api::limits::Limits;
use uraam_api::plan::PlanIdentity;
use uraam_api::reversibility::{DeviceReversibility, Reversibility, ReversibilitySource};
use uraam_api::session::ActiveTransport;
use uraam_api::state::DeviceInventoryState;
use uraam_api::transport::{PackageListMode, Session};
use uraam_api::transport_adb::AdbApplyTransport;

#[cfg(feature = "simulation")]
use uraam_core::inventory::InstalledPackages;
#[cfg(feature = "simulation")]
use uraam_core::package::{PackageGrammar, PackageId};

#[cfg(feature = "simulation")]
const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;
const MAX_PLAN_BYTES: u64 = 64 * 1024 * 1024;

struct Failure {
    code: i32,
    message: String,
}

impl Failure {
    fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

struct Options {
    plan: Option<String>,
    backup: Option<String>,
    catalogue: Option<String>,
    manifest: Option<String>,
    allow_unpinned: Option<String>,
    fixture: Option<String>,
    adb: bool,
    script: Option<String>,
    confirmation: Option<String>,
    reconcile: Option<String>,
    allow_conditional: bool,
    journal: Option<String>,
    lock: Option<String>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match parse_options(&args) {
        Ok(options) => options,
        Err(message) => return finish(Err(Failure::new(EXIT_USAGE, message))),
    };
    finish(run(&options))
}

fn finish(result: Result<Value, Failure>) -> ExitCode {
    match result {
        Ok(value) => {
            print_json(&value);
            ExitCode::SUCCESS
        }
        Err(failure) => {
            print_json(&error_body(&failure.message));
            ExitCode::from(failure.code as u8)
        }
    }
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        plan: None,
        backup: None,
        catalogue: None,
        manifest: None,
        allow_unpinned: None,
        fixture: None,
        adb: false,
        script: None,
        confirmation: None,
        reconcile: None,
        allow_conditional: false,
        journal: None,
        lock: None,
    };
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--plan" => options.plan = Some(next_value(args, &mut index, "--plan")?),
            "--backup" => options.backup = Some(next_value(args, &mut index, "--backup")?),
            "--catalogue" => options.catalogue = Some(next_value(args, &mut index, "--catalogue")?),
            "--manifest" => options.manifest = Some(next_value(args, &mut index, "--manifest")?),
            "--allow-unpinned-catalogue" => {
                options.allow_unpinned =
                    Some(next_value(args, &mut index, "--allow-unpinned-catalogue")?)
            }
            "--fixture" => options.fixture = Some(next_value(args, &mut index, "--fixture")?),
            "--script" => options.script = Some(next_value(args, &mut index, "--script")?),
            "--confirm" => options.confirmation = Some(next_value(args, &mut index, "--confirm")?),
            "--reconcile" => options.reconcile = Some(next_value(args, &mut index, "--reconcile")?),
            "--allow-conditional" => options.allow_conditional = true,
            "--journal" => options.journal = Some(next_value(args, &mut index, "--journal")?),
            "--lock" => options.lock = Some(next_value(args, &mut index, "--lock")?),
            "--adb" => options.adb = true,
            other => return Err(format!("unknown option: {other}")),
        }
        index += 1;
    }
    if options.fixture.is_some() && options.adb {
        return Err("--fixture and --adb are mutually exclusive".to_owned());
    }
    for (name, value) in [
        ("--plan", &options.plan),
        ("--backup", &options.backup),
        ("--catalogue", &options.catalogue),
        ("--confirm", &options.confirmation),
    ] {
        if value.is_none() {
            return Err(format!("{name} is required"));
        }
    }
    Ok(options)
}

fn next_value(args: &[String], index: &mut usize, name: &str) -> Result<String, String> {
    *index += 1;
    args.get(*index)
        .cloned()
        .ok_or_else(|| format!("{name} needs a value"))
}

fn run(options: &Options) -> Result<Value, Failure> {
    let plan_value = read_json(
        Path::new(options.plan.as_deref().expect("checked")),
        MAX_PLAN_BYTES,
    )
    .map_err(|message| Failure::new(EXIT_ENGINE, message))?;
    let plan = ApplyPlanView::from_json(&plan_value).map_err(apply_failure)?;
    let backup = Backup::read(Path::new(options.backup.as_deref().expect("checked")))
        .map_err(|error| Failure::new(EXIT_ENGINE, format!("cannot read backup: {error}")))?;
    let catalogue_path = PathBuf::from(options.catalogue.as_deref().expect("checked"));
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
    let source = CatalogueSource::load(
        &catalogue_path,
        &manifest,
        options.allow_unpinned.as_deref(),
    )
    .map_err(|error| Failure::new(EXIT_ENGINE, error.to_string()))?;
    let catalogue = source.catalogue();
    let active = ActiveTransport::open(options.fixture.clone(), options.adb)
        .map_err(|error| Failure::new(EXIT_ENGINE, error.to_string()))?;
    let limits = Limits::from_env();
    let read_transport = active.transport();
    let refresh = || -> Result<ApplyState, ApplyError> {
        let session = Session::new(read_transport);
        let backend = session
            .backend()
            .filter(|backend| backend.available)
            .ok_or_else(|| ApplyError::StateRefresh("no active backend".to_owned()))?;
        let identity =
            read_identity(&session).map_err(|output| ApplyError::StateRefresh(output.render()))?;
        let all = read_package_list(&session, PackageListMode::AllIncludingUninstalled, &limits)
            .map_err(|output| ApplyError::StateRefresh(output.render()))?;
        let active = read_package_list(&session, PackageListMode::All, &limits)
            .map_err(|output| ApplyError::StateRefresh(output.render()))?;
        let disabled = read_package_list(&session, PackageListMode::Disabled, &limits)
            .map_err(|output| ApplyError::StateRefresh(output.render()))?;
        Ok(ApplyState {
            identity: PlanIdentity::from_parts(backend, &identity),
            inventory: DeviceInventoryState {
                all,
                active,
                disabled,
            },
            catalogue_revision: catalogue.revision().to_owned(),
            catalogue_sha256: source.sha256().to_owned(),
            // Read under the lock: the plan's verdict must still hold.
            reversibility: plan
                .operations()
                .iter()
                .map(|(package, _)| {
                    (
                        package.clone(),
                        DeviceReversibility::new(read_transport).evaluate(package),
                    )
                })
                .collect(),
        })
    };
    let journal = options
        .journal
        .clone()
        .unwrap_or_else(|| "Logs/debloat/active-operation.json".to_owned());
    let lock = options
        .lock
        .clone()
        .unwrap_or_else(|| "Logs/debloat/apply.lock".to_owned());
    let request = ApplyRequest {
        plan: &plan,
        backup: &backup,
        backup_path: options.backup.as_deref().expect("checked"),
        catalogue,
        lock_path: Path::new(&lock),
        journal_path: Path::new(&journal),
        confirmation: options.confirmation.as_deref().expect("checked"),
        reconcile: options.reconcile.as_deref(),
        allow_conditional: options.allow_conditional,
    };
    let conditional: Vec<&str> = plan
        .operations()
        .iter()
        .filter(|(package, _)| {
            matches!(
                plan.reversibility(package),
                Some(Reversibility::Conditional { .. })
            )
        })
        .map(|(package, _)| package.as_str())
        .collect();
    if !conditional.is_empty() {
        eprintln!(
            "WARNING: conditional reversibility for {}: the APK may be deleted by the uninstall and the restore is not guaranteed.",
            conditional.join(", ")
        );
    }
    let report = match &active {
        ActiveTransport::Adb(adb) => {
            if options.script.is_some() {
                return Err(Failure::new(
                    EXIT_USAGE,
                    "--script is only for the simulated transport",
                ));
            }
            let mut transport = AdbApplyTransport::new(adb);
            apply(request, refresh, &mut transport).map_err(apply_failure)?
        }
        _ => {
            #[cfg(not(feature = "simulation"))]
            {
                return Err(Failure::new(
                    EXIT_USAGE,
                    "the simulated transport is not available in this build",
                ));
            }
            #[cfg(feature = "simulation")]
            {
                let script_path = options.script.as_deref().ok_or_else(|| {
                    Failure::new(EXIT_USAGE, "--script is required with a fixture")
                })?;
                let script_value = read_json(Path::new(script_path), MAX_SCRIPT_BYTES)
                    .map_err(|message| Failure::new(EXIT_ENGINE, message))?;
                let initial_state = initial_state(&script_value).map_err(apply_failure)?;
                let mut transport =
                    SimulatedApplyTransport::from_json(&script_value, initial_state)
                        .map_err(|message| Failure::new(EXIT_USAGE, message))?;
                apply(request, refresh, &mut transport).map_err(apply_failure)?
            }
        }
    };
    if std::env::var("URAAM_API_TIMING").as_deref() == Ok("1")
        && let Some(time) = active.transport_time()
    {
        eprintln!("transport_us={}", time.as_micros());
    }
    Ok(report.to_json())
}

fn apply_failure(error: ApplyError) -> Failure {
    let message = error
        .to_json()
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("apply refused")
        .to_owned();
    Failure::new(error.code(), message)
}

#[cfg(feature = "simulation")]
fn initial_state(value: &Value) -> Result<DeviceInventoryState, ApplyError> {
    if let Some(initial) = value.get("initial") {
        return Ok(DeviceInventoryState {
            all: parse_inventory_list(initial.get("all"), "initial.all")?,
            active: parse_inventory_list(initial.get("active"), "initial.active")?,
            disabled: parse_inventory_list(initial.get("disabled"), "initial.disabled")?,
        });
    }
    // Compatibility with the first script shape: active only, all = active.
    let active = parse_inventory_list(value.get("initial_active"), "initial_active")?;
    Ok(DeviceInventoryState {
        all: active.clone(),
        active,
        disabled: InstalledPackages::default(),
    })
}

#[cfg(feature = "simulation")]
fn parse_inventory_list(
    value: Option<&Value>,
    field: &str,
) -> Result<InstalledPackages, ApplyError> {
    let Some(value) = value else {
        return Ok(InstalledPackages::default());
    };
    let list = value
        .as_array()
        .ok_or_else(|| ApplyError::InvalidPlan(format!("'{field}' must be an array")))?;
    let mut packages = Vec::new();
    for item in list {
        let name = item
            .as_str()
            .ok_or_else(|| ApplyError::InvalidPlan(format!("'{field}' entries must be strings")))?;
        packages.push(
            PackageId::parse(name, PackageGrammar::Inventory).map_err(|_| {
                ApplyError::InvalidPlan(format!("invalid package in {field}: {name:?}"))
            })?,
        );
    }
    Ok(InstalledPackages::from_packages(packages))
}

fn read_json(path: &Path, limit: u64) -> Result<Value, String> {
    let metadata = std::fs::metadata(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    if metadata.len() > limit {
        return Err(format!("{} is too large", path.display()));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|error| format!("invalid JSON in {}: {error}", path.display()))
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_owned())
    );
}
