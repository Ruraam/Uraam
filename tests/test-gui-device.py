#!/usr/bin/env python3
"""GTK4 read-only qualification against a real connected device.

Needs a device and a display; run under xvfb:
  xvfb-run --auto-servernum python3 tests/test-gui-device.py
Set URAAM_API_ENGINE=rust to qualify the Rust bridge instead of Bash.
No apply, no mutation.
"""

import os
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "GUI"))

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import GLib, Gtk

import main as gui_main
from api_protocol import Engine

FAILURES = []


def check(name, condition, detail=""):
    print(("PASS: " if condition else "FAIL: ") + name + (f" - {detail}" if detail and not condition else ""))
    if not condition:
        FAILURES.append(name)


def pump_until(predicate, timeout=60.0):
    deadline = time.time() + timeout
    context = GLib.MainContext.default()
    while time.time() < deadline:
        while context.pending():
            context.iteration(False)
        if predicate():
            return True
        time.sleep(0.01)
    return False


def adb(*args):
    return subprocess.run(["adb", *args], capture_output=True, text=True, timeout=60)


def main():
    devices = adb("devices")
    connected = any(line.endswith("\tdevice") for line in devices.stdout.splitlines())
    check("an ADB device is connected", connected, devices.stdout)
    if not connected:
        return 1

    selection = gui_main.API_ENGINE
    check(f"engine selected: {selection.engine.value}", selection.engine in (Engine.BASH, Engine.RUST))
    check(
        "engine subtitle names the engine",
        selection.engine.value.title() in gui_main.engine_subtitle(),
        gui_main.engine_subtitle(),
    )
    if selection.engine is Engine.RUST:
        check("Rust bridge binary exists", gui_main.RUST_API_PATH.is_file(), str(gui_main.RUST_API_PATH))

    application = gui_main.UraamApplication()
    if not application.register(None):
        raise RuntimeError("Unable to register the GTK application")
    window = gui_main.UraamWindow(application)
    window.stack.set_transition_duration(0)
    window.present()
    pump_until(lambda: False, 0.2)

    # Real device information through the GUI's own bridge.
    info = window._api_call("device-info")
    expected_version = (ROOT / "uraam.sh").read_text(encoding="utf-8").split('URAAM_VERSION="', 1)[1].split('"', 1)[0]
    check("device-info is connected", info.get("status") == "connected", str(info))
    check("device-info reports the model", info.get("model") == "Samsung SM-S926B (Android 16)", str(info.get("model")))
    check("device-info reports the real engine version", info.get("version") == expected_version, f"{info.get('version')} != {expected_version}")

    # Inventory counted independently.
    inventory = window._api_call("list-packages")
    rust_count = inventory.get("count")
    raw = adb("shell", "pm", "list", "packages", "--user", "0").stdout
    shell_count = len([line for line in raw.splitlines() if line.startswith("package:")])
    check("inventory count matches pm independently", rust_count == shell_count, f"{rust_count} != {shell_count}")

    # One package detail cross-checked with pm path and dumpsys.
    package = next(
        (name for name in inventory.get("packages", []) if name.startswith("com.uraam")),
        inventory.get("packages", [None])[0],
    )
    check("a package is available for detail", package is not None)
    if package:
        detail = window._api_call(f"package-info:{package}")
        paths = adb("shell", "pm", "path", "--user", "0", package).stdout.split()
        expected_paths = [line.removeprefix("package:") for line in paths if line.startswith("package:")]
        check(
            "package detail keeps every pm path",
            detail.get("paths") == expected_paths,
            f"{detail.get('paths')} != {expected_paths}",
        )
        dump = adb("shell", "dumpsys", "package", package).stdout
        version = next((line.split("=", 1)[1].strip() for line in dump.splitlines() if "versionName=" in line), None)
        check("package detail version matches dumpsys", detail.get("version_name") == version,
              f"{detail.get('version_name')} != {version}")

    # Simulated disconnection and reconnection (no device change).
    previous = os.environ.get("ANDROID_SERIAL")
    try:
        os.environ["ANDROID_SERIAL"] = "999.999.999.999:1"
        dropped = window._api_call("device-info")
        check("a wrong serial is reported disconnected", dropped.get("status") == "disconnected", str(dropped))
    finally:
        if previous is None:
            os.environ.pop("ANDROID_SERIAL", None)
        else:
            os.environ["ANDROID_SERIAL"] = previous
    back = window._api_call("device-info")
    check("the device comes back after reconnection", back.get("status") == "connected", str(back))

    journal_path = ROOT / "Logs" / "debloat" / "active-operation.json"
    journal_before = journal_path.read_bytes() if journal_path.exists() else None

    # Repeated refresh while loading: latest wins, no unbounded queue.
    done = []

    def callback(payload, error):
        done.append((payload, error))

    window._run_async("device-info", callback)
    window._run_async("device-info", callback)
    check("a second request is coalesced, not queued", window._pending_request is not None)
    check(
        "the pending request is the latest one",
        window._pending_request is not None and window._pending_request[1] is callback,
    )
    finished = pump_until(lambda: len(done) == 1 and not window._loading, timeout=60)
    check(
        "the superseded request is dropped and the latest completes",
        finished,
        f"callbacks={len(done)} loading={window._loading}",
    )

    # No mutation: the operation journal is byte-identical after the GUI reads.
    journal_after = journal_path.read_bytes() if journal_path.exists() else None
    check("no operation journal was written", journal_before == journal_after)

    window.destroy()
    return 1 if FAILURES else 0


if __name__ == "__main__":
    raise SystemExit(main())
