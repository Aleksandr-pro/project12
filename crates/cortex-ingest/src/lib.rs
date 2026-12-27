//! Ingestion: turning URLs, repositories, local files and pasted text into
//! sourced, chunked, deduplicated memory.
//!
//! Everything that enters the store goes through here, so every unit can answer
//! two questions: *where did this come from?* and *has this exact content been
//! seen before?*

pub mod chunk;
pub mod fetch;
pub mod git;
pub mod html;
pub mod ingest;
pub mod walk;

pub use chunk::{chunk_text, Chunk};
pub use fetch::{fetch_url, FetchResult};
pub use git::{clone_repo, RepoInfo};
pub use ingest::{IngestReport, Ingester};
pub use walk::walk_files;
