//! Read-only API commands, mirroring `uraam-api.sh`.
//!
//! Every command is a pure function of the simulated device session and the
//! output limits. There is no transport, no process, and no write path.

use serde_json::{Map, Value, json};

use uraam_core::inventory::InstalledPackages;
use uraam_core::package::{PackageGrammar, PackageId};

use crate::contract::{
    EXIT_BACKEND, EXIT_DEVICE, EXIT_LIMIT, EXIT_USAGE, MSG_INVALID_PACKAGE,
    MSG_INVENTORY_TOO_LARGE, MSG_INVENTORY_UNRELIABLE, MSG_NO_BACKEND, MSG_PACKAGE_NOT_INSTALLED,
    MSG_PATHS_UNAVAILABLE, MSG_UNSUPPORTED, error_body, usage,
};
use crate::device;
use crate::fixture::{Backend, Fixture};
use crate::limits::{CaptureError, Limits, capture};
use crate::package_info::{
    ComponentSection, parse_apk_paths, parse_component_section, parse_requested_permissions,
    parse_version_code, parse_version_name,
};

/// The stdout of one API call.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Body {
    Json(Value),
    Text(String),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApiOutput {
    pub code: i32,
    pub body: Body,
}

impl ApiOutput {
    pub fn error(code: i32, message: &str) -> Self {
        Self {
            code,
            body: Body::Json(error_body(message)),
        }
    }

    fn json(code: i32, value: Value) -> Self {
        Self {
            code,
            body: Body::Json(value),
        }
    }

    /// Render stdout exactly as the CLI does (one trailing newline).
    pub fn render(&self) -> String {
        let mut text = match &self.body {
            Body::Json(value) => {
                serde_json::to_string_pretty(value).unwrap_or_else(|_| "null".to_owned())
            }
            Body::Text(text) => text.clone(),
        };
        if !text.ends_with('\n') {
            text.push('\n');
        }
        text
    }
}

/// Validate the command shape before any fixture is loaded, exactly in the
/// order of the Bash API (argument, command, package id, then engine/backend).
/// Returns `Some` when the answer does not need a device session.
pub fn preflight(command: &str) -> Option<ApiOutput> {
    match command {
        "-h" | "--help" | "help" => Some(ApiOutput {
            code: 0,
            body: Body::Text(usage()),
        }),
        "device-info" | "list-packages" => None,
        _ => match command.strip_prefix("package-info:") {
            Some(package) if PackageId::parse(package, PackageGrammar::Inventory).is_ok() => None,
            Some(_) => Some(ApiOutput::error(EXIT_USAGE, MSG_INVALID_PACKAGE)),
            None => Some(ApiOutput::error(EXIT_USAGE, MSG_UNSUPPORTED)),
        },
    }
}

/// Execute exactly one API command.
pub fn execute(command: &str, fixture: &Fixture, limits: &Limits) -> ApiOutput {
    if let Some(output) = preflight(command) {
        return output;
    }

    let Some(backend) = fixture.usable_backend() else {
        if command == "device-info" {
            return ApiOutput::json(
                0,
                json!({
                    "status": "disconnected",
                    "version": fixture.engine_version(),
                    "backend": null,
                    "serial": null,
                    "model": null,
                    "oem": "unknown",
                    "rom": null
                }),
            );
        }
        return ApiOutput::error(EXIT_BACKEND, MSG_NO_BACKEND);
    };

    match command {
        "device-info" => device_info(fixture, backend),
        "list-packages" => list_packages(fixture, backend, limits),
        _ => package_info(command, fixture, backend, limits),
    }
}

fn device_info(fixture: &Fixture, backend: &Backend) -> ApiOutput {
    let getprop = |property: &str| fixture.getprop(property);
    let model = device::device_model(getprop);
    let (rom, rom_version) = device::rom_info(getprop);
    let oem = device::oem_family(getprop);
    ApiOutput::json(
        0,
        json!({
            "status": "connected",
            "version": fixture.engine_version(),
            "backend": backend.kind.as_str(),
            "serial": serial_or_null(backend),
            "model": model,
            "oem": oem,
            "rom": {"name": rom, "version": rom_version}
        }),
    )
}

