//! Real ADB transport, read-only.
//!
//! This is the **only** module allowed to spawn a process. It always runs the
//! same program, `adb`, with arguments built exhaustively from
//! [`DeviceCommand`] (a closed read-only enum) plus the validated device
//! serial. There is no shell, no `-c`, no free-form string and no
//! user-provided argument.
//!
//! Every invocation is bounded in time and in bytes: the child is killed on
//! the deadline or when its stdout exceeds the configured ceiling, and its
//! stderr is discarded. Exit codes are returned to the API layer, which keeps
//! the frozen JSON error contract.

use std::cell::Cell;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::apply::{ApplyResponse, ApplyTransport, RevalidatedOperation};
use crate::contract::ENGINE_VERSION;
use crate::limits::{CommandOutput, Limits, limit_or_default};
use crate::restore::{RestoreTransport, RevalidatedRestoreOperation};
use crate::state::DeviceInventoryState;
use crate::transport::{
    Backend, DeviceCommand, PackageListMode, ReadCommand, Transport, TransportError, TransportKind,
};

use uraam_core::inventory::InstalledPackages;

/// The one program this crate can execute.
const ADB: &str = "adb";
const DEFAULT_TIMEOUT_SECONDS: usize = 5;
const MAX_TIMEOUT_SECONDS: usize = 30;
const ADB_DISCOVERY_BYTES: usize = 64 * 1024;
const ADB_STATE_BYTES: usize = 4 * 1024;
const GETPROP_BYTES: usize = 64 * 1024;
const MUTATION_BYTES: usize = 64 * 1024;

/// A connected ADB transport.
pub struct AdbTransport {
    serial: String,
    backend: Backend,
    limits: Limits,
    timeout: Duration,
    transport_time: Cell<Duration>,
}

impl AdbTransport {
    /// Discover a device exactly like the Bash API: `adb devices`, then
    /// `adb -s SERIAL get-state` must answer `device`.
    ///
    /// `ANDROID_SERIAL` selects a serial when set; a serial that is not in the
    /// device list is not guessed.
    pub fn discover(limits: Limits) -> Result<Option<Self>, TransportError> {
        let started = Instant::now();
        let timeout = device_timeout();
        let devices = run_bounded(&["devices".to_owned()], timeout, ADB_DISCOVERY_BYTES)?;
        if devices.status != 0 {
            return Ok(None);
        }
        let mut serials = Vec::new();
        for line in devices.stdout.lines().skip(1) {
            let mut fields = line.split_whitespace();
            if let (Some(serial), Some("device")) = (fields.next(), fields.next())
                && is_valid_serial(serial)
            {
                serials.push(serial.to_owned());
            }
        }
        let requested = std::env::var("ANDROID_SERIAL")
            .ok()
            .filter(|serial| !serial.is_empty());
        let serial = match requested {
            Some(serial) if serials.contains(&serial) => Some(serial),
            Some(_) => None,
            None => serials.first().cloned(),
        };
        let Some(serial) = serial else {
            return Ok(None);
        };
        let state = run_bounded(
            &["-s".to_owned(), serial.clone(), "get-state".to_owned()],
            timeout,
            ADB_STATE_BYTES,
        )?;
        if state.status != 0 || state.stdout.trim() != "device" {
            return Ok(None);
        }
        Ok(Some(Self {
            backend: Backend {
                kind: TransportKind::Adb,
                serial: Some(serial.clone()),
                available: true,
            },
            serial,
            limits,
            timeout,
            transport_time: Cell::new(started.elapsed()),
        }))
    }

    /// Accumulated time spent inside ADB command invocations.
    pub fn transport_time(&self) -> Duration {
        self.transport_time.get()
    }

