//! Executing one step: propose, then verify.
//!
//! The proposal comes from the model and proves nothing. Verification runs a
//! command and its exit status is the only thing that can move a step to
//! `Verified`. A step with no verification command stays `Proposed` forever,
//! and the system says so instead of quietly calling it done.

use std::path::PathBuf;
use std::time::Duration;

use cortex_core::error::{Error, Result};
use cortex_core::id::Id;
use cortex_core::task::{Evidence, StepStatus, Task, TaskStatus};
use cortex_model::prompt::Prompt;
use cortex_model::runtime::{CompletionRequest, Runtime};
use cortex_model::structured;
use cortex_store::store::Store;

use crate::planner::refresh_task_status;
use crate::verify::run_command;

pub struct StepOutcome {
    pub step_id: Id,
    pub status: StepStatus,
    pub proposal: Option<String>,
    pub evidence_count: usize,
    pub outputs: Vec<String>,
    pub note: String,
}

pub struct StepExecutor<'a> {
    runtime: &'a dyn Runtime,
    store: &'a mut Store,
    pub cwd: PathBuf,
    pub timeout: Duration,
}

const PROPOSE_QUESTION: &str = "You are executing one step of a larger task.\n\
Produce a concrete, checkable proposal: name the exact files, the exact changes, \
and the exact commands to run. Return JSON {\"proposal\": \"...\", \"files\": \
[{\"path\": \"...\", \"change\": \"...\"}]}.\n\
Do not claim the step is done. Do not run commands yourself.";

impl<'a> StepExecutor<'a> {
    pub fn new(runtime: &'a dyn Runtime, store: &'a mut Store, cwd: PathBuf) -> StepExecutor<'a> {
        StepExecutor {
            runtime,
            store,
            cwd,
            timeout: Duration::from_secs(600),
        }
    }

    fn clone_task(&self, task_id: &str) -> Result<Task> {
        self.store
            .get_task(task_id)
            .cloned()
            .ok_or_else(|| Error::NotFound(format!("task {} not found", task_id)))
    }

    fn save(&mut self, task: &Task) -> Result<()> {
        let mut t = task.clone();
        refresh_task_status(&mut t);
        self.store.put_task(t)
    }

    /// Ask the model what to do. This never changes the step status to verified.
    pub fn propose(&mut self, task_id: &str, step_id: &str) -> Result<StepOutcome> {
        let mut task = self.clone_task(task_id)?;
        let (title, detail, acceptance, task_title) = {
            let step = task
                .steps
                .iter()
                .find(|s| s.id.as_str() == step_id)
                .ok_or_else(|| Error::NotFound(format!("step {} not found", step_id)))?;
            (
                step.title.clone(),
                step.detail.clone(),
                step.acceptance.clone(),
                task.title.clone(),
            )
        };

        let question = format!(
            "TASK: {}\nSTEP: {}\nDETAIL: {}\nACCEPTANCE CRITERIA: {}\n\n{}",
            task_title,
            title,
            detail,
            acceptance.join("; "),
            PROPOSE_QUESTION
        );
        let prompt = Prompt::new(question).without_system();
        let req = CompletionRequest::new(prompt.render())
            .with_max_tokens(self.runtime.context_window() / 4);
        let completion = self.runtime.complete(&req)?;

        let proposal = match structured::parse_block(&completion.text) {
            Some(v) => v
                .get("proposal")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| completion.text.clone()),
            None => completion.text.clone(),
        };

        let step = task
            .steps
            .iter_mut()
            .find(|s| s.id.as_str() == step_id)
            .ok_or_else(|| Error::NotFound(format!("step {} not found", step_id)))?;
        step.status = StepStatus::Proposed;
        step.add_evidence(Evidence::model_claim(
            format!("proposal for step {}", step_id),
            proposal.clone(),
        ));
        self.save(&task)?;

        Ok(StepOutcome {
            step_id: Id(step_id.to_string()),
            status: StepStatus::Proposed,
            proposal: Some(proposal),
            evidence_count: 1,
            outputs: Vec::new(),
            note: "proposal recorded; not verified".into(),
        })
    }

    /// Run the step's verification commands. Exit status decides everything.
    pub fn verify(&mut self, task_id: &str, step_id: &str) -> Result<StepOutcome> {
        let mut task = self.clone_task(task_id)?;
        let (commands, title) = {
            let step = task
                .steps
                .iter()
                .find(|s| s.id.as_str() == step_id)
                .ok_or_else(|| Error::NotFound(format!("step {} not found", step_id)))?;
            (step.verify_commands.clone(), step.title.clone())
        };
        if commands.is_empty() {
            return Ok(StepOutcome {
                step_id: Id(step_id.to_string()),
                status: StepStatus::Pending,
                proposal: None,
                evidence_count: 0,
                outputs: Vec::new(),
                note: "no verify_commands configured for this step; it cannot be verified automatically"
                    .into(),
            });
        }

        let mut outputs = Vec::new();
        let mut all_ok = true;
        for cmd in &commands {
            let r = run_command(cmd, &self.cwd, self.timeout)?;
            if !r.success() {
                all_ok = false;
            }
            outputs.push(r.summary());
        }

        let step = task
            .steps
            .iter_mut()
            .find(|s| s.id.as_str() == step_id)
            .ok_or_else(|| Error::NotFound(format!("step {} not found", step_id)))?;
        let joined = outputs.join("\n");
        let summary = if all_ok {
            format!(
                "verification passed for step {:?} ({} commands)",
                title,
                commands.len()
            )
        } else {
            format!(
                "verification FAILED for step {:?} ({} commands)",
                title,
                commands.len()
            )
        };
        step.add_evidence(Evidence::test_run(summary, joined, all_ok));
        let new_status = step.status;
        let evidence_count = step.evidence.len();
        self.save(&task)?;

        Ok(StepOutcome {
            step_id: Id(step_id.to_string()),
            status: new_status,
            proposal: None,
            evidence_count,
            outputs,
            note: if all_ok {
                "all verification commands passed".into()
            } else {
                "at least one verification command failed".into()
            },
        })
    }

    /// Propose, then verify. This is the normal way to work a step.
    pub fn run_step(&mut self, task_id: &str, step_id: &str) -> Result<StepOutcome> {
        self.propose(task_id, step_id)?;
        self.verify(task_id, step_id)
    }

    /// Verify every step of a task in order.
    pub fn run_task(&mut self, task_id: &str) -> Result<Vec<StepOutcome>> {
        let task = self.clone_task(task_id)?;
        let step_ids: Vec<String> = task.steps.iter().map(|s| s.id.as_str().to_string()).collect();
        let mut out = Vec::new();
        for id in step_ids {
            out.push(self.run_step(task_id, &id)?);
        }
        Ok(out)
    }
}

/// Convenience for callers that only have a task id and want the task status.
pub fn task_status(store: &Store, task_id: &str) -> Result<TaskStatus> {
    let t = store
        .get_task(task_id)
        .ok_or_else(|| Error::NotFound(format!("task {} not found", task_id)))?;
    Ok(t.status)
}
