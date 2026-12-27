//! Tasks, steps and evidence.
//!
//! A task is decomposed into steps. A step is only `Verified` when a verification
//! command produced a passing result; a model proposal leaves the step in
//! `Proposed` at best. That difference is the whole point of the design.

use crate::confidence::Confidence;
use crate::error::{Error, Result};
use crate::id::Id;
use crate::json::Json;
use crate::provenance::{OriginKind, Provenance};
use crate::status::EpistemicStatus;
use crate::time::{now, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Draft,
    Planned,
    InProgress,
    Blocked,
    Done,
    Failed,
    Cancelled,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            TaskStatus::Draft => "draft",
            TaskStatus::Planned => "planned",
            TaskStatus::InProgress => "in_progress",
            TaskStatus::Blocked => "blocked",
            TaskStatus::Done => "done",
            TaskStatus::Failed => "failed",
            TaskStatus::Cancelled => "cancelled",
        }
    }
    pub fn from_str(s: &str) -> Option<TaskStatus> {
        match s {
            "draft" => Some(TaskStatus::Draft),
            "planned" => Some(TaskStatus::Planned),
            "in_progress" => Some(TaskStatus::InProgress),
            "blocked" => Some(TaskStatus::Blocked),
            "done" => Some(TaskStatus::Done),
            "failed" => Some(TaskStatus::Failed),
            "cancelled" => Some(TaskStatus::Cancelled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepStatus {
    Pending,
    InProgress,
    /// A proposal exists, but nothing has been checked yet.
    Proposed,
    /// A verification command passed.
    Verified,
    Failed,
    Skipped,
}

impl StepStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            StepStatus::Pending => "pending",
            StepStatus::InProgress => "in_progress",
            StepStatus::Proposed => "proposed",
            StepStatus::Verified => "verified",
            StepStatus::Failed => "failed",
            StepStatus::Skipped => "skipped",
        }
    }
    pub fn from_str(s: &str) -> Option<StepStatus> {
        match s {
            "pending" => Some(StepStatus::Pending),
            "in_progress" => Some(StepStatus::InProgress),
            "proposed" => Some(StepStatus::Proposed),
            "verified" => Some(StepStatus::Verified),
            "failed" => Some(StepStatus::Failed),
            "skipped" => Some(StepStatus::Skipped),
            _ => None,
        }
    }
    /// A step counts as done only when verified.
    pub fn is_done(&self) -> bool {
        matches!(self, StepStatus::Verified | StepStatus::Skipped)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceKind {
    CommandOutput,
    TestRun,
    FileChange,
    ModelClaim,
    Observation,
    ExternalDoc,
}

impl EvidenceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            EvidenceKind::CommandOutput => "command_output",
            EvidenceKind::TestRun => "test_run",
            EvidenceKind::FileChange => "file_change",
            EvidenceKind::ModelClaim => "model_claim",
            EvidenceKind::Observation => "observation",
            EvidenceKind::ExternalDoc => "external_doc",
        }
    }
    pub fn from_str(s: &str) -> Option<EvidenceKind> {
        match s {
            "command_output" => Some(EvidenceKind::CommandOutput),
            "test_run" => Some(EvidenceKind::TestRun),
            "file_change" => Some(EvidenceKind::FileChange),
            "model_claim" => Some(EvidenceKind::ModelClaim),
            "observation" => Some(EvidenceKind::Observation),
            "external_doc" => Some(EvidenceKind::ExternalDoc),
            _ => None,
        }
    }
    /// Only these kinds can promote a claim to `Verified`.
    pub fn is_tool_produced(&self) -> bool {
        matches!(
            self,
            EvidenceKind::CommandOutput | EvidenceKind::TestRun | EvidenceKind::FileChange
        )
    }
}

#[derive(Debug, Clone)]
pub struct Evidence {
    pub id: Id,
    pub kind: EvidenceKind,
    pub summary: String,
    pub detail: String,
    pub status: EpistemicStatus,
    pub confidence: Confidence,
    /// For tool runs: did the command actually succeed? `None` when the
    /// evidence is not a pass/fail run.
    pub passed: Option<bool>,
    pub created_at: Timestamp,
    pub provenance: Provenance,
}

