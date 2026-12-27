//! The trait that makes the model swappable.

use cortex_core::error::Result;

#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub system: Option<String>,
    pub prompt: String,
    pub max_tokens: usize,
    pub temperature: f64,
    pub stop: Vec<String>,
}

impl CompletionRequest {
    pub fn new(prompt: impl Into<String>) -> CompletionRequest {
        CompletionRequest {
            system: None,
            prompt: prompt.into(),
            max_tokens: 1024,
            temperature: 0.2,
            stop: Vec::new(),
        }
    }

    pub fn with_system(mut self, s: impl Into<String>) -> Self {
        self.system = Some(s.into());
        self
    }

    pub fn with_max_tokens(mut self, n: usize) -> Self {
        self.max_tokens = n;
        self
    }
}

#[derive(Debug, Clone)]
pub struct Completion {
    pub text: String,
    pub model: String,
    pub finish_reason: String,
    /// Exactly what the runtime returned, before any parsing.
    pub raw: String,
}

pub trait Runtime: Send + Sync {
    fn complete(&self, req: &CompletionRequest) -> Result<Completion>;
    fn name(&self) -> &str;
    /// Hard limit of the model's context window in tokens (approximate).
    fn context_window(&self) -> usize;
}
