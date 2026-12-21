//! Explicit transport interface for the read-only API.
//!
//! Only simulated implementations exist in this crate. There is no ADB,
//! Shizuku, root or process execution: a transport answers from scripted data
//! and can inject latency and failures. The real transports are a later step.

use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::limits::CommandOutput;

/// The three device transports URAAM supports. Here they only label a
/// simulated session.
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

/// A device transport. Implementations are simulated in this crate.
pub trait Transport {
    fn engine_version(&self) -> &str;
    fn backend(&self) -> Option<&Backend>;
    fn run(&self, command: &str) -> Result<CommandOutput, TransportError>;
}

/// One API invocation over a transport, with an identity guard.
///
/// Every `getprop` read is compared with the first value seen for that
/// property. A disagreement is recorded and the caller refuses to emit mixed
/// identity metadata. This is stricter than the Bash API, which reads
/// properties independently; the divergence is reported, never permissive.
pub struct Session<'a> {
    transport: &'a dyn Transport,
    seen: RefCell<BTreeMap<String, String>>,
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

    pub fn run(&self, command: &str) -> Result<CommandOutput, TransportError> {
        self.transport.run(command)
    }

    /// `$(getprop <property>)` with an identity consistency check.
    pub fn getprop(&self, property: &str) -> String {
        match self.transport.run(&format!("getprop {property}")) {
            Ok(output) => {
                let value = command_substitution(&output.stdout);
                let mut seen = self.seen.borrow_mut();
                match seen.get(property) {
                    Some(previous) if previous != &value => {
                        let mut error = self.identity_error.borrow_mut();
                        if error.is_none() {
                            *error = Some(TransportError::InconsistentIdentity {
                                property: property.to_owned(),
                                previous: previous.clone(),
                                current: value.clone(),
                            });
                        }
                    }
                    Some(_) => {}
                    None => {
                        seen.insert(property.to_owned(), value.clone());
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

    struct Scripted(RefCell<std::collections::VecDeque<(String, String)>>);

    impl Scripted {
        fn new(items: &[(&str, &str)]) -> Self {
            Self(RefCell::new(
                items
                    .iter()
                    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                    .collect(),
            ))
        }
    }

    impl Transport for Scripted {
        fn engine_version(&self) -> &str {
            "5.3.0"
        }

        fn backend(&self) -> Option<&Backend> {
            None
        }

        fn run(&self, command: &str) -> Result<CommandOutput, TransportError> {
            let mut queue = self.0.borrow_mut();
            if queue.front().is_some_and(|(name, _)| name == command) {
                let (_, value) = queue.pop_front().expect("checked");
                return Ok(CommandOutput {
                    status: 0,
                    stdout: value,
                });
            }
            Err(TransportError::Unavailable)
        }
    }

    #[test]
    fn identity_guard_detects_a_changed_property() {
        let transport = Scripted::new(&[
            ("getprop ro.product.model", "A\n"),
            ("getprop ro.product.model", "B\n"),
        ]);
        let session = Session::new(&transport);
        assert_eq!(session.getprop("ro.product.model"), "A");
        assert_eq!(session.getprop("ro.product.model"), "B");
        assert!(matches!(
            session.take_identity_error(),
            Some(TransportError::InconsistentIdentity { .. })
        ));
        // Taken only once.
        assert!(session.take_identity_error().is_none());
    }

    #[test]
    fn stable_identity_has_no_error() {
        let transport = Scripted::new(&[
            ("getprop ro.product.model", "A\n"),
            ("getprop ro.product.model", "A\n"),
        ]);
        let session = Session::new(&transport);
        assert_eq!(session.getprop("ro.product.model"), "A");
        assert_eq!(session.getprop("ro.product.model"), "A");
        assert!(session.take_identity_error().is_none());
    }

    #[test]
    fn failed_property_read_is_empty_without_an_identity_error() {
        let transport = Scripted::new(&[]);
        let session = Session::new(&transport);
        assert_eq!(session.getprop("ro.product.model"), "");
        assert!(session.take_identity_error().is_none());
    }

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
}
