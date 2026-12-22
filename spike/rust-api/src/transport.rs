//! Explicit transport interface for the read-only API.
//!
//! A transport can only be asked for a [`DeviceCommand`], a closed enum with
//! read-only variants. There is no free-form command string, no shell, and no
//! user-provided argument anywhere in the interface. The simulated transport
//! is backed by a fixture; the real ADB transport lives in `transport_adb` and
//! is the only module allowed to spawn a process.

use std::cell::RefCell;
use std::collections::BTreeMap;

use uraam_core::package::PackageId;

use crate::limits::CommandOutput;

/// The three device transports URAAM supports.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportKind {
    Adb,
    Shizuku,
    Root,
}

impl TransportKind {
    pub fn as_str(self) -> &'static str {
        match self {
            TransportKind::Adb => "ADB",
            TransportKind::Shizuku => "SHIZUKU",
            TransportKind::Root => "ROOT",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ADB" => Some(TransportKind::Adb),
            "ROOT" => Some(TransportKind::Root),
            "SHIZUKU" => Some(TransportKind::Shizuku),
            _ => None,
        }
    }
}

/// Backend identity as reported by the API contract.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Backend {
    pub kind: TransportKind,
    pub serial: Option<String>,
    pub available: bool,
}

/// Failures a transport or the identity guard can produce.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransportError {
    /// The device or backend disappeared.
    Unavailable,
    /// The command exceeded its deadline.
    Timeout,
    /// Two reads of the same device property disagreed.
    InconsistentIdentity {
        property: String,
        previous: String,
        current: String,
    },
}

impl TransportError {
    /// Status a Bash transport would have returned, for parity in the
    /// non-identity paths.
    pub fn as_command_status(&self) -> i32 {
        match self {
            TransportError::Timeout => 124,
            TransportError::Unavailable => 1,
            TransportError::InconsistentIdentity { .. } => 1,
        }
    }
}

/// The fixed set of properties the identity logic reads.
///
/// This is a closed enum on purpose: the transport has no `getprop <any
/// string>` entry point.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum DeviceProperty {
    Manufacturer,
    Brand,
    Model,
    Release,
    OneUi,
    Miui,
    HyperOs,
    Oxygen,
    ColorOs,
    RealmeUi,
    Emui,
    Harmony,
    Magic,
    ZenUi,
    MyUx,
    Funtouch,
    OriginOs,
    Lineage,
    Nothing,
}

impl DeviceProperty {
    pub fn key(self) -> &'static str {
        match self {
            DeviceProperty::Manufacturer => "ro.product.manufacturer",
            DeviceProperty::Brand => "ro.product.brand",
            DeviceProperty::Model => "ro.product.model",
            DeviceProperty::Release => "ro.build.version.release",
            DeviceProperty::OneUi => "ro.build.version.oneui",
            DeviceProperty::Miui => "ro.miui.ui.version.name",
            DeviceProperty::HyperOs => "ro.mi.os.version.name",
            DeviceProperty::Oxygen => "ro.oxygen.version",
            DeviceProperty::ColorOs => "ro.build.version.opporom",
            DeviceProperty::RealmeUi => "ro.build.version.realmeui",
            DeviceProperty::Emui => "ro.build.version.emui",
            DeviceProperty::Harmony => "hw_sc.build.platform.version",
            DeviceProperty::Magic => "ro.build.version.magic",
            DeviceProperty::ZenUi => "ro.build.version.zenui",
            DeviceProperty::MyUx => "ro.build.version.myux",
            DeviceProperty::Funtouch => "ro.vivo.os.version",
            DeviceProperty::OriginOs => "ro.vivo.os.name",
            DeviceProperty::Lineage => "ro.lineage.version",
            DeviceProperty::Nothing => "ro.nothing.version",
        }
    }
}

/// `pm list packages` subset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageListMode {
    /// Active packages for user 0 (`pm list packages --user 0`).
    All,
    /// Every package known to Package Manager, including uninstalled ones
    /// (`pm list packages -u --user 0`). Read-only; needed by backups.
    AllIncludingUninstalled,
    System,
    User,
    /// Disabled packages for user 0 (`pm list packages -d --user 0`).
    Disabled,
}

impl PackageListMode {
    fn fixture_key(self) -> &'static str {
        match self {
            PackageListMode::All => "pm list packages --user 0",
            PackageListMode::AllIncludingUninstalled => "pm list packages -u --user 0",
            PackageListMode::System => "pm list packages -s --user 0",
            PackageListMode::User => "pm list packages -3 --user 0",
            PackageListMode::Disabled => "pm list packages -d --user 0",
        }
    }
}

/// The closed whitelist of read-only device commands.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReadCommand {
    GetProp(DeviceProperty),
    ListPackages(PackageListMode),
    PackagePaths(PackageId),
    PackageDump(PackageId),
    /// Whether one strictly validated absolute path exists on the device.
    PathExists(ValidatedAbsolutePath),
}

