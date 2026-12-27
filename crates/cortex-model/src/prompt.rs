//! Prompt construction.
//!
//! Prompts are assembled from retrieved memory, so the model sees *sourced*
//! context with its provenance rather than a blind blob of text.

pub const DEFAULT_SYSTEM: &str = "You are cortex, a local AI system for software engineering. \
You reason about code, architecture and planning. You never invent facts: if something is not \
supported by the provided context or by a tool result, you say so and mark it as an assumption. \
When asked for structured output, emit only the requested JSON.";

#[derive(Debug, Clone, Default)]
pub struct Prompt {
    pub system: Option<String>,
    /// Context blocks, already formatted with their source.
    pub context: Vec<String>,
    pub question: String,
    /// Rough character budget for the context section.
    pub context_budget: usize,
}

impl Prompt {
    pub fn new(question: impl Into<String>) -> Prompt {
        Prompt {
            system: Some(DEFAULT_SYSTEM.to_string()),
            context: Vec::new(),
            question: question.into(),
            context_budget: 6000,
        }
    }

    pub fn with_context(mut self, blocks: &[String]) -> Self {
        self.context = blocks.to_vec();
        self
    }

    pub fn with_budget(mut self, budget: usize) -> Self {
        self.context_budget = budget;
        self
    }

    pub fn without_system(mut self) -> Self {
        self.system = None;
        self
    }

    /// Render to the single prompt string sent to the model.
    pub fn render(&self) -> String {
        let mut out = String::new();
        if let Some(sys) = &self.system {
            out.push_str(sys);
            out.push_str("\n\n");
        }
        if !self.context.is_empty() {
            out.push_str("=== CONTEXT (each block cites its source) ===\n");
            let mut used = 0usize;
            for (i, block) in self.context.iter().enumerate() {
                if used + block.len() > self.context_budget {
                    let remaining = self.context_budget.saturating_sub(used);
                    if remaining > 80 {
                        out.push_str(&format!("[{}] {}\n", i + 1, &block[..remaining]));
                    }
                    out.push_str("[context truncated to fit the model window]\n");
                    break;
                }
                out.push_str(&format!("[{}] {}\n", i + 1, block));
                used += block.len();
            }
            out.push_str("=== END CONTEXT ===\n\n");
        }
        out.push_str(&self.question);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn includes_context_and_question() {
        let p = Prompt::new("what now?")
            .with_context(&["source: [url: x | hash ab] body".to_string()]);
        let s = p.render();
        assert!(s.contains("what now?"));
        assert!(s.contains("source: [url: x | hash ab] body"));
        assert!(s.contains("CONTEXT"));
    }

    #[test]
    fn respects_budget() {
        let p = Prompt::new("q").with_context(&["x".repeat(5000)]).with_budget(200);
        let s = p.render();
        assert!(s.contains("truncated"));
        assert!(s.len() < 1200);
    }

    #[test]
    fn can_drop_system_prompt() {
        let p = Prompt::new("q").without_system();
        assert!(!p.render().contains("cortex"));
    }
}
