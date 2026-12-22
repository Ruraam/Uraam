//! Contract and independent security tests for the read-only Rust API.
//!
//! These tests are written from the guarantees (fail-closed, read-only
//! boundary, bounds, anti-injection, no external process path), not from the
//! Bash outputs. The Bash differential lives in `differential/`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use uraam_api::api::{ApiOutput, Body, execute, preflight};
use uraam_api::contract::{
    EXIT_BACKEND, EXIT_DEVICE, EXIT_LIMIT, EXIT_USAGE, MSG_INVALID_PACKAGE,
    MSG_INVENTORY_TOO_LARGE, MSG_INVENTORY_UNRELIABLE, MSG_NO_BACKEND, MSG_PACKAGE_NOT_INSTALLED,
    MSG_PATHS_UNAVAILABLE, MSG_UNSUPPORTED,
};
use uraam_api::fixture::{Fixture, FixtureError};
use uraam_api::limits::Limits;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn fixture(value: Value) -> Fixture {
    Fixture::from_value(&value).expect("valid fixture")
}

fn base_responses() -> Value {
    json!({
        "getprop ro.product.manufacturer": {"stdout": "Samsung\n"},
        "getprop ro.product.brand": {"stdout": "samsung\n"},
        "getprop ro.product.model": {"stdout": "SM-S926B\n"},
        "getprop ro.build.version.release": {"stdout": "16\n"},
        "getprop ro.build.version.oneui": {"stdout": "8.0\n"},
        "pm list packages --user 0": {"stdout": "package:com.example.alpha\npackage:com.example.beta\npackage:com.example.system\n"},
        "pm list packages -s --user 0": {"stdout": "package:com.example.system\n"},
        "pm list packages -3 --user 0": {"stdout": "package:com.example.alpha\npackage:com.example.beta\n"},
        "pm path --user 0 com.example.alpha": {"stdout": "package:/data/app/~~abc/com.example.alpha/base.apk\n"},
        "dumpsys package com.example.alpha": {"stdout": "Package [com.example.alpha] (123):\n    versionCode=42 minSdk=23 targetSdk=35\n    versionName=1.2.3\n    requested permissions:\n      android.permission.INTERNET\n      android.permission.CAMERA\n    install permissions:\n      android.permission.INTERNET: granted=true\n    Activities:\n      com.example.alpha/.MainActivity filter abc\n      com.example.alpha/com.example.alpha.SettingsActivity filter def\n    Services:\n      com.example.alpha/.SyncService\n    Receivers:\n      com.example.alpha/.BootReceiver\n    Providers:\n      com.example.alpha/.DataProvider\n"}
    })
}

fn base_fixture() -> Fixture {
    fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "TEST-SERIAL", "available": true},
        "responses": base_responses()
    }))
}

fn run(command: &str, fixture: &Fixture) -> ApiOutput {
    execute(command, fixture, &Limits::default())
}

fn run_with(command: &str, fixture: &Fixture, limits: &Limits) -> ApiOutput {
    execute(command, fixture, limits)
}

fn json_body(output: &ApiOutput) -> &Value {
    match &output.body {
        Body::Json(value) => value,
        Body::Text(text) => panic!("expected JSON, got text: {text}"),
    }
}

fn error_message(output: &ApiOutput) -> &str {
    json_body(output)["error"].as_str().expect("error message")
}

#[test]
fn help_is_plain_text_and_read_only() {
    for command in ["-h", "--help", "help"] {
        let output = run(command, &base_fixture());
        assert_eq!(output.code, 0);
        match &output.body {
            Body::Text(text) => {
                assert!(text.contains("read-only"));
                assert!(text.contains("device-info"));
                assert!(text.contains("list-packages"));
                assert!(text.contains("package-info"));
            }
            other => panic!("expected text, got {other:?}"),
        }
    }
}

#[test]
fn mutating_and_unknown_commands_are_refused_explicitly() {
    for command in [
        "apply",
        "debloat",
        "install",
        "uninstall",
        "disable",
        "restore",
        "backup",
        "update",
        "shell",
        "wireless",
        "package-info",
        "",
    ] {
        let output = run(command, &base_fixture());
        assert_eq!(output.code, EXIT_USAGE, "{command:?}");
        assert_eq!(error_message(&output), MSG_UNSUPPORTED, "{command:?}");
    }
}

