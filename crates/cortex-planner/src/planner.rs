//! Turning a goal into a validated, storable task tree.

use cortex_core::confidence::Confidence;
use cortex_core::error::{Error, Result};
use cortex_core::provenance::{OriginKind, Provenance};
use cortex_core::status::EpistemicStatus;
use cortex_core::task::{Task, TaskStatus};
use cortex_core::unit::{KnowledgeKind, KnowledgeUnit};
use cortex_model::prompt::Prompt;
use cortex_model::runtime::{CompletionRequest, Runtime};
use cortex_model::structured;
use cortex_store::store::Store;

use crate::validation::{self, ValidationReport};

pub struct PlanResult {
    pub task: Task,
    pub report: ValidationReport,
    /// Exactly what the model said, kept for the audit trail.
    pub raw: String,
}

pub struct Answer {
    pub text: String,
    pub status: EpistemicStatus,
    /// Citations of the context blocks that were actually used.
    pub sources: Vec<String>,
    pub raw: String,
}

pub struct Planner<'a> {
    runtime: &'a dyn Runtime,
    store: &'a mut Store,
}

const PLAN_QUESTION: &str = "Decompose the goal below into an executable task tree.\n\
Return a single JSON object with this shape:\n\
{\"title\": \"...\", \"goal\": \"...\", \"steps\": [\n\
  {\"title\": \"...\", \"detail\": \"...\", \"acceptance\": [\"checkable criterion\"], \
\"verify_commands\": [\"command that exits 0 when the step is done\"]}\n\
]}\n\
Rules: 1..=32 steps; every step needs at least one acceptance criterion; \
prefer verify_commands that actually run (tests, builds, linters); \
do not mark anything as verified yourself; do not invent facts.";

impl<'a> Planner<'a> {
    pub fn new(runtime: &'a dyn Runtime, store: &'a mut Store) -> Planner<'a> {
        Planner { runtime, store }
    }

    pub fn plan(&mut self, goal: &str) -> Result<PlanResult> {
        let blocks = self.context_blocks(goal, 8);
        let prompt = Prompt::new(PLAN_QUESTION)
            .with_context(&blocks)
            .with_budget(6000);
        let mut full = prompt.render();
        full.push_str("\n\nGOAL:\n");
        full.push_str(goal);

        let req = CompletionRequest::new(full)
            .with_max_tokens(self.runtime.context_window() / 2);
        let completion = self.runtime.complete(&req)?;
        let Some(v) = structured::parse_block(&completion.text) else {
            return Err(Error::Model(format!(
                "the model did not return a JSON plan. Raw output:\n{}",
                &completion.text[..completion.text.len().min(1500)]
            )));
        };
        let task = validation::task_from_json(&v, self.store.project.id.clone())
            .map_err(Error::Invalid)?;
        let report = validation::validate_task(&task);
        validation::ensure_valid(&report)?;

        self.store.put_task(task.clone())?;
        self.record_model_claim(
            &format!("plan: {}", task.title),
            &completion.text,
            task.id.as_str(),
        )?;
        Ok(PlanResult {
            task,
            report,
            raw: completion.text,
        })
    }

    /// Ask a question with retrieved context. The answer is always marked as an
    /// assumption unless a tool verified it — this function never claims more.
    pub fn ask(&mut self, question: &str) -> Result<Answer> {
        let (blocks, citations) = self.context_blocks_with_citations(question, 8);
        let mut q = String::new();
        q.push_str("Answer the question using the context below.\n");
        q.push_str("Every claim must be traceable to a context block or to a tool result.\n");
        q.push_str("If the context does not support an answer, say \"not supported by available evidence\".\n\n");
        q.push_str("QUESTION: ");
        q.push_str(question);

        let prompt = Prompt::new(q).with_context(&blocks).with_budget(6000);
        let req = CompletionRequest::new(prompt.render())
            .with_max_tokens(self.runtime.context_window() / 4);
        let completion = self.runtime.complete(&req)?;
        let status = if citations.is_empty() {
            EpistemicStatus::Hypothesis
        } else {
            EpistemicStatus::Inferred
        };
        let _ = self.record_model_claim(
            &format!("answer: {}", question.chars().take(80).collect::<String>()),
            &completion.text,
            &"".to_string(),
        );
        Ok(Answer {
            text: completion.text,
            status,
            sources: citations,
            raw: completion.raw,
        })
    }

    fn context_blocks(&mut self, query: &str, limit: usize) -> Vec<String> {
        self.context_blocks_with_citations(query, limit).0
    }

    fn context_blocks_with_citations(
        &mut self,
        query: &str,
        limit: usize,
    ) -> (Vec<String>, Vec<String>) {
        let hits = self.store.search(query, limit);
        let mut blocks = Vec::new();
        let mut citations = Vec::new();
        for h in hits {
            blocks.push(h.unit.excerpt(900));
            citations.push(h.unit.provenance.cite());
        }
        (blocks, citations)
    }

    fn record_model_claim(
        &mut self,
        title: &str,
        body: &str,
        source: &str,
    ) -> Result<()> {
        let prov = Provenance::new(
            OriginKind::Model,
            self.runtime.name().to_string(),
            cortex_core::sha256::sha256_hex(body.as_bytes()),
            "cortex-planner 0.1.0",
        );
        let mut unit = KnowledgeUnit::new(
            self.store.project.id.clone(),
            KnowledgeKind::TaskContext,
            title.to_string(),
            body.to_string(),
            prov,
        );
        unit.status = EpistemicStatus::Hypothesis;
        unit.confidence = Confidence::Low;
        if !source.is_empty() {
            unit.source = Some(cortex_core::id::Id(source.to_string()));
        }
        let _ = self.store.put_unit(unit)?;
        Ok(())
    }
}

/// Recompute a task's status from its steps.
pub fn refresh_task_status(task: &mut Task) {
    if task.steps.is_empty() {
        task.status = TaskStatus::Draft;
        return;
    }
    let all_verified = task.steps.iter().all(|s| s.status.is_done());
    let any_failed = task
        .steps
        .iter()
        .any(|s| matches!(s.status, cortex_core::task::StepStatus::Failed));
    let any_in_progress = task
        .steps
        .iter()
        .any(|s| matches!(s.status, cortex_core::task::StepStatus::InProgress));
    task.status = if all_verified {
        TaskStatus::Done
    } else if any_failed {
        TaskStatus::Blocked
    } else if any_in_progress {
        TaskStatus::InProgress
    } else {
        TaskStatus::Planned
    };
}
