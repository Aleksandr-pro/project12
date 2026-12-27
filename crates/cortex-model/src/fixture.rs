//! A runtime that replays canned answers.
//!
//! This is what makes the whole system testable without a model, and it is also
//! how recorded sessions can be replayed to prove that a change did not alter
//! behaviour.

use std::collections::VecDeque;
use std::sync::Mutex;

use cortex_core::error::Result;

use crate::runtime::{Completion, CompletionRequest, Runtime};

pub struct FixtureRuntime {
    name: String,
    context_window: usize,
    rules: Vec<(String, String)>,
    sequence: Mutex<VecDeque<String>>,
    default: Mutex<String>,
    calls: Mutex<Vec<String>>,
}

impl FixtureRuntime {
    pub fn new(name: impl Into<String>, default: impl Into<String>) -> FixtureRuntime {
        FixtureRuntime {
            name: name.into(),
            context_window: 8192,
            rules: Vec::new(),
            sequence: Mutex::new(VecDeque::new()),
            default: Mutex::new(default.into()),
            calls: Mutex::new(Vec::new()),
        }
    }

    pub fn with_context_window(mut self, n: usize) -> Self {
        self.context_window = n;
        self
    }

    /// Answer `response` whenever the prompt contains `needle`.
    pub fn add_rule(mut self, needle: impl Into<String>, response: impl Into<String>) -> Self {
        self.rules.push((needle.into(), response.into()));
        self
    }

    /// Queue answers that are used in order when no rule matches.
    pub fn enqueue(&self, response: impl Into<String>) {
        self.sequence.lock().unwrap().push_back(response.into());
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    pub fn call_count(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl Runtime for FixtureRuntime {
    fn complete(&self, req: &CompletionRequest) -> Result<Completion> {
        self.calls
            .lock()
            .unwrap()
            .push(format!("{}\n---\n{}", req.system.clone().unwrap_or_default(), req.prompt));
        let mut answer = None;
        for (needle, response) in &self.rules {
            if req.prompt.contains(needle.as_str()) {
                answer = Some(response.clone());
                break;
            }
        }
        if answer.is_none() {
            answer = self.sequence.lock().unwrap().pop_front();
        }
        let text = answer.unwrap_or_else(|| self.default.lock().unwrap().clone());
        Ok(Completion {
            text: text.clone(),
            model: self.name.clone(),
            finish_reason: "fixture".into(),
            raw: text,
        })
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn context_window(&self) -> usize {
        self.context_window
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_match_by_substring() {
        let rt = FixtureRuntime::new("fixture", "default answer")
            .add_rule("borrow", "borrow answer");
        let r = rt
            .complete(&CompletionRequest::new("explain the borrow checker"))
            .unwrap();
        assert_eq!(r.text, "borrow answer");
        assert_eq!(r.model, "fixture");
    }

    #[test]
    fn falls_back_to_sequence_then_default() {
        let rt = FixtureRuntime::new("fixture", "default");
        rt.enqueue("first");
        rt.enqueue("second");
        assert_eq!(rt.complete(&CompletionRequest::new("a")).unwrap().text, "first");
        assert_eq!(rt.complete(&CompletionRequest::new("b")).unwrap().text, "second");
        assert_eq!(rt.complete(&CompletionRequest::new("c")).unwrap().text, "default");
    }

    #[test]
    fn records_prompts() {
        let rt = FixtureRuntime::new("fixture", "x");
        rt.complete(&CompletionRequest::new("hello").with_system("sys"))
            .unwrap();
        let calls = rt.calls();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].contains("hello"));
        assert!(calls[0].contains("sys"));
    }
}