    fn byte_limit(&self, command: &ReadCommand) -> usize {
        match command {
            ReadCommand::GetProp(_) => GETPROP_BYTES,
            ReadCommand::ListPackages(_) => self.limits.inventory,
            ReadCommand::PackagePaths(_) => self.limits.paths,
            ReadCommand::PackageDump(_) => self.limits.dumpsys,
            // `test -e` prints nothing; a tiny ceiling is enough.
            ReadCommand::PathExists(_) => GETPROP_BYTES,
        }
    }
}

impl Transport for AdbTransport {
    fn engine_version(&self) -> &str {
        ENGINE_VERSION
    }

    fn backend(&self) -> Option<&Backend> {
        Some(&self.backend)
    }

    fn run(&self, command: &DeviceCommand) -> Result<CommandOutput, TransportError> {
        // Three shapes only: a closed read command, or one of the two typed
        // mutations that carry a revalidated operation. There is no
        // `Shell(String)` and no other mutating variant.
        let (argv, byte_limit) = match command {
            DeviceCommand::Read(read) => (read.shell_argv(), self.byte_limit(read)),
            DeviceCommand::Apply(operation) => (operation.shell_argv(), MUTATION_BYTES),
            DeviceCommand::Restore(operation) => (operation.shell_argv(), MUTATION_BYTES),
        };
        let mut args = vec!["-s".to_owned(), self.serial.clone(), "shell".to_owned()];
        args.extend(argv);
        let start = Instant::now();
        let result = run_bounded(&args, self.timeout, byte_limit);
        self.transport_time
            .set(self.transport_time.get() + start.elapsed());
        result
    }
}

/// Timeout from the same variable and grammar as the Bash API.
pub fn device_timeout() -> Duration {
    let seconds = limit_or_default(
        std::env::var("URAAM_API_DEVICE_TIMEOUT").ok().as_deref(),
        DEFAULT_TIMEOUT_SECONDS,
        MAX_TIMEOUT_SECONDS,
    );
    Duration::from_secs(seconds as u64)
}

/// ADB serials are host:port or alphanumeric device names. Refusing anything
/// else keeps a hostile `adb devices` line from becoming an argument.
fn is_valid_serial(serial: &str) -> bool {
    !serial.is_empty()
        && serial.len() <= 128
        && serial
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':'))
}

/// Run `adb` with a deadline and a byte ceiling.
///
/// Overflow and timeout both kill the child. Overflow returns status 126 with
/// no stdout, the same shape the Bash capture produces.
fn run_bounded(
    args: &[String],
    timeout: Duration,
    byte_limit: usize,
) -> Result<CommandOutput, TransportError> {
    run_program(std::path::Path::new(ADB), args, timeout, byte_limit)
}

/// The single process-spawning function. Production always passes `adb`;
/// tests pass a mock script. Arguments come from the closed whitelist.
fn run_program(
    program: &std::path::Path,
    args: &[String],
    timeout: Duration,
    byte_limit: usize,
) -> Result<CommandOutput, TransportError> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| TransportError::Unavailable)?;
    let stdout = child.stdout.take().ok_or(TransportError::Unavailable)?;
    let (sender, receiver) = mpsc::channel::<Vec<u8>>();
    let reader = std::thread::spawn(move || read_capped(stdout, byte_limit, sender));

    let deadline = Instant::now() + timeout;
    let mut collected = Vec::new();
    let mut overflow = false;
    let mut timed_out = false;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            timed_out = true;
            break;
        }
        match receiver.recv_timeout(remaining) {
            Ok(chunk) => {
                collected.extend_from_slice(&chunk);
                if collected.len() > byte_limit {
                    overflow = true;
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                timed_out = true;
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let killed = timed_out || overflow;
    if killed {
        let _ = child.kill();
    }
    let status = child.wait().map_err(|_| TransportError::Unavailable)?;
    drop(receiver);
    // A descendant that inherited stdout can keep the pipe open after the
    // direct child is killed. The deadline must still hold, so the reader is
    // detached in that case; it exits when the pipe finally closes. Real
    // `adb` is a single client process, and the bounded tests cover it.
    if !killed {
        let _ = reader.join();
    }
    if timed_out {
        return Err(TransportError::Timeout);
    }
    if overflow {
        return Ok(CommandOutput {
            status: 126,
            stdout: String::new(),
        });
    }
    Ok(CommandOutput {
        status: status.code().unwrap_or(1),
        stdout: String::from_utf8_lossy(&collected).into_owned(),
    })
}

/// Reader half: at most `byte_limit + 1` bytes are forwarded.
fn read_capped(mut stdout: impl Read, byte_limit: usize, sender: mpsc::Sender<Vec<u8>>) {
    let ceiling = byte_limit.saturating_add(1);
    let mut total = 0usize;
    let mut buffer = [0u8; 8192];
    while total < ceiling {
        match stdout.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let take = read.min(ceiling - total);
                if sender.send(buffer[..take].to_vec()).is_err() {
                    break;
                }
                total += take;
            }
        }
    }
}