/// An absolute device path that passed the closed path grammar.
///
/// Private field, no public constructor: the only way to build one is
/// [`ValidatedAbsolutePath::parse`], so it can never carry a shell
/// metacharacter into `test -e`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ValidatedAbsolutePath(String);

impl ValidatedAbsolutePath {
    pub fn parse(path: &str) -> Option<Self> {
        crate::package_info::valid_apk_path(path).then(|| Self(path.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl ReadCommand {
    /// Key used by the fixture format and by the Bash mock transport.
    pub fn fixture_key(&self) -> String {
        match self {
            ReadCommand::GetProp(property) => format!("getprop {}", property.key()),
            ReadCommand::ListPackages(mode) => mode.fixture_key().to_owned(),
            ReadCommand::PackagePaths(package) => {
                format!("pm path --user 0 {package}")
            }
            ReadCommand::PackageDump(package) => format!("dumpsys package {package}"),
            ReadCommand::PathExists(path) => format!("test -e {}", path.as_str()),
        }
    }

    /// The on-device argv, without the `adb ... shell` wrapper.
    ///
    /// Every element is either a constant or a grammar-validated package id.
    pub fn shell_argv(&self) -> Vec<String> {
        match self {
            ReadCommand::GetProp(property) => {
                vec!["getprop".to_owned(), property.key().to_owned()]
            }
            ReadCommand::ListPackages(PackageListMode::All) => {
                vec!["pm", "list", "packages", "--user", "0"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            }
            ReadCommand::ListPackages(PackageListMode::AllIncludingUninstalled) => {
                vec!["pm", "list", "packages", "-u", "--user", "0"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            }
            ReadCommand::ListPackages(PackageListMode::Disabled) => {
                vec!["pm", "list", "packages", "-d", "--user", "0"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            }
            ReadCommand::ListPackages(PackageListMode::System) => {
                vec!["pm", "list", "packages", "-s", "--user", "0"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            }
            ReadCommand::ListPackages(PackageListMode::User) => {
                vec!["pm", "list", "packages", "-3", "--user", "0"]
                    .into_iter()
                    .map(str::to_owned)
                    .collect()
            }
            ReadCommand::PackagePaths(package) => {
                vec![
                    "pm".to_owned(),
                    "path".to_owned(),
                    "--user".to_owned(),
                    "0".to_owned(),
                    package.as_str().to_owned(),
                ]
            }
            ReadCommand::PackageDump(package) => vec![
                "dumpsys".to_owned(),
                "package".to_owned(),
                package.as_str().to_owned(),
            ],
            ReadCommand::PathExists(path) => {
                vec!["test".to_owned(), "-e".to_owned(), path.as_str().to_owned()]
            }
        }
    }
}

/// Everything the engine can ask a transport to do.
///
/// The read variants are the whole step-4 surface. The single mutating variant
/// carries a [`crate::apply::RevalidatedOperation`], a token with private
/// fields that only the apply engine can create after revalidation under the
/// lock. There is no `Shell(String)`, no free-form argument and no second
/// mutating variant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeviceCommand {
    Read(ReadCommand),
    Apply(crate::apply::RevalidatedOperation),
    Restore(crate::restore::RevalidatedRestoreOperation),
}

impl DeviceCommand {
    pub fn getprop(property: DeviceProperty) -> Self {
        Self::Read(ReadCommand::GetProp(property))
    }

    pub fn list_packages(mode: PackageListMode) -> Self {
        Self::Read(ReadCommand::ListPackages(mode))
    }

    pub fn package_paths(package: PackageId) -> Self {
        Self::Read(ReadCommand::PackagePaths(package))
    }

    pub fn package_dump(package: PackageId) -> Self {
        Self::Read(ReadCommand::PackageDump(package))
    }

    pub fn path_exists(path: ValidatedAbsolutePath) -> Self {
        Self::Read(ReadCommand::PathExists(path))
    }

    /// The read command, if this is not a mutation.
    pub fn as_read(&self) -> Option<&ReadCommand> {
        match self {
            DeviceCommand::Read(command) => Some(command),
            DeviceCommand::Apply(_) | DeviceCommand::Restore(_) => None,
        }
    }

    pub fn fixture_key(&self) -> Option<String> {
        self.as_read().map(ReadCommand::fixture_key)
    }

    pub fn shell_argv(&self) -> Option<Vec<String>> {
        self.as_read().map(ReadCommand::shell_argv)
    }
}

/// A device transport.
pub trait Transport {
    fn engine_version(&self) -> &str;
    fn backend(&self) -> Option<&Backend>;
    fn run(&self, command: &DeviceCommand) -> Result<CommandOutput, TransportError>;
}

/// Transport used when no device is reachable. It reports no backend, so the
/// API answers the disconnected `device-info` payload or error 4 exactly as
/// the Bash API does.
pub struct UnavailableTransport {
    pub engine_version: String,
}

impl Transport for UnavailableTransport {
    fn engine_version(&self) -> &str {
        &self.engine_version
    }

    fn backend(&self) -> Option<&Backend> {
        None
    }

    fn run(&self, _command: &DeviceCommand) -> Result<CommandOutput, TransportError> {
        Err(TransportError::Unavailable)
    }
}

/// One API invocation over a transport, with an identity guard.
///
/// Every property read is compared with the first value seen for that
/// property. A disagreement is recorded and the caller refuses to emit mixed
/// identity metadata. This is stricter than the Bash API, which reads
/// properties independently; the divergence is reported, never permissive.
pub struct Session<'a> {
    transport: &'a dyn Transport,
    seen: RefCell<BTreeMap<DeviceProperty, String>>,
    identity_error: RefCell<Option<TransportError>>,
}

impl<'a> Session<'a> {
    pub fn new(transport: &'a dyn Transport) -> Self {
        Self {
            transport,
            seen: RefCell::new(BTreeMap::new()),
            identity_error: RefCell::new(None),
        }
    }

    pub fn backend(&self) -> Option<&Backend> {
        self.transport.backend()
    }

    pub fn run(&self, command: DeviceCommand) -> Result<CommandOutput, TransportError> {
        self.transport.run(&command)
    }

    /// `$(getprop <property>)` with an identity consistency check.
    pub fn getprop(&self, property: DeviceProperty) -> String {
        match self.transport.run(&DeviceCommand::getprop(property)) {
            Ok(output) => {
                let value = command_substitution(&output.stdout);
                let mut seen = self.seen.borrow_mut();
                match seen.get(&property) {
                    Some(previous) if previous != &value => {
                        let mut error = self.identity_error.borrow_mut();
                        if error.is_none() {
                            *error = Some(TransportError::InconsistentIdentity {
                                property: property.key().to_owned(),
                                previous: previous.clone(),
                                current: value.clone(),
                            });
                        }
                    }
                    Some(_) => {}
                    None => {
                        seen.insert(property, value.clone());
                    }
                }
                value
            }
            // A failed property read is empty, like the engine's `|| true`.
            Err(_) => String::new(),
        }
    }

    /// Take the first identity inconsistency, if any.
    pub fn take_identity_error(&self) -> Option<TransportError> {
        self.identity_error.borrow_mut().take()
    }
}

/// Bash command substitution semantics for text captured from a command:
/// NUL bytes are dropped, then trailing newlines are removed.
pub fn command_substitution(value: &str) -> String {
    value.replace('\0', "").trim_end_matches('\n').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_kinds_map_to_the_contract_strings() {
        for kind in [
            TransportKind::Adb,
            TransportKind::Shizuku,
            TransportKind::Root,
        ] {
            assert_eq!(TransportKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(TransportKind::parse("MAGIC"), None);
    }

    #[test]
    fn error_statuses_are_fail_closed() {
        assert_eq!(TransportError::Timeout.as_command_status(), 124);
        assert_eq!(TransportError::Unavailable.as_command_status(), 1);
    }

    #[test]
    fn every_device_command_is_read_only_and_built_from_constants_or_validated_ids() {
        let package = PackageId::parse_api("com.example.app").unwrap();
        let commands = [
            ReadCommand::GetProp(DeviceProperty::Model),
            ReadCommand::ListPackages(PackageListMode::All),
            ReadCommand::ListPackages(PackageListMode::AllIncludingUninstalled),
            ReadCommand::ListPackages(PackageListMode::System),
            ReadCommand::ListPackages(PackageListMode::User),
            ReadCommand::ListPackages(PackageListMode::Disabled),
            ReadCommand::PackagePaths(package.clone()),
            ReadCommand::PackageDump(package),
        ];
        for command in commands {
            let argv = command.shell_argv();
            assert!(!argv.is_empty());
            let joined = argv.join(" ");
            for forbidden in [
                "uninstall",
                "disable",
                "install",
                "clear",
                "&&",
                ";",
                "|",
                "$(",
            ] {
                assert!(!joined.contains(forbidden), "{joined}");
            }
            assert!(
                argv[0] == "getprop" || argv[0] == "pm" || argv[0] == "dumpsys",
                "{joined}"
            );
        }
    }

    #[test]
    fn package_id_is_one_argument_and_never_a_shell_word() {
        let package = PackageId::parse_api("com.example.app").unwrap();
        let argv = ReadCommand::PackageDump(package).shell_argv();
        assert_eq!(argv, ["dumpsys", "package", "com.example.app"]);
    }
}