fn list_packages(fixture: &Fixture, backend: &Backend, limits: &Limits) -> ApiOutput {
    let active_raw = match capture(&fixture.run("pm list packages --user 0"), limits.inventory) {
        Ok(raw) => raw,
        Err(error) if error.as_status() == 126 => {
            return ApiOutput::error(EXIT_LIMIT, MSG_INVENTORY_TOO_LARGE);
        }
        Err(_) => return ApiOutput::error(EXIT_DEVICE, MSG_INVENTORY_UNRELIABLE),
    };
    let active = match InstalledPackages::parse_pm_output(&active_raw, false) {
        Ok(packages) => packages,
        Err(_) => return ApiOutput::error(EXIT_DEVICE, MSG_INVENTORY_UNRELIABLE),
    };
    // Classification is best-effort: any failure is an empty subset.
    let system = best_effort_subset(fixture, "pm list packages -s --user 0", limits.inventory);
    let user = best_effort_subset(fixture, "pm list packages -3 --user 0", limits.inventory);

    let packages: Vec<String> = active.iter().map(|p| p.as_str().to_owned()).collect();
    let mut types = Map::new();
    let mut system_count = 0usize;
    let mut user_count = 0usize;
    let mut unclassified_count = 0usize;
    for package in &packages {
        let key = PackageId::parse_inventory(package).expect("inventory ids are valid");
        let is_system = system.contains(&key);
        let is_user = user.contains(&key);
        let kind = if is_system && !is_user {
            system_count += 1;
            "system"
        } else if is_user && !is_system {
            user_count += 1;
            "user"
        } else {
            unclassified_count += 1;
            "unknown"
        };
        types.insert(package.to_string(), Value::String(kind.to_owned()));
    }
    ApiOutput::json(
        0,
        json!({
            "status": "ok",
            "backend": backend.kind.as_str(),
            "serial": serial_or_null(backend),
            "user": 0,
            "count": packages.len(),
            "packages": packages,
            "package_types": types,
            "classification_available": unclassified_count == 0,
            "system_count": system_count,
            "user_count": user_count,
            "unclassified_count": unclassified_count
        }),
    )
}

fn best_effort_subset(fixture: &Fixture, command: &str, limit: usize) -> InstalledPackages {
    match capture(&fixture.run(command), limit) {
        Ok(raw) => InstalledPackages::parse_pm_output(&raw, true).unwrap_or_default(),
        Err(_) => InstalledPackages::default(),
    }
}

fn package_info(command: &str, fixture: &Fixture, backend: &Backend, limits: &Limits) -> ApiOutput {
    let package = command
        .strip_prefix("package-info:")
        .expect("dispatch validated the prefix");
    let paths_raw = match capture(
        &fixture.run(&format!("pm path --user 0 {package}")),
        limits.paths,
    ) {
        Ok(raw) => raw,
        Err(_) => return ApiOutput::error(EXIT_DEVICE, MSG_PATHS_UNAVAILABLE),
    };
    let paths = parse_apk_paths(&paths_raw);
    if paths.is_empty() {
        return ApiOutput::error(EXIT_DEVICE, MSG_PACKAGE_NOT_INSTALLED);
    }

    let mut metadata_limited = false;
    let dump = match capture(
        &fixture.run(&format!("dumpsys package {package}")),
        limits.dumpsys,
    ) {
        Ok(raw) => raw,
        Err(error) => {
            metadata_limited = error.as_status() == 126;
            String::new()
        }
    };

    let version_name = parse_version_name(&dump).filter(|value| !value.is_empty());
    let version_code = parse_version_code(&dump).filter(|value| !value.is_empty());
    let requested_permissions = match parse_requested_permissions(&dump) {
        Some(permissions) => Value::Array(permissions.into_iter().map(Value::String).collect()),
        None => Value::Null,
    };
    let component = |section| match parse_component_section(&dump, package, section) {
        Some(entries) => Value::Array(entries.into_iter().map(Value::String).collect()),
        None => Value::Null,
    };
    let activities = component(ComponentSection::Activities);
    let services = component(ComponentSection::Services);
    let receivers = component(ComponentSection::Receivers);
    let providers = component(ComponentSection::Providers);

    ApiOutput::json(
        0,
        json!({
            "status": "ok",
            "package": package,
            "backend": backend.kind.as_str(),
            "paths": paths,
            "version_name": version_name,
            "version_code": version_code,
            "requested_permissions": requested_permissions,
            "permissions_semantics": "requested_only_not_grant_status",
            "components": {
                "activities": activities,
                "services": services,
                "receivers": receivers,
                "providers": providers
            },
            "components_semantics": "entries_from_matching_dumpsys_sections_only",
            "metadata_source": "dumpsys package",
            "metadata_limited": metadata_limited,
            "read_only": true
        }),
    )
}

fn serial_or_null(backend: &Backend) -> Option<String> {
    backend
        .serial
        .as_deref()
        .filter(|serial| !serial.is_empty())
        .map(str::to_owned)
}

/// Map a capture error to the status the Bash API would see.
pub fn capture_status(error: CaptureError) -> i32 {
    error.as_status()
}