#[test]
fn invalid_package_identifiers_are_refused_before_any_backend_check() {
    for command in [
        "package-info:",
        "package-info:android",
        "package-info:.com.x",
        "package-info:com..x",
        "package-info:com.x.",
        "package-info:com.x-y",
        "package-info:com.x y",
        "package-info:com.x\n",
        "package-info:1com.x",
        "package-info:com.exämple",
    ] {
        let output = run(command, &base_fixture());
        assert_eq!(output.code, EXIT_USAGE, "{command:?}");
        assert_eq!(error_message(&output), MSG_INVALID_PACKAGE, "{command:?}");
    }
    // The API grammar (unlike the profile grammar) accepts digit-leading
    // later segments; this proceeds to the device-data stage.
    let output = run("package-info:com.example.2foo", &base_fixture());
    assert_ne!(output.code, EXIT_USAGE);
    assert_eq!(error_message(&output), MSG_PATHS_UNAVAILABLE);
}

#[test]
fn disconnected_device_info_has_the_exact_contract_payload() {
    let fixture = fixture(json!({"engine_version": "5.3.0", "backend": null}));
    let output = run("device-info", &fixture);
    assert_eq!(output.code, 0);
    assert_eq!(
        json_body(&output),
        &json!({
            "status": "disconnected",
            "version": "5.3.0",
            "backend": null,
            "serial": null,
            "model": null,
            "oem": "unknown",
            "rom": null
        })
    );
}

#[test]
fn unavailable_backend_is_disconnected_for_device_info_and_fatal_elsewhere() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": false}
    }));
    assert_eq!(
        json_body(&run("device-info", &fixture))["status"],
        "disconnected"
    );
    for command in ["list-packages", "package-info:com.example.a"] {
        let output = run(command, &fixture);
        assert_eq!(output.code, EXIT_BACKEND);
        assert_eq!(error_message(&output), MSG_NO_BACKEND);
    }
}

#[test]
fn root_and_shizuku_report_null_serial() {
    for kind in ["ROOT", "SHIZUKU"] {
        let fixture = fixture(json!({
            "engine_version": "5.3.0",
            "backend": {"type": kind, "serial": "", "available": true}
        }));
        let output = run("device-info", &fixture);
        assert_eq!(json_body(&output)["backend"], kind);
        assert_eq!(json_body(&output)["serial"], Value::Null);
    }
}

#[test]
fn connected_device_info_reports_identity() {
    let output = run("device-info", &base_fixture());
    let body = json_body(&output);
    assert_eq!(body["status"], "connected");
    assert_eq!(body["version"], "5.3.0");
    assert_eq!(body["backend"], "ADB");
    assert_eq!(body["serial"], "TEST-SERIAL");
    assert_eq!(body["model"], "Samsung SM-S926B (Android 16)");
    assert_eq!(body["oem"], "samsung");
    assert_eq!(body["rom"], json!({"name": "One UI", "version": "8.0"}));
}

#[test]
fn device_info_unknown_identity_is_not_guessed() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true}
    }));
    let body = json_body(&run("device-info", &fixture)).clone();
    assert_eq!(body["model"], "Unknown device");
    assert_eq!(body["oem"], "unknown");
    assert_eq!(
        body["rom"],
        json!({"name": "Unknown ROM", "version": "unknown version"})
    );
}

#[test]
fn list_packages_classifies_counts_and_keys() {
    let output = run("list-packages", &base_fixture());
    assert_eq!(output.code, 0);
    let body = json_body(&output);
    assert_eq!(body["status"], "ok");
    assert_eq!(body["user"], 0);
    assert_eq!(body["count"], 3);
    assert_eq!(
        body["packages"],
        json!([
            "com.example.alpha",
            "com.example.beta",
            "com.example.system"
        ])
    );
    assert_eq!(body["package_types"]["com.example.system"], "system");
    assert_eq!(body["package_types"]["com.example.alpha"], "user");
    assert_eq!(body["package_types"]["com.example.beta"], "user");
    assert_eq!(body["system_count"], 1);
    assert_eq!(body["user_count"], 2);
    assert_eq!(body["unclassified_count"], 0);
    assert_eq!(body["classification_available"], true);
    assert_eq!(body["protected_packages"], json!([]));
    let types = body["package_types"].as_object().unwrap();
    assert_eq!(types.len(), body["packages"].as_array().unwrap().len());
}

