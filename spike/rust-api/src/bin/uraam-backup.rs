//! `uraam-backup`: read-only backup creation, restore dry-run and simulated
//! restoration.
//!
//! Three separate modes, never implicit:
//! - `create`: write a restoration list locally (device read-only);
//! - `plan`: dry-run restoration plan;
//! - `simulate`: plan plus scripted responses, never a real install.
//!
//! Effective restoration is deliberately absent: it needs a mutating command
//! and a separate Go from Rom.

#![forbid(unsafe_code)]

use std::path::Path;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use uraam_api::api::{ApiOutput, Body, read_identity, read_package_list};
use uraam_api::apply::ApplyError;
use uraam_api::backup::{Backup, BackupOutcome};
use uraam_api::contract::{EXIT_BACKEND, EXIT_DEVICE, EXIT_ENGINE, EXIT_USAGE, error_body};
use uraam_api::limits::Limits;
use uraam_api::plan::PlanIdentity;
use uraam_api::restore::{
    MAX_SCRIPT_BYTES, RestoreCheck, RestorePlan, RestorePlanError, RestoreRunRequest,
    RestoreScript, RestoreState, execute_guarded, execute_simulated,
};
use uraam_api::reversibility::DeviceCodeSource;
use uraam_api::session::ActiveTransport;
use uraam_api::state::DeviceInventoryState;
use uraam_api::transport::{DeviceProperty, PackageListMode, Session};
use uraam_api::transport_adb::AdbRestoreTransport;

use uraam_api::catalogue_source::CatalogueSource;
use uraam_core::catalogue::Catalogue;
use uraam_core::inventory::InstalledPackages;
use uraam_core::protection::Protection;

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
    mode: String,
    backup: Option<String>,
    script: Option<String>,
    output: Option<String>,
    created_at: Option<String>,
    allow_legacy: bool,
    fixture: Option<String>,
    adb: bool,
    catalogue: Option<String>,
    manifest: Option<String>,
    allow_unpinned: Option<String>,
    confirm: Option<String>,
    journal: Option<String>,
    lock: Option<String>,
    reconcile: Option<String>,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match parse_options(&args) {
        Ok(options) => options,
        Err(message) => return finish(Err(Failure::new(EXIT_USAGE, message))),
    };
    finish(run(&options))
}

fn finish(result: Result<(i32, Value), Failure>) -> ExitCode {
    match result {
        Ok((code, value)) => {
            print_json(&value);
            ExitCode::from(code as u8)
        }
        Err(failure) => {
            print_json(&error_body(&failure.message));
            ExitCode::from(failure.code as u8)
        }
    }
}

