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

#[derive(Debug, Clone)]
pub struct TrainReport {
    pub steps: usize,
    pub loss_start: f32,
    pub loss_end: f32,
    pub bytes_seen: usize,
    pub path: String,
}

pub trait Runtime: Send + Sync {
    fn complete(&self, req: &CompletionRequest) -> Result<Completion>;
    fn name(&self) -> &str;
    /// Hard limit of the model's context window in tokens (approximate).
    fn context_window(&self) -> usize;
    /// In-process nets can train. HTTP/fixture runtimes return an error.
    fn train(
        &self,
        _texts: &[String],
        _steps: usize,
    ) -> Result<TrainReport> {
        Err(cortex_core::error::Error::Model(format!(
            "{} cannot train in-process",
            self.name()
        )))
    }
}
