//! Core domain types for the cortex system.
//!
//! Everything the system knows is represented as a [`KnowledgeUnit`] that carries
//! [`Provenance`] (where it came from), [`Confidence`] (how trustworthy it is) and
//! [`EpistemicStatus`] (whether it is verified or merely assumed).
//!
//! The central rule of the whole system: **a statement may never be presented as
//! verified unless a tool produced evidence for it.** Model output is at best
//! `EpistemicStatus::Hypothesis`.

pub mod confidence;
pub mod error;
pub mod id;
pub mod json;
pub mod provenance;
pub mod project;
pub mod sha256;
pub mod status;
pub mod task;
pub mod time;
pub mod unit;

pub use confidence::Confidence;
pub use error::{Error, Result};
pub use id::Id;
pub use provenance::{OriginKind, Provenance};
pub use status::EpistemicStatus;
pub use time::Timestamp;