fn parse_options(args: &[String]) -> Result<Options, String> {
    let mut options = Options {
        mode: String::new(),
        backup: None,
        script: None,
        output: None,
        created_at: None,
        allow_legacy: false,
        fixture: None,
        adb: false,
        catalogue: None,
        manifest: None,
        allow_unpinned: None,
        confirm: None,
        journal: None,
        lock: None,
        reconcile: None,
    };
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "--backup" => options.backup = Some(next_value(args, &mut index, "--backup")?),
            "--script" => options.script = Some(next_value(args, &mut index, "--script")?),
            "--output" => options.output = Some(next_value(args, &mut index, "--output")?),
            "--created-at" => {
                options.created_at = Some(next_value(args, &mut index, "--created-at")?)
            }
            "--fixture" => options.fixture = Some(next_value(args, &mut index, "--fixture")?),
            "--catalogue" => options.catalogue = Some(next_value(args, &mut index, "--catalogue")?),
            "--manifest" => options.manifest = Some(next_value(args, &mut index, "--manifest")?),
            "--allow-unpinned-catalogue" => {
                options.allow_unpinned =
                    Some(next_value(args, &mut index, "--allow-unpinned-catalogue")?)
            }
            "--confirm" => options.confirm = Some(next_value(args, &mut index, "--confirm")?),
            "--journal" => options.journal = Some(next_value(args, &mut index, "--journal")?),
            "--lock" => options.lock = Some(next_value(args, &mut index, "--lock")?),
            "--reconcile" => options.reconcile = Some(next_value(args, &mut index, "--reconcile")?),
            "--adb" => options.adb = true,
            "--allow-legacy" => options.allow_legacy = true,
            other if other.starts_with("--") => {
                return Err(format!("unknown option: {other}"));
            }
            other => {
                if !options.mode.is_empty() {
                    return Err(format!("unexpected argument: {other}"));
                }
                options.mode = other.to_owned();
            }
        }
        index += 1;
    }
    if options.mode.is_empty() {
        return Err("a mode is required: create, plan, simulate or guarded".to_owned());
    }
    if !matches!(
        options.mode.as_str(),
        "create" | "plan" | "simulate" | "guarded"
    ) {
        return Err(format!("unknown mode: {}", options.mode));
    }
    if options.fixture.is_some() && options.adb {
        return Err("--fixture and --adb are mutually exclusive".to_owned());
    }
    if options.catalogue.is_none() {
        return Err("--catalogue is required".to_owned());
    }
    if options.mode != "create" && options.backup.is_none() {
        return Err("--backup is required for plan, simulate and guarded".to_owned());
    }
    if options.mode == "simulate" && options.script.is_none() {
        return Err("--script is required for simulate".to_owned());
    }
    if options.mode == "guarded" {
        if options.confirm.is_none() {
            return Err("--confirm is required for guarded".to_owned());
        }
        if !options.adb && options.fixture.is_none() {
            return Err("guarded needs --adb or --fixture".to_owned());
        }
        if options.fixture.is_some() && options.script.is_none() {
            return Err("--script is required for guarded with a fixture".to_owned());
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

fn run(options: &Options) -> Result<(i32, Value), Failure> {
    let limits = Limits::from_env();
    let active = ActiveTransport::open(options.fixture.clone(), options.adb)
        .map_err(|error| Failure::new(EXIT_ENGINE, error.to_string()))?;
    let session = Session::new(active.transport());
    let result = (|| {
        let backend = session
            .backend()
            .filter(|backend| backend.available)
            .ok_or_else(|| {
                Failure::new(
                    EXIT_BACKEND,
                    "No active Android device backend is available.",
                )
            })?;
        let identity = read_identity(&session).map_err(api_failure)?;
        let all = read_package_list(&session, PackageListMode::AllIncludingUninstalled, &limits)
            .map_err(api_failure)?;
        let active_packages =
            read_package_list(&session, PackageListMode::All, &limits).map_err(api_failure)?;
        let catalogue_path = options.catalogue.as_deref().expect("checked");
        let manifest = options
            .manifest
            .as_deref()
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                Path::new(catalogue_path)
                    .parent()
                    .unwrap_or(Path::new("."))
                    .join("source.json")
            });
        let source = CatalogueSource::load(
            Path::new(catalogue_path),
            &manifest,
            options.allow_unpinned.as_deref(),
        )
        .map_err(|error| Failure::new(EXIT_DEVICE, format!("cannot load catalogue: {error}")))?;
        let catalogue = source.catalogue();
        let plan_identity = PlanIdentity::from_parts(backend, &identity);

        match options.mode.as_str() {
            "create" => create(
                options,
                &session,
                &plan_identity,
                &all,
                &active_packages,
                catalogue,
            ),
            "plan" => plan(
                options,
                &plan_identity,
                &all,
                &active_packages,
                catalogue,
                active.transport(),
                false,
            ),
            "simulate" => plan(
                options,
                &plan_identity,
                &all,
                &active_packages,
                catalogue,
                active.transport(),
                true,
            ),
            "guarded" => guarded(
                options,
                &active,
                &plan_identity,
                &all,
                &active_packages,
                catalogue,
                source.sha256(),
            ),
            _ => unreachable!("validated"),
        }
    })();
    if std::env::var("URAAM_API_TIMING").as_deref() == Ok("1")
        && let Some(time) = active.transport_time()
    {
        eprintln!("transport_us={}", time.as_micros());
    }
    result
}

