//! Model abstraction.
//!
//! The system is built around one rule: **the model is a replaceable part.**
//! Everything above this crate talks to the [`Runtime`] trait, never to a
//! concrete engine. Swapping the model means editing `cortex.json`, not
//! rebuilding the system.
//!
//! Two ships-with-the-product runtimes are provided:
//!
//! * [`LocalRuntime`] talks to a local llama.cpp server or an Ollama daemon over
//!   plain HTTP on localhost. No cloud API is involved or required.
//! * [`FixtureRuntime`] replays canned answers, so the whole pipeline is testable
//!   without a model at all.

pub mod config;
pub mod fixture;
pub mod http;
pub mod local;
pub mod prompt;
pub mod runtime;
pub mod structured;

pub use config::ModelConfig;
pub use fixture::FixtureRuntime;
pub use http::{HttpClient, HttpResponse};
pub use local::{BackendKind, LocalRuntime};
pub use prompt::Prompt;
pub use runtime::{Completion, CompletionRequest, Runtime};
