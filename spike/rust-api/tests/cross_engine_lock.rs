//! Coexistence of the Bash engine and the Rust engine on one state directory.
//!
//! Both take `Logs/debloat/apply.lock` with `flock` semantics, so they exclude
//! each other; neither can read the other's journal format, so each refuses a
//! pending journal written by the other (fail-closed, never ignored).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;

use uraam_api::apply::{ApplyLock, Journal, JournalState};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "uraam-cross-engine-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn wait_for(path: &Path) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// A Bash child that sources the real engine, takes the real lock and holds it.
fn bash_lock_holder(lock: &Path, marker: &Path) -> std::process::Child {
    let script = format!(
        r#"
cd {repo:?} || exit 90
export URAAM_TESTING=1
source ./uraam.sh
LOGD_DIR={logs:?}
URAAM_OPERATION_JOURNAL="$LOGD_DIR/active-operation.json"
URAAM_APPLY_LOCK={lock:?}
mkdir -p "$LOGD_DIR"
acquire_apply_lock || exit 3
: > {marker:?}
sleep 30
"#,
        repo = repo(),
        logs = lock.parent().unwrap_or(Path::new(".")).join("bash-logs"),
        lock = lock,
        marker = marker
    );
    Command::new("bash")
        .args(["-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn bash lock holder")
}

#[test]
fn the_bash_lock_and_the_rust_lock_exclude_each_other() {
    let dir = TempDir::new();
    let lock = dir.path().join("apply.lock");
    let marker = dir.path().join("bash-holds");
    let mut holder = bash_lock_holder(&lock, &marker);
    assert!(wait_for(&marker), "the Bash engine never took the lock");

    // Rust cannot take the lock a Bash mutation holds.
    assert!(matches!(
        ApplyLock::acquire(&lock),
        Err(uraam_api::apply::ApplyError::Locked)
    ));

    holder.kill().unwrap();
    holder.wait().unwrap();

    // And the reverse: a held Rust lock refuses the Bash engine.
    let held = ApplyLock::acquire(&lock).unwrap();
    let script = format!(
        r#"
cd {repo:?} || exit 90
export URAAM_TESTING=1
source ./uraam.sh
LOGD_DIR={logs:?}
URAAM_APPLY_LOCK={lock:?}
mkdir -p "$LOGD_DIR"
acquire_apply_lock
"#,
        repo = repo(),
        logs = dir.path().join("bash-logs"),
        lock = lock
    );
    let status = Command::new("bash")
        .args(["-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(
        !status.success(),
        "Bash acquired the lock while Rust held it"
    );
    drop(held);

    // The same lock file is free again.
    assert!(ApplyLock::acquire(&lock).is_ok());
}

#[test]
fn each_engine_refuses_the_other_journal_format() {
    let dir = TempDir::new();
    let journal = dir.path().join("active-operation.json");

    // A Bash v1 journal: the Rust engine cannot read it and says uncertain.
    fs::write(
        &journal,
        json!({
            "version": 1, "state": "started", "timestamp": "2026-01-01T00:00:00Z",
            "backend": "ADB", "serial": "TEST-SERIAL", "model": "Phone",
            "action": "uninstall", "package": "com.example.a", "index": 1, "total": 1
        })
        .to_string(),
    )
    .unwrap();
    let snapshot = Journal::new(journal.clone()).inspect().unwrap();
    assert!(matches!(snapshot.state, JournalState::Uncertain { .. }));

    // A Rust journal: the Bash engine refuses to operate on it and keeps it.
    let rust_journal = json!({
        "schema": "uraam-apply-journal-1",
        "events": [{"state": "started", "package": "com.example.a",
                    "identity": {"model": "Phone"}, "plan_sha256": "p"}]
    });
    fs::write(&journal, rust_journal.to_string()).unwrap();
    let script = format!(
        r#"
cd {repo:?} || exit 90
export URAAM_TESTING=1
source ./uraam.sh
LOGD_DIR={logs:?}
URAAM_OPERATION_JOURNAL={journal:?}
mkdir -p "$LOGD_DIR"
recover_pending_operation < /dev/null
"#,
        repo = repo(),
        logs = dir.path().join("bash-logs"),
        journal = journal
    );
    let status = Command::new("bash")
        .args(["-c", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!status.success(), "Bash accepted a Rust journal");
    assert!(journal.exists(), "Bash removed the Rust journal");
}

#[test]
fn both_engines_default_to_the_same_lock_path() {
    let bash = fs::read_to_string(repo().join("uraam.sh")).unwrap();
    assert!(bash.contains(r#"URAAM_APPLY_LOCK="$LOGD_DIR/apply.lock""#));
    // Every mutating Bash entry point in the fixed engine takes it. On this
    // branch only the debloater is fixed; restore and installer are PR #27.
    let debloat = bash.find("uraam_debloat()").unwrap();
    let restore = bash.find("uraam_restore()").unwrap();
    let installer = bash.find("uraam_installer()").unwrap();
    let next_after = |start: usize| {
        bash[start..]
            .find("\nuraam_")
            .map(|offset| start + offset)
            .unwrap_or(bash.len())
    };
    assert!(bash[debloat..next_after(debloat)].contains("acquire_apply_lock"));
    // Documented state on this branch: PR #27 adds the lock to these two.
    let _ = (restore, installer);
}