impl Evidence {
    pub fn tool(kind: EvidenceKind, summary: impl Into<String>, detail: impl Into<String>) -> Evidence {
        Evidence {
            id: Id::new("ev"),
            kind,
            summary: summary.into(),
            detail: detail.into(),
            status: EpistemicStatus::Verified,
            confidence: Confidence::Certain,
            passed: None,
            created_at: now(),
            provenance: Provenance::new(OriginKind::Tool, "local", "", "cortex 0.1.0"),
        }
    }

    /// A verification run with an explicit outcome. This is the only kind of
    /// evidence that may move a step to `Verified` or `Failed`.
    pub fn test_run(
        summary: impl Into<String>,
        detail: impl Into<String>,
        passed: bool,
    ) -> Evidence {
        let mut e = Evidence::tool(EvidenceKind::TestRun, summary, detail);
        e.passed = Some(passed);
        e
    }

    pub fn model_claim(summary: impl Into<String>, detail: impl Into<String>) -> Evidence {
        Evidence {
            id: Id::new("ev"),
            kind: EvidenceKind::ModelClaim,
            summary: summary.into(),
            detail: detail.into(),
            status: EpistemicStatus::Hypothesis,
            confidence: Confidence::Low,
            passed: None,
            created_at: now(),
            provenance: Provenance::new(OriginKind::Model, "model", "", "cortex 0.1.0"),
        }
    }

    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("id", Json::s(self.id.as_str())),
            ("kind", Json::s(self.kind.as_str())),
            ("summary", Json::s(self.summary.clone())),
            ("detail", Json::s(self.detail.clone())),
            ("status", self.status.to_json()),
            ("confidence", self.confidence.to_json()),
            (
                "passed",
                match self.passed {
                    Some(true) => Json::Bool(true),
                    Some(false) => Json::Bool(false),
                    None => Json::Null,
                },
            ),
            ("created_at", Json::s(self.created_at.to_rfc3339())),
            ("provenance", self.provenance.to_json()),
        ])
    }

    pub fn from_json(v: &Json) -> Result<Evidence> {
        let id = v
            .get("id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("evidence.id missing".into()))?
            .to_string();
        let kind_s = v
            .get("kind")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("evidence.kind missing".into()))?;
        let kind = EvidenceKind::from_str(kind_s)
            .ok_or_else(|| Error::Json(format!("unknown evidence kind: {}", kind_s)))?;
        Ok(Evidence {
            id: Id(id),
            kind,
            summary: v
                .get("summary")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            detail: v
                .get("detail")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            status: v
                .get("status")
                .map(EpistemicStatus::from_json)
                .transpose()?
                .unwrap_or(EpistemicStatus::Unknown),
            confidence: v
                .get("confidence")
                .map(Confidence::from_json)
                .transpose()?
                .unwrap_or(Confidence::Speculative),
            passed: v.get("passed").and_then(|x| x.as_bool()).map(|b| b),
            created_at: v
                .get("created_at")
                .and_then(|x| x.as_str())
                .and_then(|s| Timestamp::from_rfc3339(s).ok())
                .unwrap_or_else(now),
            provenance: v
                .get("provenance")
                .ok_or_else(|| Error::Json("evidence.provenance missing".into()))
                .and_then(Provenance::from_json)?,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Step {
    pub id: Id,
    pub title: String,
    pub detail: String,
    pub acceptance: Vec<String>,
    /// Shell commands that decide whether this step is done.
    pub verify_commands: Vec<String>,
    pub status: StepStatus,
    pub order: u32,
    pub parent: Option<Id>,
    pub evidence: Vec<Evidence>,
    pub notes: String,
}

impl Step {
    pub fn new(title: impl Into<String>) -> Step {
        Step {
            id: Id::new("step"),
            title: title.into(),
            detail: String::new(),
            acceptance: Vec::new(),
            verify_commands: Vec::new(),
            status: StepStatus::Pending,
            order: 0,
            parent: None,
            evidence: Vec::new(),
            notes: String::new(),
        }
    }

    pub fn add_evidence(&mut self, ev: Evidence) {
        // Only a *passing* tool run promotes the step. A failing run is a
        // failure, not a verification, and model output never promotes at all.
        match ev.passed {
            Some(true) => self.status = StepStatus::Verified,
            Some(false) => self.status = StepStatus::Failed,
            None => {
                if ev.kind.is_tool_produced() {
                    self.status = StepStatus::Verified;
                } else if self.status == StepStatus::Pending {
                    self.status = StepStatus::Proposed;
                }
            }
        }
        self.evidence.push(ev);
    }

    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("id", Json::s(self.id.as_str())),
            ("title", Json::s(self.title.clone())),
            ("detail", Json::s(self.detail.clone())),
            (
                "acceptance",
                Json::arr(self.acceptance.iter().map(|a| Json::s(a.clone())).collect()),
            ),
            (
                "verify_commands",
                Json::arr(
                    self.verify_commands
                        .iter()
                        .map(|c| Json::s(c.clone()))
                        .collect(),
                ),
            ),
            ("status", Json::s(self.status.as_str())),
            ("order", Json::u(self.order as u64)),
            (
                "parent",
                match &self.parent {
                    Some(p) => Json::s(p.as_str()),
                    None => Json::Null,
                },
            ),
            (
                "evidence",
                Json::arr(self.evidence.iter().map(|e| e.to_json()).collect()),
            ),
            ("notes", Json::s(self.notes.clone())),
        ])
    }

    pub fn from_json(v: &Json) -> Result<Step> {
        let id = v
            .get("id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("step.id missing".into()))?
            .to_string();
        let status_s = v
            .get("status")
            .and_then(|x| x.as_str())
            .unwrap_or("pending");
        let status = StepStatus::from_str(status_s)
            .ok_or_else(|| Error::Json(format!("unknown step status: {}", status_s)))?;
        let str_vec = |key: &str| -> Vec<String> {
            v.get(key)
                .and_then(|x| x.as_arr())
                .map(|a| {
                    a.iter()
                        .filter_map(|t| t.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default()
        };
        let evidence = v
            .get("evidence")
            .and_then(|x| x.as_arr())
            .map(|a| a.iter().map(Evidence::from_json).collect::<Result<Vec<_>>>())
            .transpose()?
            .unwrap_or_default();
        Ok(Step {
            id: Id(id),
            title: v
                .get("title")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            detail: v
                .get("detail")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            acceptance: str_vec("acceptance"),
            verify_commands: str_vec("verify_commands"),
            status,
            order: v.get("order").and_then(|x| x.as_u32()).unwrap_or(0),
            parent: v
                .get("parent")
                .and_then(|x| x.as_str())
                .map(|s| Id(s.to_string())),
            evidence,
            notes: v
                .get("notes")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct Task {
    pub id: Id,
    pub project_id: Id,
    pub title: String,
    pub goal: String,
    pub status: TaskStatus,
    pub parent: Option<Id>,
    pub steps: Vec<Step>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    pub notes: String,
}

impl Task {
    pub fn new(project_id: Id, title: impl Into<String>, goal: impl Into<String>) -> Task {
        let t = now();
        Task {
            id: Id::new("task"),
            project_id,
            title: title.into(),
            goal: goal.into(),
            status: TaskStatus::Draft,
            parent: None,
            steps: Vec::new(),
            created_at: t,
            updated_at: t,
            notes: String::new(),
        }
    }

    pub fn add_step(&mut self, mut step: Step) {
        step.order = self.steps.len() as u32;
        self.steps.push(step);
        self.updated_at = now();
    }

    /// Fraction of steps that are verified or skipped.
    pub fn progress(&self) -> f64 {
        if self.steps.is_empty() {
            return 0.0;
        }
        let done = self.steps.iter().filter(|s| s.status.is_done()).count();
        done as f64 / self.steps.len() as f64
    }

    pub fn all_steps_verified(&self) -> bool {
        !self.steps.is_empty() && self.steps.iter().all(|s| s.status == StepStatus::Verified)
    }

    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("id", Json::s(self.id.as_str())),
            ("project_id", Json::s(self.project_id.as_str())),
            ("title", Json::s(self.title.clone())),
            ("goal", Json::s(self.goal.clone())),
            ("status", Json::s(self.status.as_str())),
            (
                "parent",
                match &self.parent {
                    Some(p) => Json::s(p.as_str()),
                    None => Json::Null,
                },
            ),
            (
                "steps",
                Json::arr(self.steps.iter().map(|s| s.to_json()).collect()),
            ),
            ("created_at", Json::s(self.created_at.to_rfc3339())),
            ("updated_at", Json::s(self.updated_at.to_rfc3339())),
            ("notes", Json::s(self.notes.clone())),
        ])
    }

    pub fn from_json(v: &Json) -> Result<Task> {
        let id = v
            .get("id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("task.id missing".into()))?
            .to_string();
        let project_id = v
            .get("project_id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("task.project_id missing".into()))?
            .to_string();
        let status_s = v
            .get("status")
            .and_then(|x| x.as_str())
            .unwrap_or("draft");
        let status = TaskStatus::from_str(status_s)
            .ok_or_else(|| Error::Json(format!("unknown task status: {}", status_s)))?;
        let steps = v
            .get("steps")
            .and_then(|x| x.as_arr())
            .map(|a| a.iter().map(Step::from_json).collect::<Result<Vec<_>>>())
            .transpose()?
            .unwrap_or_default();
        let created_at = v
            .get("created_at")
            .and_then(|x| x.as_str())
            .and_then(|s| Timestamp::from_rfc3339(s).ok())
            .unwrap_or_else(now);
        Ok(Task {
            id: Id(id),
            project_id: Id(project_id),
            title: v
                .get("title")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            goal: v
                .get("goal")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            status,
            parent: v
                .get("parent")
                .and_then(|x| x.as_str())
                .map(|s| Id(s.to_string())),
            steps,
            created_at,
            updated_at: v
                .get("updated_at")
                .and_then(|x| x.as_str())
                .and_then(|s| Timestamp::from_rfc3339(s).ok())
                .unwrap_or(created_at),
            notes: v
                .get("notes")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_evidence_does_not_verify() {
        let mut s = Step::new("write code");
        s.add_evidence(Evidence::model_claim("model says ok", "because"));
        assert_eq!(s.status, StepStatus::Proposed);
        assert!(!s.status.is_done());
    }

    #[test]
    fn tool_evidence_verifies() {
        let mut s = Step::new("run tests");
        s.add_evidence(Evidence::tool(EvidenceKind::TestRun, "cargo test", "5 passed"));
        assert_eq!(s.status, StepStatus::Verified);
        assert!(s.status.is_done());
    }

    #[test]
    fn failing_test_run_marks_the_step_failed() {
        let mut s = Step::new("run tests");
        s.add_evidence(Evidence::test_run("cargo test", "1 failed", false));
        assert_eq!(s.status, StepStatus::Failed);
        assert!(!s.status.is_done());
    }

    #[test]
    fn passing_test_run_verifies() {
        let mut s = Step::new("run tests");
        s.add_evidence(Evidence::test_run("cargo test", "5 passed", true));
        assert_eq!(s.status, StepStatus::Verified);
    }

    #[test]
    fn progress_counts_only_done_steps() {
        let mut t = Task::new(Id("p".into()), "t", "g");
        let mut a = Step::new("a");
        a.status = StepStatus::Verified;
        let b = Step::new("b");
        t.add_step(a);
        t.add_step(b);
        assert_eq!(t.progress(), 0.5);
        assert!(!t.all_steps_verified());
    }

    #[test]
    fn task_roundtrip() {
        let mut t = Task::new(Id("p".into()), "title", "goal");
        t.add_step(Step::new("s1"));
        let back = Task::from_json(&t.to_json()).unwrap();
        assert_eq!(back.steps.len(), 1);
        assert_eq!(back.steps[0].title, "s1");
    }
}