#[test]
fn single_segment_inventory_is_reported_not_swallowed() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm list packages --user 0": {"stdout": "package:android\npackage:com.example.alpha\n"},
            "pm list packages -s --user 0": {"stdout": "package:android\n"},
            "pm list packages -3 --user 0": {"stdout": "package:com.example.alpha\n"}
        }
    }));
    let output = run("list-packages", &fixture);
    assert_eq!(output.code, 0);
    let body = json_body(&output);
    assert_eq!(body["packages"], json!(["android", "com.example.alpha"]));
    assert_eq!(body["protected_packages"], json!(["android"]));
    assert_eq!(body["package_types"]["android"], "system");
    assert_eq!(body["package_types"]["com.example.alpha"], "user");
    assert_eq!(body["count"], 2);
}

#[test]
fn mixed_inventory_is_still_refused_whole() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm list packages --user 0": {"stdout": "package:android\npackage:bad-name\n"}
        }
    }));
    let output = run("list-packages", &fixture);
    assert_eq!(output.code, EXIT_DEVICE);
    assert_eq!(error_message(&output), MSG_INVENTORY_UNRELIABLE);
}

#[test]
fn timeout_is_injectable_and_fails_closed() {
    let paths_timeout = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {"pm path --user 0 com.example.a": {"timeout": true}}
    }));
    let output = run("package-info:com.example.a", &paths_timeout);
    assert_eq!(output.code, EXIT_DEVICE);
    assert_eq!(error_message(&output), MSG_PATHS_UNAVAILABLE);

    let dumpsys_timeout = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
            "dumpsys package com.example.a": {"timeout": true}
        }
    }));
    let body = json_body(&run("package-info:com.example.a", &dumpsys_timeout)).clone();
    assert_eq!(body["paths"], json!(["/data/app/a/base.apk"]));
    assert_eq!(body["version_name"], Value::Null);
    assert_eq!(body["metadata_limited"], false);
}

#[test]
fn latency_injection_is_measured() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "latency_ms": 2,
        "responses": {
            "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
            "dumpsys package com.example.a": {"stdout": "versionName=1\n"}
        }
    }));
    let start = Instant::now();
    assert_eq!(run("package-info:com.example.a", &fixture).code, 0);
    assert!(start.elapsed() >= Duration::from_millis(3));
}

#[test]
fn contradictory_identity_is_refused_instead_of_mixed() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "sequences": {
            "getprop ro.product.manufacturer": [
                {"stdout": "Samsung\n"},
                {"stdout": "Evil\n"}
            ]
        },
        "responses": {"getprop ro.product.model": {"stdout": "X\n"}}
    }));
    let output = run("device-info", &fixture);
    assert_eq!(output.code, EXIT_DEVICE);
    assert_eq!(json_body(&output)["status"], "error");
    assert!(error_message(&output).contains("identity changed"));
}

#[test]
fn a_second_call_consumes_the_next_scripted_response_and_fails_closed() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "sequences": {
            "pm path --user 0 com.example.a": [
                {"stdout": "package:/data/app/a/base.apk\n"},
                {"stdout": "garbage\n"}
            ]
        },
        "responses": {"dumpsys package com.example.a": {"stdout": "versionName=1\n"}}
    }));
    let first = run("package-info:com.example.a", &fixture);
    assert_eq!(first.code, 0);
    assert_eq!(json_body(&first)["paths"], json!(["/data/app/a/base.apk"]));
    let second = run("package-info:com.example.a", &fixture);
    assert_eq!(second.code, EXIT_DEVICE);
    assert_eq!(json_body(&second)["paths"], Value::Null);
}

#[test]
fn package_in_both_subsets_is_unknown() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm list packages --user 0": {"stdout": "package:com.example.a\n"},
            "pm list packages -s --user 0": {"stdout": "package:com.example.a\n"},
            "pm list packages -3 --user 0": {"stdout": "package:com.example.a\n"}
        }
    }));
    let body = json_body(&run("list-packages", &fixture)).clone();
    assert_eq!(body["package_types"]["com.example.a"], "unknown");
    assert_eq!(body["classification_available"], false);
    assert_eq!(body["unclassified_count"], 1);
}

#[test]
fn failed_subset_queries_degrade_to_unknown() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm list packages --user 0": {"stdout": "package:com.example.a\n"},
            "pm list packages -s --user 0": {"status": 5},
            "pm list packages -3 --user 0": {"stdout": "garbage\n"}
        }
    }));
    let body = json_body(&run("list-packages", &fixture)).clone();
    assert_eq!(body["package_types"]["com.example.a"], "unknown");
    assert_eq!(body["classification_available"], false);
}

