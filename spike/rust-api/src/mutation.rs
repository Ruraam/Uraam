//! Three-state mutation traceability for reports.
//!
//! A single boolean cannot say whether a device command was verified, may
//! have run without an answer, or left the engine unable to observe the
//! result. The summary names each package under `confirmed`, `potential` or
//! `uncertain`; `uncertain` and `potential` are never a certain absence of
//! mutation.

use serde_json::{Value, json};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MutationSummary {
    /// Applied and verified on the device.
    pub confirmed: Vec<String>,
    /// A command was sent the answer cannot prove the outcome.
    pub potential: Vec<String>,
    /// The engine lost the ability to observe or record the result.
    pub uncertain: Vec<String>,
}

impl MutationSummary {
    pub fn status(&self) -> &'static str {
        if !self.uncertain.is_empty() {
            "uncertain"
        } else if !self.potential.is_empty() {
            "potential"
        } else if !self.confirmed.is_empty() {
            "confirmed"
        } else {
            "none"
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "status": self.status(),
            "confirmed": self.confirmed,
            "potential": self.potential,
            "uncertain": self.uncertain,
        })
    }
}