fn create(
    options: &Options,
    session: &Session<'_>,
    identity: &PlanIdentity,
    all: &InstalledPackages,
    active: &InstalledPackages,
    catalogue: &Catalogue,
) -> Result<(i32, Value), Failure> {
    let created_at = options.created_at.clone().unwrap_or_else(utc_stamp);
    let device = session.getprop(DeviceProperty::Model);
    let android_version = session.getprop(DeviceProperty::Release);
    match Backup::from_data(
        identity,
        device,
        android_version,
        all,
        active,
        catalogue.revision(),
        &created_at,
    ) {
        BackupOutcome::NothingToBackup => Ok((
            0,
            json!({
                "status": "empty",
                "message": "No disabled or user-uninstalled packages were found."
            }),
        )),
        BackupOutcome::Created(backup) => {
            let path = options.output.clone().unwrap_or_else(|| {
                format!("Configs/backup-restore/Uraam_Restoration_List_{created_at}.json")
            });
            backup
                .write_atomic(Path::new(&path))
                .map_err(|error| Failure::new(1, error.to_string()))?;
            Ok((
                0,
                json!({
                    "status": "created",
                    "path": path,
                    "apps": backup.apps.len(),
                    "integrity": "sha256"
                }),
            ))
        }
    }
}

fn plan(
    options: &Options,
    identity: &PlanIdentity,
    all: &InstalledPackages,
    active: &InstalledPackages,
    catalogue: &Catalogue,
    transport: &dyn uraam_api::transport::Transport,
    simulate: bool,
) -> Result<(i32, Value), Failure> {
    let path = options.backup.as_deref().expect("checked");
    let backup = Backup::read(Path::new(path))
        .map_err(|error| Failure::new(EXIT_DEVICE, format!("cannot read backup: {error}")))?;
    let restore = match RestorePlan::build(
        &backup,
        identity,
        all,
        active,
        catalogue,
        Protection::URAAM,
        &RestoreCheck {
            code: &DeviceCodeSource::new(transport),
            allow_legacy: options.allow_legacy,
        },
    ) {
        Ok(restore) => restore,
        Err(RestorePlanError::Stale(reasons)) => {
            return Ok((
                1,
                json!({
                    "status": "stale",
                    "reasons": reasons.iter().map(|reason| reason.as_str()).collect::<Vec<_>>()
                }),
            ));
        }
        Err(RestorePlanError::LegacyUnverified) => {
            return Ok((
                1,
                json!({
                    "status": "legacy_unverified",
                    "message": "Backup has no identity or integrity metadata; pass --allow-legacy to plan from it."
                }),
            ));
        }
        Err(RestorePlanError::Script(message)) => {
            return Err(Failure::new(EXIT_USAGE, message));
        }
    };
    if !simulate {
        return Ok((0, restore.to_json()));
    }
    let mut script = read_restore_script(options)?;
    Ok((0, execute_simulated(&restore, &mut script).to_json()))
}

fn read_restore_script(options: &Options) -> Result<RestoreScript, Failure> {
    let script_path = options.script.as_deref().expect("checked");
    let metadata = std::fs::metadata(script_path)
        .map_err(|error| Failure::new(EXIT_DEVICE, format!("cannot read script: {error}")))?;
    if metadata.len() > MAX_SCRIPT_BYTES {
        return Err(Failure::new(EXIT_DEVICE, "restore script is too large"));
    }
    let text = std::fs::read_to_string(script_path)
        .map_err(|error| Failure::new(EXIT_DEVICE, format!("cannot read script: {error}")))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|error| Failure::new(EXIT_DEVICE, format!("invalid script JSON: {error}")))?;
    RestoreScript::from_json(&value).map_err(|error| Failure::new(EXIT_USAGE, error.to_string()))
}