#[test]
fn malformed_active_inventory_is_refused_whole() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {"pm list packages --user 0": {"stdout": "package:com.example.a\ntruncated\n"}}
    }));
    let output = run("list-packages", &fixture);
    assert_eq!(output.code, EXIT_DEVICE);
    assert_eq!(error_message(&output), MSG_INVENTORY_UNRELIABLE);
    assert_eq!(json_body(&output)["packages"], Value::Null);
}

#[test]
fn empty_active_inventory_is_refused() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true}
    }));
    let output = run("list-packages", &fixture);
    assert_eq!(output.code, EXIT_DEVICE);
    assert_eq!(error_message(&output), MSG_INVENTORY_UNRELIABLE);
}

#[test]
fn oversized_inventory_is_refused_without_partial_data() {
    let fixture = base_fixture();
    let limits = Limits::from_values(Some("16"), None, None);
    let output = run_with("list-packages", &fixture, &limits);
    assert_eq!(output.code, EXIT_LIMIT);
    assert_eq!(error_message(&output), MSG_INVENTORY_TOO_LARGE);
    assert_eq!(json_body(&output)["packages"], Value::Null);
}

#[test]
fn inventory_status_126_is_treated_as_a_size_limit_like_bash() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {"pm list packages --user 0": {"status": 126, "stdout": "package:com.example.a\n"}}
    }));
    let output = run("list-packages", &fixture);
    assert_eq!(output.code, EXIT_LIMIT);
    assert_eq!(error_message(&output), MSG_INVENTORY_TOO_LARGE);
}

#[test]
fn package_info_reports_every_validated_field() {
    let output = run("package-info:com.example.alpha", &base_fixture());
    assert_eq!(output.code, 0);
    let body = json_body(&output);
    assert_eq!(body["status"], "ok");
    assert_eq!(body["package"], "com.example.alpha");
    assert_eq!(body["backend"], "ADB");
    assert_eq!(
        body["paths"],
        json!(["/data/app/~~abc/com.example.alpha/base.apk"])
    );
    assert_eq!(body["version_name"], "1.2.3");
    assert_eq!(body["version_code"], "42");
    assert_eq!(
        body["requested_permissions"],
        json!(["android.permission.INTERNET", "android.permission.CAMERA"])
    );
    assert_eq!(
        body["permissions_semantics"],
        "requested_only_not_grant_status"
    );
    assert_eq!(
        body["components"]["activities"],
        json!([
            "com.example.alpha/.MainActivity",
            "com.example.alpha/com.example.alpha.SettingsActivity"
        ])
    );
    assert_eq!(
        body["components"]["services"],
        json!(["com.example.alpha/.SyncService"])
    );
    assert_eq!(
        body["components"]["receivers"],
        json!(["com.example.alpha/.BootReceiver"])
    );
    assert_eq!(
        body["components"]["providers"],
        json!(["com.example.alpha/.DataProvider"])
    );
    assert_eq!(
        body["components_semantics"],
        "entries_from_matching_dumpsys_sections_only"
    );
    assert_eq!(body["metadata_source"], "dumpsys package");
    assert_eq!(body["metadata_limited"], false);
    assert_eq!(body["read_only"], true);
}

#[test]
fn split_apk_paths_are_all_preserved_in_order() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.split": {"stdout": "package:/data/app/x/base.apk\npackage:/data/app/x/split_config.arm64_v8a.apk\n"}
        }
    }));
    let body = json_body(&run("package-info:com.example.split", &fixture)).clone();
    assert_eq!(
        body["paths"],
        json!([
            "/data/app/x/base.apk",
            "/data/app/x/split_config.arm64_v8a.apk"
        ])
    );
}

#[test]
fn package_info_without_valid_paths_fails_closed() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.bad": {"stdout": "relative.apk\npackage:/data/app/../escape.apk\npackage:/data/app/space name.apk\n"}
        }
    }));
    let output = run("package-info:com.example.bad", &fixture);
    assert_eq!(output.code, EXIT_DEVICE);
    assert_eq!(error_message(&output), MSG_PACKAGE_NOT_INSTALLED);
}

#[test]
fn partial_path_output_from_a_failed_command_is_discarded() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.partial": {"status": 23, "stdout": "package:/data/app/x/base.apk\n"}
        }
    }));
    let output = run("package-info:com.example.partial", &fixture);
    assert_eq!(output.code, EXIT_DEVICE);
    assert_eq!(error_message(&output), MSG_PATHS_UNAVAILABLE);
}

