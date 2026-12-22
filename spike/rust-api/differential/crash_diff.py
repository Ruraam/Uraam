#!/usr/bin/env python3
"""Crash, restart, durability and concurrency checks for the Rust apply engine.

Every case is simulated: the apply transport is scripted, no device command is
run. The harness proves, from outside the process:

- SIGKILL before the journal event, during the mutation and after the mutation
  but before the cleared event leave the documented persisted states;
- the journal on disk is complete and parseable after a kill (the atomic
  write + fsync + rename + directory fsync is what survives; a real power loss
  cannot be simulated in a container, a process kill can);
- a pending journal blocks new applies until an explicit reconcile, and the
  reconcile checks the package name and the device identity and records the
  observed state without erasing the history;
- timeout and disconnection responses leave an uncertain journal that blocks;
- a journal write failure and a disk-full write failure stop at the journal
  and are reported, never silently ignored;
- two apply instances exclude each other through the exclusive lock, and a
  restore that takes the same lock is excluded too. The Bash restore does not
  take it today (source checked below): that is a reported finding, not a
  passing guarantee.
"""

from __future__ import annotations

import json
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
ENGINE_VERSION = (REPO / "uraam.sh").read_text(encoding="utf-8").split('URAAM_VERSION="', 1)[1].split('"', 1)[0]
TARGET = REPO / "spike" / "rust-api" / "target" / "release"
PLAN = TARGET / "uraam-plan"
BACKUP = TARGET / "uraam-backup"
APPLY = TARGET / "uraam-apply"

sys.path.insert(0, str(Path(__file__).resolve().parent))
import apply_diff as ad  # noqa: E402

PACKAGE_A = "com.example.a"
PACKAGE_B = "com.example.b"

FAILURES: list[str] = []


def check(name: str, condition: bool, detail: str = "") -> None:
    if condition:
        print(f"  ok   {name}")
    else:
        FAILURES.append(name)
        print(f"  FAIL {name}{(': ' + detail) if detail else ''}")


def finding(name: str, detail: str) -> None:
    """A real gap that is reported, not hidden as a pass or a case failure."""
    print(f"  FIND {name}: {detail}")


# ---------------------------------------------------------------------------
# Workspace and fixtures
# ---------------------------------------------------------------------------


def write_fixture(workspace: Path, package_a_active: bool = True) -> Path:
    active = [PACKAGE_A, PACKAGE_B] if package_a_active else [PACKAGE_B]
    responses = dict(ad.BASE_RESPONSES)
    responses["pm list packages --user 0"] = {
        "stdout": "".join(f"package:{package}\n" for package in active)
    }
    fixture = {
        "engine_version": ENGINE_VERSION,
        "backend": {"type": "ADB", "serial": "TEST-SERIAL", "available": True},
        "responses": responses,
    }
    path = workspace / f"fixture-{'pre' if package_a_active else 'post'}.json"
    path.write_text(json.dumps(fixture), encoding="utf-8")
    return path


def prepare(repo: Path, workspace: Path, fixture: Path, tag: str, selection: str = "1,2"):
    """Build a fresh plan and backup against one fixture state."""
    plan = subprocess.run(
        [
            str(PLAN), "--profile", str(repo / "Configs" / "debloat" / "Test.json"),
            "--catalogue", str(repo / "Configs" / "uad" / "uad_lists.json"),
            "--fixture", str(fixture), "--selection", selection, "--action", "uninstall",
        ],
        capture_output=True, text=True, timeout=120,
    )
    assert plan.returncode == 0, plan.stdout + plan.stderr
    plan_path = workspace / f"plan-{tag}.json"
    plan_path.write_text(plan.stdout, encoding="utf-8")
    backup_path = workspace / f"backup-{tag}.json"
    backup = subprocess.run(
        [
            str(BACKUP), "create", "--fixture", str(fixture),
            "--catalogue", str(repo / "Configs" / "uad" / "uad_lists.json"),
            "--output", str(backup_path), "--created-at", "20260101_000000",
        ],
        capture_output=True, text=True, timeout=120,
    )
    assert backup.returncode == 0, backup.stdout + backup.stderr
    return plan_path, backup_path


