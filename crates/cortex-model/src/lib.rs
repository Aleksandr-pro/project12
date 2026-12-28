//! Model abstraction.
//!
//! The system is built around one rule: **the model is a replaceable part.**
//! Everything above this crate talks to the [`Runtime`] trait, never to a
//! concrete engine. Swapping the model means editing `cortex.json`, not
//! rebuilding the system.
//!
//! Ships-with-the-product runtimes:
//!
//! * [`NativeRuntime`] — our own GPT, pure Rust, weights in `*.cortexnet`.
//!   This is the default and the phone path.
//! * [`LocalRuntime`] — optional HTTP to a local llama.cpp or Ollama daemon.
//!   Not the product neural net.
//! * [`FixtureRuntime`] — canned answers so the pipeline is testable without weights.

pub mod config;
pub mod fixture;
pub mod http;
pub mod local;
pub mod native;
pub mod prompt;
pub mod runtime;
pub mod structured;

pub use config::ModelConfig;
pub use fixture::FixtureRuntime;
pub use http::{HttpClient, HttpResponse};
pub use local::{BackendKind, LocalRuntime};
pub use native::NativeRuntime;
pub use prompt::Prompt;
pub use runtime::{Completion, CompletionRequest, Runtime, TrainReport};