/// Real apply transport over the ADB connection.
///
/// This is the only implementation outside the simulator, and it exists only
/// for the single framed real test authorised by Rom. It accepts nothing but a
/// [`RevalidatedOperation`] and always runs the fixed `adb` program through
/// [`AdbTransport::run`].
pub struct AdbApplyTransport<'a> {
    adb: &'a AdbTransport,
}

impl<'a> AdbApplyTransport<'a> {
    pub fn new(adb: &'a AdbTransport) -> Self {
        Self { adb }
    }

    fn read_inventory(&self, mode: PackageListMode) -> Result<InstalledPackages, TransportError> {
        let output = self.adb.run(&DeviceCommand::list_packages(mode))?;
        let allow_empty = matches!(
            mode,
            PackageListMode::System | PackageListMode::User | PackageListMode::Disabled
        );
        InstalledPackages::parse_pm_output(&output.stdout, allow_empty)
            .map_err(|_| TransportError::Unavailable)
    }
}

impl ApplyTransport for AdbApplyTransport<'_> {
    fn is_simulated(&self) -> bool {
        false
    }

    fn apply(&self, operation: &RevalidatedOperation) -> ApplyResponse {
        match self.adb.run(&DeviceCommand::Apply(operation.clone())) {
            Ok(output) if output.status == 0 => ApplyResponse::Success,
            Ok(output) => ApplyResponse::Failure {
                status: output.status,
                message: output.stdout,
            },
            Err(TransportError::Timeout) => ApplyResponse::Timeout,
            Err(_) => ApplyResponse::Disconnected,
        }
    }

    fn state(&self) -> Result<DeviceInventoryState, TransportError> {
        Ok(DeviceInventoryState {
            all: self.read_inventory(PackageListMode::AllIncludingUninstalled)?,
            active: self.read_inventory(PackageListMode::All)?,
            disabled: self.read_inventory(PackageListMode::Disabled)?,
        })
    }
}

/// Real restore transport over the ADB connection.
///
/// The only implementation outside the simulator. It accepts nothing but a
/// [`RevalidatedRestoreOperation`] and runs the same fixed `adb` program.
pub struct AdbRestoreTransport<'a> {
    adb: &'a AdbTransport,
}

impl<'a> AdbRestoreTransport<'a> {
    pub fn new(adb: &'a AdbTransport) -> Self {
        Self { adb }
    }

    fn read_inventory(&self, mode: PackageListMode) -> Result<InstalledPackages, TransportError> {
        let output = self.adb.run(&DeviceCommand::list_packages(mode))?;
        let allow_empty = matches!(
            mode,
            PackageListMode::System | PackageListMode::User | PackageListMode::Disabled
        );
        InstalledPackages::parse_pm_output(&output.stdout, allow_empty)
            .map_err(|_| TransportError::Unavailable)
    }
}