def script(package_a_active: bool = True, **extra) -> dict:
    active = [PACKAGE_A, PACKAGE_B] if package_a_active else [PACKAGE_B]
    document = {
        "initial": {
            "all": [PACKAGE_A, PACKAGE_B, "com.example.inactive"],
            "active": active,
            "disabled": [],
        },
        "responses": {
            PACKAGE_A: [{"result": "success"}],
            PACKAGE_B: [{"result": "success"}],
        },
    }
    document.update(extra)
    return document


def apply_argv(repo, plan, backup, fixture, script_path, journal, lock, extra=(),
               confirm="APPLY 2"):
    return [
        str(APPLY), "--plan", str(plan), "--backup", str(backup),
        "--catalogue", str(repo / "Configs" / "uad" / "uad_lists.json"),
        "--fixture", str(fixture), "--script", str(script_path),
        "--confirm", confirm, "--journal", str(journal), "--lock", str(lock),
        *extra,
    ]


def write_script(workspace: Path, name: str, document: dict) -> Path:
    path = workspace / f"{name}.json"
    path.write_text(json.dumps(document), encoding="utf-8")
    return path


def run_apply(argv, timeout=60, **kwargs):
    return subprocess.run(argv, capture_output=True, text=True, timeout=timeout, **kwargs)


def report_of(result):
    try:
        return json.loads(result.stdout)
    except json.JSONDecodeError:
        return {}


# ---------------------------------------------------------------------------
# Journal inspection
# ---------------------------------------------------------------------------


def journal_events(path: Path):
    try:
        return json.loads(path.read_text(encoding="utf-8")).get("events", [])
    except (OSError, json.JSONDecodeError):
        return []


def journal_state(path: Path) -> str:
    events = journal_events(path)
    if not events:
        return "absent" if not path.exists() else "malformed"
    return events[-1].get("state", "malformed")


def wait_for_journal(path: Path, state: str, timeout=30.0) -> bool:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if journal_state(path) == state:
            return True
        time.sleep(0.02)
    return False


# ---------------------------------------------------------------------------
# Cases
# ---------------------------------------------------------------------------


def case_baseline(workspace: Path, repo: Path, fixture: Path, plan, backup) -> None:
    print("baseline: a complete apply clears its journal")
    journal = workspace / "journal-baseline.json"
    lock = workspace / "lock-baseline"
    script_path = write_script(workspace, "baseline", script())
    result = run_apply(apply_argv(repo, plan, backup, fixture, script_path, journal, lock))
    report = report_of(result)
    check("baseline exits 0", result.returncode == 0, result.stdout + result.stderr)
    check("baseline journal cleared", report.get("journal_final") == "cleared", str(report))
    check("baseline applied both", report.get("summary", {}).get("applied") == 2, str(report))