fn guarded(
    options: &Options,
    active: &ActiveTransport,
    identity: &PlanIdentity,
    all: &InstalledPackages,
    active_packages: &InstalledPackages,
    catalogue: &Catalogue,
    catalogue_sha256: &str,
) -> Result<(i32, Value), Failure> {
    let path = options.backup.as_deref().expect("checked");
    let backup = Backup::read(Path::new(path))
        .map_err(|error| Failure::new(EXIT_DEVICE, format!("cannot read backup: {error}")))?;
    let restore = match RestorePlan::build(
        &backup,
        identity,
        all,
        active_packages,
        catalogue,
        Protection::URAAM,
        &RestoreCheck {
            code: &DeviceCodeSource::new(active.transport()),
            allow_legacy: options.allow_legacy,
        },
    ) {
        Ok(restore) => restore,
        Err(RestorePlanError::Stale(reasons)) => {
            return Ok((
                1,
                json!({
                    "status": "stale",
                    "reasons": reasons.iter().map(|reason| reason.as_str()).collect::<Vec<_>>()
                }),
            ));
        }
        Err(RestorePlanError::LegacyUnverified) => {
            return Ok((
                1,
                json!({
                    "status": "legacy_unverified",
                    "message": "Backup has no identity or integrity metadata; pass --allow-legacy to plan from it."
                }),
            ));
        }
        Err(RestorePlanError::Script(message)) => {
            return Err(Failure::new(EXIT_USAGE, message));
        }
    };
    let journal = options
        .journal
        .clone()
        .unwrap_or_else(|| "Logs/debloat/active-operation.json".to_owned());
    let lock = options
        .lock
        .clone()
        .unwrap_or_else(|| "Logs/debloat/apply.lock".to_owned());
    let request = RestoreRunRequest {
        plan: &restore,
        lock_path: Path::new(&lock),
        journal_path: Path::new(&journal),
        identity,
        catalogue_revision: catalogue.revision(),
        catalogue_sha256,
        backup_path: path,
        backup_sha256: backup
            .document
            .pointer("/integrity/value")
            .and_then(Value::as_str),
        code: &DeviceCodeSource::new(active.transport()),
        reconcile: options.reconcile.as_deref(),
        confirmation: options.confirm.as_deref().expect("checked"),
    };
    let limits = Limits::from_env();
    let refresh = || -> Result<RestoreState, ApplyError> {
        let session = Session::new(active.transport());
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
        Ok(RestoreState {
            identity: PlanIdentity::from_parts(backend, &identity),
            inventory: DeviceInventoryState {
                all,
                active,
                disabled,
            },
        })
    };
    let report = match active {
        ActiveTransport::Adb(adb) => {
            if options.script.is_some() {
                return Err(Failure::new(
                    EXIT_USAGE,
                    "--script is only for the simulated transport",
                ));
            }
            let mut transport = AdbRestoreTransport::new(adb);
            execute_guarded(request, refresh, &mut transport)
        }
        _ => {
            let mut script = read_restore_script(options)?;
            execute_guarded(request, refresh, &mut script)
        }
    }
    .map_err(|error| Failure::new(error.code(), error.to_string()))?;
    Ok((0, report.to_json()))
}

fn api_failure(output: ApiOutput) -> Failure {
    let message = match output.body {
        Body::Json(value) => value
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("URAAM API error")
            .to_owned(),
        Body::Text(text) => text,
    };
    Failure::new(output.code, message)
}

fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_owned())
    );
}

/// UTC timestamp in the Bash file-name shape `YYYYmmdd_HHMMSS`.
pub fn utc_stamp() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let days = (seconds / 86_400) as i64;
    let remainder = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}_{:02}{:02}{:02}",
        remainder / 3600,
        (remainder % 3600) / 60,
        remainder % 60
    )
}

/// Howard Hinnant's civil-from-days, for a dependency-free UTC timestamp.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_match_known_values() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(civil_from_days(20_000), (2024, 10, 4));
        // 2023-11-14 22:13:20 UTC
        assert_eq!(civil_from_days(1_700_000_000 / 86_400), (2023, 11, 14));
    }

    #[test]
    fn stamp_shape_is_the_bash_file_name_shape() {
        let stamp = utc_stamp();
        assert_eq!(stamp.len(), 15);
        assert_eq!(stamp.as_bytes()[8], b'_');
        assert!(stamp.chars().all(|c| c.is_ascii_digit() || c == '_'));
    }
}