#[test]
fn oversized_paths_are_refused() {
    let fixture = base_fixture();
    let limits = Limits::from_values(None, None, Some("16"));
    let output = run_with("package-info:com.example.alpha", &fixture, &limits);
    assert_eq!(output.code, EXIT_DEVICE);
    assert_eq!(error_message(&output), MSG_PATHS_UNAVAILABLE);
}

#[test]
fn oversized_dumpsys_degrades_metadata_but_keeps_paths() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
            "dumpsys package com.example.a": {"stdout": "0123456789abcdef"}
        }
    }));
    let limits = Limits::from_values(None, Some("8"), None);
    let output = run_with("package-info:com.example.a", &fixture, &limits);
    assert_eq!(output.code, 0);
    let body = json_body(&output);
    assert_eq!(body["paths"], json!(["/data/app/a/base.apk"]));
    assert_eq!(body["version_name"], Value::Null);
    assert_eq!(body["version_code"], Value::Null);
    assert_eq!(body["requested_permissions"], Value::Null);
    assert_eq!(body["components"]["activities"], Value::Null);
    assert_eq!(body["metadata_limited"], true);
    assert_eq!(body["read_only"], true);
}

#[test]
fn failed_dumpsys_keeps_paths_and_does_not_claim_a_limit() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
            "dumpsys package com.example.a": {"status": 1, "stdout": "partial metadata\n"}
        }
    }));
    let body = json_body(&run("package-info:com.example.a", &fixture)).clone();
    assert_eq!(body["paths"], json!(["/data/app/a/base.apk"]));
    assert_eq!(body["version_name"], Value::Null);
    assert_eq!(body["metadata_limited"], false);
}

#[test]
fn nul_bytes_are_dropped_before_the_dumpsys_limit_is_checked() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
            // 17 raw bytes, 16 after the NUL drop that Bash performs when it
            // assigns the captured bytes to a variable.
            "dumpsys package com.example.a": {"stdout": "versionName=1\u{0}.0\n"}
        }
    }));
    let limits = Limits::from_values(None, Some("16"), None);
    let output = run_with("package-info:com.example.a", &fixture, &limits);
    let body = json_body(&output);
    assert_eq!(body["metadata_limited"], false);
    assert_eq!(body["version_name"], "1.0");
}

#[test]
fn dumpsys_status_126_is_reported_as_metadata_limited() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
            "dumpsys package com.example.a": {"status": 126}
        }
    }));
    let body = json_body(&run("package-info:com.example.a", &fixture)).clone();
    assert_eq!(body["metadata_limited"], true);
}

#[test]
fn absent_and_empty_permission_sections_differ() {
    let absent = fixture(json!({
        "engine_version": "5",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
            "dumpsys package com.example.a": {"stdout": "Package [com.example.a]:\n  versionName=1\n"}
        }
    }));
    let body = json_body(&run("package-info:com.example.a", &absent)).clone();
    assert_eq!(body["requested_permissions"], Value::Null);

    let empty = fixture(json!({
        "engine_version": "5",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
            "dumpsys package com.example.a": {"stdout": "requested permissions:\n\n"}
        }
    }));
    let body = json_body(&run("package-info:com.example.a", &empty)).clone();
    assert_eq!(body["requested_permissions"], json!([]));
}

#[test]
fn absent_and_empty_component_sections_differ() {
    let fixture = fixture(json!({
        "engine_version": "5",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
            "dumpsys package com.example.a": {"stdout": "Activities:\nServices:\n  com.example.a/.S\n"}
        }
    }));
    let body = json_body(&run("package-info:com.example.a", &fixture)).clone();
    assert_eq!(body["components"]["activities"], json!([]));
    assert_eq!(body["components"]["services"], json!(["com.example.a/.S"]));
    assert_eq!(body["components"]["receivers"], Value::Null);
}

#[test]
fn empty_version_captures_become_null() {
    let fixture = fixture(json!({
        "engine_version": "5",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {
            "pm path --user 0 com.example.a": {"stdout": "package:/data/app/a/base.apk\n"},
            "dumpsys package com.example.a": {"stdout": "versionName=\nversionCode=x\n"}
        }
    }));
    let body = json_body(&run("package-info:com.example.a", &fixture)).clone();
    assert_eq!(body["version_name"], Value::Null);
    assert_eq!(body["version_code"], Value::Null);
}