impl RestoreTransport for AdbRestoreTransport<'_> {
    fn is_simulated(&self) -> bool {
        false
    }

    fn restore(&mut self, operation: &RevalidatedRestoreOperation) -> ApplyResponse {
        match self.adb.run(&DeviceCommand::Restore(operation.clone())) {
            Ok(output) if output.status == 0 => ApplyResponse::Success,
            Ok(output) => ApplyResponse::Failure {
                status: output.status,
                message: output.stdout,
            },
            Err(TransportError::Timeout) => ApplyResponse::Timeout,
            Err(_) => ApplyResponse::Disconnected,
        }
    }

    fn state(&self) -> Result<DeviceInventoryState, TransportError> {
        Ok(DeviceInventoryState {
            all: self.read_inventory(PackageListMode::AllIncludingUninstalled)?,
            active: self.read_inventory(PackageListMode::All)?,
            disabled: self.read_inventory(PackageListMode::Disabled)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn mock_adb(name: &str, body: &str) -> PathBuf {
        // Unique per call: parallel tests never write the same mock twice.
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "uraam-adb-test-{}-{}-{}",
            std::process::id(),
            name,
            COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("adb");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    fn run(
        program: &std::path::Path,
        timeout_ms: u64,
        cap: usize,
    ) -> Result<CommandOutput, TransportError> {
        // A freshly written executable can transiently be ETXTBSY while
        // parallel tests run; retry the spawn, never an assertion.
        let mut last = Err(TransportError::Unavailable);
        for _ in 0..5 {
            match run_program(
                program,
                &["shell".to_owned()],
                Duration::from_millis(timeout_ms),
                cap,
            ) {
                Err(TransportError::Unavailable) => {
                    last = Err(TransportError::Unavailable);
                    std::thread::sleep(Duration::from_millis(20));
                }
                other => return other,
            }
        }
        last
    }

    #[test]
    fn successful_output_is_returned() {
        let adb = mock_adb("ok", "printf 'hello\\n'");
        let output = run(&adb, 5_000, 1024).unwrap();
        assert_eq!(output.status, 0);
        assert_eq!(output.stdout, "hello\n");
    }

    #[test]
    fn non_zero_status_keeps_partial_output() {
        let adb = mock_adb("fail", "printf 'partial'; exit 3");
        let output = run(&adb, 5_000, 1024).unwrap();
        assert_eq!(output.status, 3);
        assert_eq!(output.stdout, "partial");
    }

    #[test]
    fn exact_byte_ceiling_is_accepted_and_one_more_is_refused() {
        let adb = mock_adb("bytes", "printf '0123456789'");
        assert_eq!(run(&adb, 5_000, 10).unwrap().stdout, "0123456789");
        assert_eq!(
            run(&adb, 5_000, 9).unwrap(),
            CommandOutput {
                status: 126,
                stdout: String::new()
            }
        );
    }

    #[test]
    fn a_hanging_command_is_killed_at_the_deadline() {
        let adb = mock_adb("hang", "exec sleep 30");
        let start = Instant::now();
        assert_eq!(run(&adb, 150, 1024), Err(TransportError::Timeout));
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn missing_program_is_unavailable() {
        let path = std::path::Path::new("/nonexistent/uraam-mock-adb");
        assert_eq!(run(path, 100, 10), Err(TransportError::Unavailable));
    }

    #[test]
    fn serial_grammar_is_closed() {
        for valid in ["127.0.0.1:44085", "TEST-SERIAL", "emulator-5554", "a_b.c"] {
            assert!(is_valid_serial(valid), "{valid}");
        }
        for invalid in ["", "a b", "a;b", "a&&b", "a$(b)", "é", &"a".repeat(129)] {
            assert!(!is_valid_serial(invalid), "{invalid:?}");
        }
    }

    #[test]
    fn timeout_grammar_matches_the_bash_api() {
        assert_eq!(device_timeout(), Duration::from_secs(5));
    }
}
