//! Epistemic status: is a statement verified, inferred, or just assumed?
//!
//! This is the guard rail that keeps the system honest. Only
//! [`EpistemicStatus::Verified`] may be presented to the user as a fact, and it
//! may only be reached through tool-produced evidence.

use crate::error::{Error, Result};
use crate::json::Json;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EpistemicStatus {
    Unknown,
    Hypothesis,
    Inferred,
    Verified,
}

impl EpistemicStatus {
    pub fn label(&self) -> &'static str {
        match self {
            EpistemicStatus::Unknown => "unknown",
            EpistemicStatus::Hypothesis => "hypothesis",
            EpistemicStatus::Inferred => "inferred",
            EpistemicStatus::Verified => "verified",
        }
    }

    pub fn from_label(s: &str) -> Option<EpistemicStatus> {
        match s {
            "unknown" => Some(EpistemicStatus::Unknown),
            "hypothesis" => Some(EpistemicStatus::Hypothesis),
            "inferred" => Some(EpistemicStatus::Inferred),
            "verified" => Some(EpistemicStatus::Verified),
            _ => None,
        }
    }

    pub fn to_json(&self) -> Json {
        Json::s(self.label())
    }

    pub fn from_json(v: &Json) -> Result<EpistemicStatus> {
        let s = v
            .as_str()
            .ok_or_else(|| Error::Json("status must be a string".into()))?;
        EpistemicStatus::from_label(s)
            .ok_or_else(|| Error::Json(format!("unknown epistemic status: {}", s)))
    }

    /// May this be shown to the user as an established fact?
    pub fn is_verified(&self) -> bool {
        matches!(self, EpistemicStatus::Verified)
    }

    /// Is this an assumption of any kind?
    pub fn is_assumption(&self) -> bool {
        !self.is_verified()
    }

    /// The strongest status that two pieces of evidence support together.
    /// Verification never survives contact with an assumption.
    pub fn merge(self, other: EpistemicStatus) -> EpistemicStatus {
        if self == EpistemicStatus::Verified && other == EpistemicStatus::Verified {
            EpistemicStatus::Verified
        } else {
            let m = if self < other { self } else { other };
            match m {
                EpistemicStatus::Verified => EpistemicStatus::Inferred,
                EpistemicStatus::Inferred => EpistemicStatus::Hypothesis,
                EpistemicStatus::Hypothesis => EpistemicStatus::Hypothesis,
                EpistemicStatus::Unknown => EpistemicStatus::Unknown,
            }
        }
    }
}