#[test]
fn control_characters_are_escaped_in_the_rendered_json() {
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S\nX", "available": true},
        "responses": {
            "getprop ro.product.manufacturer": {"stdout": "E\u{0}v\u{1}il\n"},
            "getprop ro.product.model": {"stdout": "M\u{7}\n"}
        }
    }));
    let output = run("device-info", &fixture);
    let rendered = output.render();
    assert!(!rendered.contains('\u{0}'));
    assert!(!rendered.contains('\u{1}'));
    assert!(!rendered.contains('\u{7}'));
    let parsed: Value = serde_json::from_str(&rendered).expect("valid JSON");
    assert_eq!(parsed["serial"], "S\nX");
    assert_eq!(parsed["model"], "Ev\u{1}il M\u{7}");
}

#[test]
fn markup_and_quotes_remain_plain_string_data() {
    let payload = "</script><script>alert('x')</script>\"\\";
    let fixture = fixture(json!({
        "engine_version": "5.3.0",
        "backend": {"type": "ADB", "serial": "S", "available": true},
        "responses": {"getprop ro.product.model": {"stdout": payload}}
    }));
    let rendered = run("device-info", &fixture).render();
    let parsed: Value = serde_json::from_str(&rendered).expect("valid JSON");
    assert_eq!(parsed["model"], format!(" {payload}"));
    // JSON does not escape `<`; markup stays data inside a string and the
    // document still parses as one object.
    assert!(parsed.is_object());
}

#[test]
fn preflight_needs_no_fixture_and_rejects_before_backend_checks() {
    assert!(preflight("--help").is_some());
    assert!(preflight("apply").is_some());
    assert!(preflight("package-info:bad").is_some());
    assert!(preflight("device-info").is_none());
    assert!(preflight("list-packages").is_none());
    assert!(preflight("package-info:com.example.a").is_none());
}

// ---------------------------------------------------------------------------
// Fixture input hardening
// ---------------------------------------------------------------------------

fn temp_path(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "uraam-api-test-{}-{}-{name}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ))
}

struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let path = temp_path(name);
        fs::write(&path, bytes).expect("write temp file");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn missing_fixture_is_an_io_error() {
    let path = temp_path("missing.json");
    assert!(matches!(Fixture::load(&path), Err(FixtureError::Io(_))));
}

#[test]
fn invalid_json_and_invalid_utf8_are_refused() {
    let invalid_json = TempFile::new("bad.json", b"{");
    assert!(matches!(
        Fixture::load(invalid_json.path()),
        Err(FixtureError::Json(_))
    ));
    let invalid_utf8 = TempFile::new("utf8.json", b"{\"engine_version\":\"\xff\"}");
    assert!(matches!(
        Fixture::load(invalid_utf8.path()),
        Err(FixtureError::Json(_))
    ));
}

