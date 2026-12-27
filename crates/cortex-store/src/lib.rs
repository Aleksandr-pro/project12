//! Long-term memory for cortex.
//!
//! Design constraints:
//!
//! * **Memory is not bounded by the context window.** Everything is persisted on
//!   disk in append-only JSONL files; only a ranked slice is ever loaded into a
//!   prompt.
//! * **Every record carries provenance.** Nothing enters the store without it.
//! * **Every mutation is auditable and reversible.** The audit log is a hash
//!   chain, so tampering and reordering are detectable.
//! * **No external dependencies.** The store builds with nothing but std.

pub mod audit;
pub mod index;
pub mod store;
pub mod text;

pub use audit::{AuditEntry, AuditLog};
pub use index::{Index, ScoredHit};
pub use store::{Store, StoreStats};
pub use text::tokenize;
