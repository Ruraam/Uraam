//! Frozen contract constants: exit codes, error messages and the usage text.

use serde_json::{Value, json};

/// URAAM engine version reported in the JSON payloads.
///
/// The packaging step injects `URAAM_ENGINE_VERSION` (taken from
/// `URAAM_VERSION` in `uraam.sh`) at compile time. A plain `cargo build` uses
/// the fallback, which must still match the production engine.
pub const ENGINE_VERSION: &str = match option_env!("URAAM_ENGINE_VERSION") {
    Some(version) => version,
    None => "5.3.0",
};

/// Usage error, invalid command or invalid package identifier.
pub const EXIT_USAGE: i32 = 2;
/// Fixture/engine unavailable.
pub const EXIT_ENGINE: i32 = 3;
/// No usable backend.
pub const EXIT_BACKEND: i32 = 4;
/// Device data unavailable.
pub const EXIT_DEVICE: i32 = 5;
/// Size limit exceeded.
pub const EXIT_LIMIT: i32 = 6;

pub const MSG_ARGUMENT_COUNT: &str = "Expected exactly one API command. Use --help for usage.";
pub const MSG_UNSUPPORTED: &str = "Unsupported command. Use --help.";
pub const MSG_INVALID_PACKAGE: &str = "Invalid Android package identifier.";
pub const MSG_NO_BACKEND: &str = "No active Android device backend is available.";
pub const MSG_INVENTORY_UNRELIABLE: &str =
    "Android returned no reliable installed-package inventory.";
pub const MSG_INVENTORY_TOO_LARGE: &str =
    "Android package inventory exceeds the API size limit; no partial inventory was returned.";
pub const MSG_PATHS_UNAVAILABLE: &str =
    "Android could not resolve this package or its APK paths exceeded the API limit.";
pub const MSG_PACKAGE_NOT_INSTALLED: &str =
    "Package is not installed for Android user 0, or Android returned an invalid APK path.";

/// Error payload, exactly `{"status":"error","error":<message>}`.
pub fn error_body(message: &str) -> Value {
    json!({"status": "error", "error": message})
}

/// Plain-text help. The Bash text names its own script; the shape and the
/// read-only statement are the contract, not the file name.
pub fn usage() -> String {
    "URAAM JSON API (read-only)\n\
         \n\
         Usage:\n\
         \x20 uraam-api-rs device-info\n\
         \x20 uraam-api-rs list-packages\n\
         \x20 uraam-api-rs package-info:<package.id>\n\
         \x20 uraam-api-rs --help\n\
         \n\
         Commands:\n\
         \x20 device-info    Return the selected backend and device identity.\n\
         \x20 list-packages  Return the installed package inventory for Android user 0.\n\
         \x20 package-info   Return read-only APK path and version metadata for one package.\n\
         \n\
         This API intentionally exposes no debloat, install, restore, or other\n\
         state-changing operation.\n"
        .to_owned()
}