#[test]
fn oversized_fixture_is_refused_before_parsing() {
    let file = TempFile::new("large.json", br#"{"engine_version":"5"}"#);
    assert!(matches!(
        Fixture::load_with_limit(file.path(), 8),
        Err(FixtureError::TooLarge { .. })
    ));
}

#[test]
fn deeply_nested_fixture_is_refused_cleanly() {
    let mut text = String::new();
    for _ in 0..500 {
        text.push('[');
    }
    text.push('1');
    for _ in 0..500 {
        text.push(']');
    }
    let file = TempFile::new("deep.json", text.as_bytes());
    let result = Fixture::load_with_limit(file.path(), 1_000_000);
    assert!(matches!(result, Err(FixtureError::Json(_))));
}

// ---------------------------------------------------------------------------
// Read-only property of the code itself
// ---------------------------------------------------------------------------

#[test]
fn sources_have_no_external_process_or_write_path() {
    const FORBIDDEN: &[&str] = &[
        "process::Command",
        "Command::new(",
        ".spawn(",
        "execve",
        "exec(",
        "fork(",
        "popen",
        "system(",
        "fs::write",
        "File::create",
        "OpenOptions",
        "remove_file",
        "remove_dir",
        "create_dir",
        "rename(",
        "set_permissions",
        "TcpStream",
        "UdpSocket",
    ];
    // The ADB transport is the only module allowed to name a process API,
    // and only for the fixed `adb` program. Everything else stays clean.
    const PROCESS_TOKENS: &[&str] = &[
        "process::Command",
        "Command::new(",
        ".spawn(",
        "execve",
        "exec(",
        "fork(",
        "popen",
        "system(",
    ];
    // Local backup writing is a host-side, atomic, documented path; it is
    // not a device or transport path. Only backup.rs may name these.
    const WRITE_TOKENS: &[&str] = &[
        "fs::write",
        "File::create",
        "OpenOptions",
        "remove_file",
        "remove_dir",
        "create_dir",
        "rename(",
        "set_permissions",
    ];
    let source_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut checked = 0;
    for file in rust_files(&source_dir) {
        let text = fs::read_to_string(&file).expect("read source");
        // Test modules may create mock scripts; the shipped code is what
        // precedes #[cfg(test)].
        let production = text.split("#[cfg(test)]").next().unwrap_or(&text);
        let file_name = file.file_name().and_then(|n| n.to_str());
        let is_adb_transport = file_name == Some("transport_adb.rs");
        let is_backup_writer = matches!(file_name, Some("backup.rs" | "apply.rs"));
        for needle in FORBIDDEN {
            if is_adb_transport && PROCESS_TOKENS.contains(needle) {
                continue;
            }
            if is_backup_writer && WRITE_TOKENS.contains(needle) {
                continue;
            }
            assert!(
                !production.contains(needle),
                "{} contains forbidden token {needle:?}",
                file.display()
            );
        }
        if is_adb_transport {
            // Exactly one program, named by a constant, with no shell.
            assert_eq!(production.matches("Command::new(").count(), 1);
            assert!(production.contains("run_program(std::path::Path::new(ADB)"));
            for forbidden in [
                "Command::new(\"sh\")",
                ".arg(\"-c\")",
                "shell=true",
                "\"sh\"",
                "\"-c\"",
            ] {
                assert!(
                    !production.contains(forbidden),
                    "transport contains {forbidden:?}"
                );
            }
        }
        checked += 1;
    }
    assert!(checked >= 5, "expected to scan the whole crate");
}

#[test]
fn dependencies_stay_minimal_and_audited() {
    let manifest = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
        .expect("read Cargo.toml");
    assert!(manifest.contains("uraam-core"));
    assert!(manifest.contains("serde_json"));
    for forbidden in [
        "clap",
        "tokio",
        "reqwest",
        "regex",
        "anyhow",
        "thiserror",
        "serde_derive",
    ] {
        assert!(
            !manifest.contains(forbidden),
            "unexpected dependency {forbidden}"
        );
    }
}

#[test]
fn the_catalogue_is_selected_only_by_an_explicit_path() {
    let source_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut checked = 0;
    for file in rust_files(&source_dir) {
        let text = fs::read_to_string(&file).expect("read source");
        let production = text.split("#[cfg(test)]").next().unwrap_or(&text);
        for (number, line) in production.lines().enumerate() {
            let lower = line.to_ascii_lowercase();
            // No environment variable may name a catalogue.
            if lower.contains("env::var") {
                assert!(
                    !lower.contains("catalog"),
                    "{}:{}: an environment variable selects a catalogue: {line}",
                    file.display(),
                    number + 1
                );
            }
            // Every option-like literal mentioning a catalogue must be the
            // single explicit `--catalogue` argument: no hidden or test-only
            // variant (`--test-catalogue`, `--catalogue-test`, ...).
            for literal in option_literals(line) {
                let token = literal.trim_matches('"');
                let name = token
                    .split_whitespace()
                    .next()
                    .unwrap_or(token)
                    .split('=')
                    .next()
                    .unwrap_or(token);
                if name.to_ascii_lowercase().contains("catalog") {
                    // Two explicit selectors only: a path, and the exact hash
                    // that approves an unpinned catalogue.
                    assert!(
                        name == "--catalogue" || name == "--allow-unpinned-catalogue",
                        "{}:{}: unexpected catalogue option",
                        file.display(),
                        number + 1
                    );
                }
            }
            // No implicit catalogue location may be compiled in.
            for implicit in ["uad_lists", "configs/uad", "catalogue_path_default"] {
                assert!(
                    !lower.contains(implicit),
                    "{}:{}: implicit catalogue source {implicit:?}: {line}",
                    file.display(),
                    number + 1
                );
            }
        }
        checked += 1;
    }
    assert!(checked >= 5, "expected to scan the whole crate");
}

#[test]
fn mutation_transports_are_adb_only() {
    // Shizuku and root are prepared for the mock/read-only API differential,
    // but no mutating transport is activated for them: a real one needs a
    // separate validation and Rom's authorization.
    let source_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut implementations = Vec::new();
    for file in rust_files(&source_dir) {
        let text = fs::read_to_string(&file).expect("read source");
        let production = text.split("#[cfg(test)]").next().unwrap_or(&text);
        for line in production.lines() {
            let line = line.trim();
            for trait_name in ["ApplyTransport for ", "RestoreTransport for "] {
                if let Some(rest) = line.strip_prefix("impl ")
                    && let Some(index) = rest.find(trait_name)
                {
                    let target = rest[index + trait_name.len()..]
                        .split([' ', '<'])
                        .next()
                        .unwrap_or("");
                    implementations.push(format!("{trait_name}{target}"));
                }
            }
        }
    }
    implementations.sort();
    assert_eq!(
        implementations,
        [
            "ApplyTransport for AdbApplyTransport",
            "ApplyTransport for SimulatedApplyTransport",
            "RestoreTransport for AdbRestoreTransport",
            "RestoreTransport for RestoreScript",
        ]
    );
}

#[test]
fn the_shipped_catalogue_is_pinned_to_its_manifest_hash() {
    use uraam_api::catalogue_source::CatalogueSource;

    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Configs/uad");
    let source = CatalogueSource::load(
        &directory.join("uad_lists.json"),
        &directory.join("source.json"),
        None,
    )
    .expect("the shipped catalogue is pinned by its manifest");
    assert!(source.pinned());
    assert!(!source.approved());
}

#[test]
fn simulation_mechanisms_are_gated_to_the_simulation_feature() {
    let source_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sessions = 0;
    for file in rust_files(&source_dir) {
        let text = fs::read_to_string(&file).expect("read source");
        let production = text.split("#[cfg(test)]").next().unwrap_or(&text);
        if production.contains("std::env::var(\"URAAM_API_FIXTURE\")") {
            sessions += 1;
            assert_eq!(
                file.file_name().and_then(|name| name.to_str()),
                Some("session.rs"),
                "the fixture environment variable must have a single home"
            );
            let lines: Vec<&str> = production.lines().collect();
            let read = lines
                .iter()
                .position(|line| line.contains("std::env::var(\"URAAM_API_FIXTURE\")"))
                .expect("located");
            let function = lines[..=read]
                .iter()
                .rposition(|line| line.trim_start().starts_with("fn "))
                .expect("inside a function");
            assert!(lines[function].contains("fn select_fixture"));
            let attributes = &lines[function.saturating_sub(5)..function];
            assert!(
                attributes
                    .iter()
                    .any(|line| line.trim() == "#[cfg(feature = \"simulation\")]"),
                "the fixture environment read is not gated to simulation"
            );
            assert!(
                !attributes
                    .iter()
                    .any(|line| line.trim() == "#[cfg(not(feature = \"simulation\"))]"),
                "the fixture environment read is in the production branch"
            );
        }
    }
    assert_eq!(sessions, 1, "expected exactly one gated fixture read");
}

#[cfg(not(feature = "simulation"))]
#[test]
fn a_production_build_has_no_fixture_source() {
    use uraam_api::session::{ActiveTransport, SessionError};

    // SAFETY: this test binary is single-threaded around the variable and it
    // restores the previous value.
    let previous = std::env::var_os("URAAM_API_FIXTURE");
    unsafe { std::env::set_var("URAAM_API_FIXTURE", "fixture-that-must-not-be-read.json") };
    let active = ActiveTransport::open(None, false).expect("open");
    assert!(!matches!(active, ActiveTransport::Fixture(_)));
    assert!(matches!(
        ActiveTransport::open(Some("fixture.json".to_owned()), false),
        Err(SessionError::SimulationDisabled)
    ));
    match previous {
        Some(value) => unsafe { std::env::set_var("URAAM_API_FIXTURE", value) },
        None => unsafe { std::env::remove_var("URAAM_API_FIXTURE") },
    }
}

fn option_literals(line: &str) -> Vec<&str> {
    let mut literals = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find("\"--") {
        let tail = &rest[start..];
        match tail[1..].find('"') {
            Some(end) => {
                literals.push(&tail[..end + 2]);
                rest = &tail[end + 2..];
            }
            None => break,
        }
    }
    literals
}

fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current).expect("read dir").flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                files.push(path);
            }
        }
    }
    files
}