def case_kill_before_journal(workspace: Path, repo: Path, fixture: Path, plan, backup) -> None:
    print("SIGKILL before the journal event: nothing persisted, restart proceeds")
    journal = workspace / "journal-before.json"
    lock = workspace / "lock-before"
    slow = write_script(workspace, "slow-state", script(state_delay_ms=20000))
    process = subprocess.Popen(apply_argv(repo, plan, backup, fixture, slow, journal, lock),
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    time.sleep(1.0)
    process.kill()
    process.wait()
    check("no journal after the kill", not journal.exists(), str(journal_state(journal)))
    fast = write_script(workspace, "fast", script())
    result = run_apply(apply_argv(repo, plan, backup, fixture, fast, journal, lock))
    check("restart is not blocked", result.returncode == 0, result.stdout)
    check("restart completes", report_of(result).get("journal_final") == "cleared")


def case_kill_during_mutation(workspace: Path, repo: Path, fixture: Path, plan, backup) -> None:
    print("SIGKILL during the mutation: started journal, restart blocked until reconcile")
    journal = workspace / "journal-mutation.json"
    lock = workspace / "lock-mutation"
    slow = write_script(workspace, "slow-apply", script(delays={PACKAGE_A: 20000}))
    process = subprocess.Popen(apply_argv(repo, plan, backup, fixture, slow, journal, lock),
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    check("journal started before the kill", wait_for_journal(journal, "started"))
    process.kill()
    process.wait()

    events = journal_events(journal)
    check("exactly one started event", len(events) == 1, str(events))
    event = events[0] if events else {}
    check("started names the package", event.get("package") == PACKAGE_A, str(event))
    check("started has the before state", event.get("package_before") == "ACTIVE", str(event))
    check("started has no after state", event.get("package_after") is None, str(event))
    check("started keeps the identity hash",
          isinstance(event.get("identity", {}).get("serial_sha256"), str), str(event))
    check("started keeps the plan hash", isinstance(event.get("plan_sha256"), str), str(event))
    check("started keeps the backup reference",
          isinstance(event.get("backup", {}).get("sha256"), str), str(event))

    fast = write_script(workspace, "fast-mutation", script())
    blocked = run_apply(apply_argv(repo, plan, backup, fixture, fast, journal, lock))
    check("restart is blocked", blocked.returncode == 5, blocked.stdout)
    check("blocked names the package", PACKAGE_A in blocked.stdout, blocked.stdout)
    check("blocked journal is untouched", journal_state(journal) == "started")

    wrong = run_apply(apply_argv(repo, plan, backup, fixture, fast, journal, lock,
                                 extra=["--reconcile", PACKAGE_B]))
    check("wrong reconcile is refused", wrong.returncode == 5, wrong.stdout)

    # A journal from another identity is refused even with the right package.
    foreign = workspace / "journal-foreign.json"
    document = json.loads(journal.read_text(encoding="utf-8"))
    document["events"][-1]["identity"]["model"] = "Another device"
    foreign.write_text(json.dumps(document), encoding="utf-8")
    mismatched = run_apply(apply_argv(repo, plan, backup, fixture, fast, foreign, lock,
                                      extra=["--reconcile", PACKAGE_A], confirm="CANCEL"))
    check("reconcile refuses a foreign identity", mismatched.returncode == 5, mismatched.stdout)
    check("foreign journal is untouched", journal_state(foreign) == "started")

    # The observed device state after the crash is what the user reconciles.
    post_fixture = write_fixture(workspace, package_a_active=False)
    post_plan, post_backup = prepare(repo, workspace, post_fixture, "post", selection="1")
    post_script = write_script(workspace, "post", script(package_a_active=False,
                                                          responses={}))
    reconciled = run_apply(apply_argv(repo, post_plan, post_backup, post_fixture, post_script,
                                      journal, lock, extra=["--reconcile", PACKAGE_A],
                                      confirm="CANCEL"))
    reconciled_report = report_of(reconciled)
    events = journal_events(journal)
    check("reconcile exits 0", reconciled.returncode == 0, reconciled.stdout)
    check("reconcile after the crash records the observed state",
          events and events[-1].get("package_after") == "UNINSTALLED_FOR_USER", str(events[-1:]))
    check("reconcile marks the event reconciled",
          events and events[-1].get("reconciled") is True, str(events[-1:]))
    check("reconcile keeps the history", len(events) == 2, str(len(events)))
    check("reconcile keeps the original started record",
          events and events[0].get("state") == "started"
          and events[0].get("plan_sha256") == event.get("plan_sha256"))
    check("reconciled journal is cleared",
          reconciled_report.get("journal_final") == "cleared", str(reconciled_report))


def case_kill_after_success(workspace: Path, repo: Path, fixture: Path, plan, backup) -> None:
    print("SIGKILL after the mutation, before cleared: journal still blocks")
    journal = workspace / "journal-after.json"
    lock = workspace / "lock-after"
    # The apply answer is immediate; the post-apply state read is slow.
    slow = write_script(workspace, "slow-after", script(state_delay_ms=20000))
    process = subprocess.Popen(apply_argv(repo, plan, backup, fixture, slow, journal, lock),
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    check("journal started", wait_for_journal(journal, "started"))
    time.sleep(1.0)  # apply already answered, the second state read is sleeping
    process.kill()
    process.wait()
    events = journal_events(journal)
    check("no cleared event after the kill", journal_state(journal) == "started", str(events))
    check("before state is kept", events and events[0].get("package_before") == "ACTIVE")

    fast = write_script(workspace, "fast-after", script())
    blocked = run_apply(apply_argv(repo, plan, backup, fixture, fast, journal, lock))
    check("restart is blocked", blocked.returncode == 5, blocked.stdout)


def case_timeout(workspace: Path, repo: Path, fixture: Path, plan, backup) -> None:
    print("timeout: uncertain journal, restart blocked")
    journal = workspace / "journal-timeout.json"
    lock = workspace / "lock-timeout"
    timed_out = write_script(
        workspace, "timeout",
        script(responses={PACKAGE_A: [{"result": "timeout"}],
                          PACKAGE_B: [{"result": "success"}]}),
    )
    result = run_apply(apply_argv(repo, plan, backup, fixture, timed_out, journal, lock))
    report = report_of(result)
    check("timeout is reported", report.get("entries", [{}])[0].get("state") == "UNCERTAIN",
          str(report))
    check("timeout journal is uncertain", report.get("journal_final") == "uncertain", str(report))
    fast = write_script(workspace, "fast-timeout", script())
    blocked = run_apply(apply_argv(repo, plan, backup, fixture, fast, journal, lock))
    check("restart after timeout is blocked", blocked.returncode == 5, blocked.stdout)
    reconciled = run_apply(apply_argv(repo, plan, backup, fixture, fast, journal, lock,
                                      extra=["--reconcile", PACKAGE_A], confirm="CANCEL"))
    check("timeout can be reconciled", report_of(reconciled).get("journal_final") == "cleared",
          reconciled.stdout)


def case_disconnect(workspace: Path, repo: Path, fixture: Path, plan, backup) -> None:
    print("disconnection: uncertain journal, restart blocked")
    journal = workspace / "journal-disconnect.json"
    lock = workspace / "lock-disconnect"
    dropped = write_script(
        workspace, "disconnect",
        script(responses={PACKAGE_A: [{"result": "disconnected"}],
                          PACKAGE_B: [{"result": "success"}]}),
    )
    result = run_apply(apply_argv(repo, plan, backup, fixture, dropped, journal, lock))
    report = report_of(result)
    check("disconnection is reported",
          report.get("entries", [{}])[0].get("state") == "UNCERTAIN", str(report))
    check("disconnection journal is uncertain",
          report.get("journal_final") == "uncertain", str(report))
    fast = write_script(workspace, "fast-disconnect", script())
    blocked = run_apply(apply_argv(repo, plan, backup, fixture, fast, journal, lock))
    check("restart after disconnection is blocked", blocked.returncode == 5, blocked.stdout)


def case_unreadable_journal(workspace: Path, repo: Path, fixture: Path, plan, backup) -> None:
    print("unreadable journal location: refused before any mutation")
    blocker = workspace / "not-a-directory"
    blocker.write_text("", encoding="utf-8")
    journal = blocker / "journal.json"
    lock = workspace / "lock-write"
    script_path = write_script(workspace, "unreadable", script())
    result = run_apply(apply_argv(repo, plan, backup, fixture, script_path, journal, lock))
    report = report_of(result)
    check("unreadable journal is refused", result.returncode == 5, result.stdout)
    check("unreadable journal is reported as uncertain",
          report.get("error", "").startswith("an uncertain journal"), str(report))
    check("no journal file was created", not (blocker / "journal.json").exists())


LIMIT_WRAPPER = """
import os, resource, signal, sys
limit = int(sys.argv[1])
signal.signal(signal.SIGXFSZ, signal.SIG_IGN)
resource.setrlimit(resource.RLIMIT_FSIZE, (limit, limit))
os.execv(sys.argv[2], sys.argv[2:])
"""


def run_with_file_limit(limit: int, argv):
    """Run argv with RLIMIT_FSIZE exactly `limit` bytes and SIGXFSZ ignored."""
    return subprocess.run(
        [sys.executable, "-c", LIMIT_WRAPPER, str(limit), *argv],
        capture_output=True, text=True, timeout=60,
    )


def case_disk_full(workspace: Path, repo: Path, fixture: Path, plan, backup) -> None:
    print("disk full (RLIMIT_FSIZE): both journal writes fail closed")
    # Measure the exact document sizes: one started event, then cleared.
    started_journal = workspace / "journal-size-started.json"
    slow = write_script(workspace, "slow-size", script(delays={PACKAGE_A: 20000}))
    process = subprocess.Popen(
        apply_argv(repo, plan, backup, fixture, slow, started_journal,
                   workspace / "lock-size"),
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True,
    )
    check("size probe journal started", wait_for_journal(started_journal, "started"))
    process.kill()
    process.wait()
    started_size = started_journal.stat().st_size
    cleared_journal = workspace / "journal-size-cleared.json"
    fast = write_script(workspace, "fast-size", script())
    run_apply(apply_argv(repo, plan, backup, fixture, fast, cleared_journal,
                         workspace / "lock-size"))
    cleared_size = cleared_journal.stat().st_size
    check("the cleared document is larger than the started one",
          started_size < cleared_size, f"{started_size} vs {cleared_size}")

    # Before the mutation: the started write fails, no journal, no apply.
    journal = workspace / "journal-full-started.json"
    lock = workspace / "lock-full-started"
    result = run_with_file_limit(started_size - 1,
                                 apply_argv(repo, plan, backup, fixture, fast, journal, lock))
    report = report_of(result)
    entry = (report.get("entries") or [{}])[0]
    check("started-write failure is reported as uncertain",
          entry.get("state") == "UNCERTAIN"
          and entry.get("reason") == "JOURNAL_WRITE_FAILED", str(report))
    check("a failed started write leaves no journal", not journal.exists())

    # After the mutation: the cleared write fails, the started event remains.
    journal = workspace / "journal-full-cleared.json"
    lock = workspace / "lock-full-cleared"
    result = run_with_file_limit(started_size + 1,
                                 apply_argv(repo, plan, backup, fixture, fast, journal, lock))
    report = report_of(result)
    entry = (report.get("entries") or [{}])[0]
    check("cleared-write failure is reported as uncertain",
          entry.get("state") == "UNCERTAIN"
          and entry.get("reason") == "JOURNAL_CLEAR_FAILED", str(report))
    check("the started event survives a failed cleared write",
          journal_state(journal) == "started", str(journal_state(journal)))
    blocked = run_apply(apply_argv(repo, plan, backup, fixture, fast, journal, lock))
    check("the surviving started event blocks a restart", blocked.returncode == 5,
          blocked.stdout)


def case_history_after_cleared(workspace: Path, repo: Path, fixture: Path, plan, backup) -> None:
    print("restart after cleared: history is appended, never truncated")
    journal = workspace / "journal-history.json"
    lock = workspace / "lock-history"
    script_path = write_script(workspace, "history", script())
    first = run_apply(apply_argv(repo, plan, backup, fixture, script_path, journal, lock))
    check("first run clears", report_of(first).get("journal_final") == "cleared", first.stdout)
    before = len(journal_events(journal))
    # The simulated device does not change between processes, so the same plan
    # stays fresh and a second full apply appends to the same journal.
    second = run_apply(apply_argv(repo, plan, backup, fixture, script_path, journal, lock))
    check("second run clears", report_of(second).get("journal_final") == "cleared", second.stdout)
    after = journal_events(journal)
    check("history kept the first events", len(after) > before, f"{before} -> {len(after)}")
    check("first event is still the first started event",
          after and after[0].get("state") == "started")


def case_two_instances(workspace: Path, repo: Path, fixture: Path, plan, backup) -> None:
    print("two instances: the exclusive lock refuses the second")
    journal = workspace / "journal-two.json"
    other_journal = workspace / "journal-two-other.json"
    lock = workspace / "lock-two"
    slow = write_script(workspace, "slow-two", script(delays={PACKAGE_A: 20000}))
    first = subprocess.Popen(apply_argv(repo, plan, backup, fixture, slow, journal, lock),
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    check("first instance took the lock", wait_for_journal(journal, "started"))
    fast = write_script(workspace, "fast-two", script())
    second = run_apply(apply_argv(repo, plan, backup, fixture, fast, other_journal, lock))
    check("second instance is refused", second.returncode == 5, second.stdout)
    check("second instance did not journal", not other_journal.exists())
    probe = subprocess.run(["flock", "-n", str(lock), "true"])
    check("a restore that takes the lock would be excluded", probe.returncode != 0)
    first.kill()
    first.wait()
    probe = subprocess.run(["flock", "-n", str(lock), "true"])
    check("the lock is free after the kill", probe.returncode == 0)


def case_bash_restore_lock_gap() -> None:
    print("Bash restore vs apply lock: source finding")
    text = (REPO / "uraam.sh").read_text(encoding="utf-8")
    start = text.index("uraam_restore()")
    end = text.index("\n}\n", start)
    body = text[start:end]
    locked = "acquire_apply_lock" in body
    journal_checked = "recover_pending_operation" in body
    if locked:
        check("Bash restore acquires the apply lock", True)
    else:
        finding("Bash restore takes no apply lock",
                "uraam_restore() in this working copy runs pm install-existing "
                "without acquiring Logs/debloat/apply.lock (main has the merged fix)")
    if journal_checked:
        check("Bash restore checks the apply journal", True)
    else:
        finding("Bash restore ignores a pending apply journal",
                "an uncertain apply journal does not block uraam_restore() in "
                "this working copy (main has the merged fix)")


def main() -> int:
    for binary in (PLAN, BACKUP, APPLY):
        if not binary.exists():
            print(f"missing Rust binary: {binary}", file=sys.stderr)
            return 2
    with tempfile.TemporaryDirectory(prefix="uraam-crash-") as tmp:
        root = Path(tmp)
        workspace = root / "workspace"
        workspace.mkdir()
        repo = ad.write_repo(root)
        fixture = write_fixture(workspace)
        plan, backup = prepare(repo, workspace, fixture, "pre")

        case_baseline(workspace, repo, fixture, plan, backup)
        case_kill_before_journal(workspace, repo, fixture, plan, backup)
        case_kill_during_mutation(workspace, repo, fixture, plan, backup)
        case_kill_after_success(workspace, repo, fixture, plan, backup)
        case_timeout(workspace, repo, fixture, plan, backup)
        case_disconnect(workspace, repo, fixture, plan, backup)
        case_unreadable_journal(workspace, repo, fixture, plan, backup)
        case_disk_full(workspace, repo, fixture, plan, backup)
        case_history_after_cleared(workspace, repo, fixture, plan, backup)
        case_two_instances(workspace, repo, fixture, plan, backup)
        case_bash_restore_lock_gap()

    if FAILURES:
        print(f"\n{len(FAILURES)} failure(s): {', '.join(FAILURES)}")
        return 1
    print("\nall crash, restart and concurrency checks passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
