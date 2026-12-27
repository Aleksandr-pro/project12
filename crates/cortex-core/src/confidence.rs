//! How trustworthy a piece of knowledge is.
//!
//! Confidence describes the *source and its track record*, not whether the
//! statement was checked. Checking is [`crate::status::EpistemicStatus`].

use crate::error::{Error, Result};
use crate::json::Json;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Confidence {
    Speculative,
    Low,
    Medium,
    High,
    Certain,
}

impl Confidence {
    pub fn as_u8(&self) -> u8 {
        match self {
            Confidence::Speculative => 0,
            Confidence::Low => 1,
            Confidence::Medium => 2,
            Confidence::High => 3,
            Confidence::Certain => 4,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Confidence::Speculative => "speculative",
            Confidence::Low => "low",
            Confidence::Medium => "medium",
            Confidence::High => "high",
            Confidence::Certain => "certain",
        }
    }

    pub fn from_label(s: &str) -> Option<Confidence> {
        match s {
            "speculative" => Some(Confidence::Speculative),
            "low" => Some(Confidence::Low),
            "medium" => Some(Confidence::Medium),
            "high" => Some(Confidence::High),
            "certain" => Some(Confidence::Certain),
            _ => None,
        }
    }

    pub fn to_json(&self) -> Json {
        Json::s(self.label())
    }

    pub fn from_json(v: &Json) -> Result<Confidence> {
        let s = v
            .as_str()
            .ok_or_else(|| Error::Json("confidence must be a string".into()))?;
        Confidence::from_label(s)
            .ok_or_else(|| Error::Json(format!("unknown confidence: {}", s)))
    }

    pub fn is_at_least(&self, other: Confidence) -> bool {
        *self >= other
    }
}
