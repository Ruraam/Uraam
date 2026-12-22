//! Read-only API commands, mirroring `uraam-api.sh`.
//!
//! Every command is a pure function of a simulated transport and the output
//! limits. There is no real transport, no process, and no write path.

use serde_json::{Map, Value, json};

use uraam_core::inventory::InstalledPackages;
use uraam_core::package::{PackageGrammar, PackageId};
use uraam_core::protection::Protection;

use crate::contract::{
    EXIT_BACKEND, EXIT_DEVICE, EXIT_LIMIT, EXIT_USAGE, MSG_INVALID_PACKAGE,
    MSG_INVENTORY_TOO_LARGE, MSG_INVENTORY_UNRELIABLE, MSG_NO_BACKEND, MSG_PACKAGE_NOT_INSTALLED,
    MSG_PATHS_UNAVAILABLE, MSG_UNSUPPORTED, error_body, usage,
};
use crate::device;
use crate::limits::{CommandOutput, Limits, capture};
use crate::package_info::{
    ComponentSection, parse_apk_paths, parse_component_section, parse_requested_permissions,
    parse_version_code, parse_version_name,
};
use crate::transport::{
    Backend, DeviceCommand, PackageListMode, Session, Transport, TransportError,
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

/// Validate the command shape before any transport is loaded, exactly in the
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
            Some(package) if PackageId::parse(package, PackageGrammar::Api).is_ok() => None,
            Some(_) => Some(ApiOutput::error(EXIT_USAGE, MSG_INVALID_PACKAGE)),
            None => Some(ApiOutput::error(EXIT_USAGE, MSG_UNSUPPORTED)),
        },
    }
}

/// Execute exactly one API command over a transport.
pub fn execute(command: &str, transport: &dyn Transport, limits: &Limits) -> ApiOutput {
    if let Some(output) = preflight(command) {
        return output;
    }

    let session = Session::new(transport);
    let Some(backend) = session.backend().filter(|backend| backend.available) else {
        if command == "device-info" {
            return ApiOutput::json(
                0,
                json!({
                    "status": "disconnected",
                    "version": transport.engine_version(),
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
        "device-info" => device_info(&session, backend, transport),
        "list-packages" => list_packages(&session, backend, limits),
        _ => package_info(command, &session, backend, limits),
    }
}

/// Device identity read once per session, with the consistency guard.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DeviceIdentity {
    pub model: String,
    pub oem: String,
    pub rom_name: String,
    pub rom_version: String,
}

/// Read the identity properties and refuse mixed metadata.
pub fn read_identity(session: &Session<'_>) -> Result<DeviceIdentity, ApiOutput> {
    let getprop = |property| session.getprop(property);
    let model = device::device_model(getprop);
    let (rom_name, rom_version) = device::rom_info(getprop);
    let oem = device::oem_family(getprop);
    if let Some(error) = session.take_identity_error() {
        let property = match error {
            TransportError::InconsistentIdentity { property, .. } => property,
            _ => "device".to_owned(),
        };
        return Err(ApiOutput::error(
            EXIT_DEVICE,
            &format!(
                "Device identity changed during the read ({property}); mixed metadata was refused."
            ),
        ));
    }
    Ok(DeviceIdentity {
        model,
        oem,
        rom_name,
        rom_version,
    })
}

fn device_info(session: &Session<'_>, backend: &Backend, transport: &dyn Transport) -> ApiOutput {
    let identity = match read_identity(session) {
        Ok(identity) => identity,
        Err(output) => return output,
    };
    ApiOutput::json(
        0,
        json!({
            "status": "connected",
            "version": transport.engine_version(),
            "backend": backend.kind.as_str(),
            "serial": serial_or_null(backend),
            "model": identity.model,
            "oem": identity.oem,
            "rom": {"name": identity.rom_name, "version": identity.rom_version}
        }),
    )
}

/// Read and validate the active inventory, with the contract errors.
pub fn read_inventory(
    session: &Session<'_>,
    limits: &Limits,
) -> Result<InstalledPackages, ApiOutput> {
    read_package_list(session, PackageListMode::All, limits)
}

/// Read and validate one `pm list packages` subset, with the contract errors.
/// The backup flow also uses the `-u` inventory.
pub fn read_package_list(
    session: &Session<'_>,
    mode: PackageListMode,
    limits: &Limits,
) -> Result<InstalledPackages, ApiOutput> {
    let raw = match capture(
        &device_output(session, DeviceCommand::list_packages(mode)),
        limits.inventory,
    ) {
        Ok(raw) => raw,
        Err(error) if error.as_status() == 126 => {
            return Err(ApiOutput::error(EXIT_LIMIT, MSG_INVENTORY_TOO_LARGE));
        }
        Err(_) => return Err(ApiOutput::error(EXIT_DEVICE, MSG_INVENTORY_UNRELIABLE)),
    };
    // The engine allows an empty subset for system/user/disabled; the active
    // inventory (and the backup's full inventory) must not be empty.
    let allow_empty = matches!(
        mode,
        PackageListMode::System | PackageListMode::User | PackageListMode::Disabled
    );
    InstalledPackages::parse_pm_output(&raw, allow_empty)
        .map_err(|_| ApiOutput::error(EXIT_DEVICE, MSG_INVENTORY_UNRELIABLE))
}

fn list_packages(session: &Session<'_>, backend: &Backend, limits: &Limits) -> ApiOutput {
    let active = match read_inventory(session, limits) {
        Ok(packages) => packages,
        Err(output) => return output,
    };
    // Classification is best-effort: any failure is an empty subset.
    let system = best_effort_subset(session, PackageListMode::System, limits.inventory);
    let user = best_effort_subset(session, PackageListMode::User, limits.inventory);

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
        types.insert(package.clone(), Value::String(kind.to_owned()));
    }
    let protected: Vec<String> = packages
        .iter()
        .filter(|package| Protection::URAAM.is_protected(package))
        .cloned()
        .collect();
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
            "protected_packages": protected,
            "classification_available": unclassified_count == 0,
            "system_count": system_count,
            "user_count": user_count,
            "unclassified_count": unclassified_count
        }),
    )
}

fn best_effort_subset(
    session: &Session<'_>,
    mode: PackageListMode,
    limit: usize,
) -> InstalledPackages {
    match capture(
        &device_output(session, DeviceCommand::list_packages(mode)),
        limit,
    ) {
        Ok(raw) => InstalledPackages::parse_pm_output(&raw, true).unwrap_or_default(),
        Err(_) => InstalledPackages::default(),
    }
}

fn package_info(
    command: &str,
    session: &Session<'_>,
    backend: &Backend,
    limits: &Limits,
) -> ApiOutput {
    let package = command
        .strip_prefix("package-info:")
        .expect("dispatch validated the prefix");
    let package_id = PackageId::parse(package, PackageGrammar::Api).expect("preflight validated");
    let paths_raw = match capture(
        &device_output(session, DeviceCommand::package_paths(package_id.clone())),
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
        &device_output(session, DeviceCommand::package_dump(package_id)),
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

/// Run a device command, mapping transport failures to the status the Bash
/// transport would have produced.
pub(crate) fn device_output(session: &Session<'_>, command: DeviceCommand) -> CommandOutput {
    session.run(command).unwrap_or_else(|error| CommandOutput {
        status: error.as_command_status(),
        stdout: String::new(),
    })
}

fn serial_or_null(backend: &Backend) -> Option<String> {
    backend
        .serial
        .as_deref()
        .filter(|serial| !serial.is_empty())
        .map(str::to_owned)
}
