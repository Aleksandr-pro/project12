//! Validating model output before it is allowed to become a plan.
//!
//! A model's JSON is a *proposal*. It is only turned into a task after it
//! satisfies the structural rules below, and the rules are deliberately strict
//! about acceptance criteria: a step without a way to check it is a liability.

use cortex_core::error::{Error, Result};
use cortex_core::id::Id;
use cortex_core::json::Json;
use cortex_core::task::{Step, Task, TaskStatus};

pub const MAX_STEPS: usize = 32;

#[derive(Debug, Clone, Default)]
pub struct ValidationReport {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl ValidationReport {
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.errors.is_empty() && self.warnings.is_empty()
    }
}

/// Build a task from the JSON a model produced.
pub fn task_from_json(v: &Json, project_id: Id) -> std::result::Result<Task, String> {
    let title = v
        .get("title")
        .and_then(|x| x.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "missing or empty \"title\"".to_string())?;
    let goal = v
        .get("goal")
        .and_then(|x| x.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "missing or empty \"goal\"".to_string())?;
    let steps_json = v
        .get("steps")
        .and_then(|x| x.as_arr())
        .ok_or_else(|| "missing \"steps\" array".to_string())?;
    if steps_json.is_empty() {
        return Err("\"steps\" must not be empty".to_string());
    }
    if steps_json.len() > MAX_STEPS {
        return Err(format!(
            "too many steps: {} (max {}) — split the work into sub-tasks",
            steps_json.len(),
            MAX_STEPS
        ));
    }
    let mut task = Task::new(project_id, title.trim(), goal.trim());
    task.status = TaskStatus::Planned;
    for (i, s) in steps_json.iter().enumerate() {
        let st = step_from_json(s, i)?;
        task.add_step(st);
    }
    Ok(task)
}

fn step_from_json(v: &Json, order: usize) -> std::result::Result<Step, String> {
    let title = v
        .get("title")
        .and_then(|x| x.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("step {}: missing or empty \"title\"", order + 1))?;
    let mut step = Step::new(title.trim());
    step.detail = v
        .get("detail")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    step.acceptance = str_array(v, "acceptance");
    step.verify_commands = str_array(v, "verify_commands");
    if let Some(parent) = v.get("parent").and_then(|x| x.as_str()) {
        step.parent = Some(Id(parent.to_string()));
    }
    if let Some(status) = v.get("status").and_then(|x| x.as_str()) {
        // Model-declared status is never trusted: everything starts pending.
        if status != "pending" {
            return Err(format!(
                "step {}: models may not declare a status (got \"{}\")",
                order + 1,
                status
            ));
        }
    }
    step.order = order as u32;
    Ok(step)
}

fn str_array(v: &Json, key: &str) -> Vec<String> {
    v.get(key)
        .and_then(|x| x.as_arr())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default()
}

/// Structural review of a task that is about to be stored.
pub fn validate_task(task: &Task) -> ValidationReport {
    let mut report = ValidationReport::default();
    if task.title.trim().is_empty() {
        report.errors.push("task title is empty".into());
    }
    if task.goal.trim().is_empty() {
        report.errors.push("task goal is empty".into());
    }
    if task.steps.is_empty() {
        report.errors.push("task has no steps".into());
    }
    if task.steps.len() > MAX_STEPS {
        report
            .errors
            .push(format!("task has {} steps (max {})", task.steps.len(), MAX_STEPS));
    }
    for (i, s) in task.steps.iter().enumerate() {
        if s.title.trim().is_empty() {
            report.errors.push(format!("step {} has no title", i + 1));
        }
        if s.acceptance.is_empty() {
            report
                .warnings
                .push(format!("step {} has no acceptance criteria", i + 1));
        }
        if s.verify_commands.is_empty() {
            report.warnings.push(format!(
                "step {} has no verify_commands: it can never be marked verified automatically",
                i + 1
            ));
        }
    }
    report
}

/// Convert a report into an error if it is not acceptable.
pub fn ensure_valid(report: &ValidationReport) -> Result<()> {
    if !report.is_ok() {
        return Err(Error::Invalid(format!(
            "plan rejected: {}",
            report.errors.join("; ")
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortex_core::json::Json;

    #[test]
    fn accepts_a_well_formed_plan() {
        let v = Json::parse(
            r#"{"title":"Ship core","goal":"Have a working core","steps":[
            {"title":"Write types","detail":"","acceptance":["compiles"],"verify_commands":["cargo build"]}]}"#,
        )
        .unwrap();
        let t = task_from_json(&v, Id("p".into())).unwrap();
        let report = validate_task(&t);
        assert!(report.is_ok(), "errors: {:?}", report.errors);
        assert_eq!(t.steps.len(), 1);
        assert_eq!(t.steps[0].status, cortex_core::task::StepStatus::Pending);
        assert_eq!(t.status, TaskStatus::Planned);
    }

    #[test]
    fn rejects_missing_goal() {
        let v = Json::parse(r#"{"title":"T","steps":[{"title":"s"}]}"#).unwrap();
        assert!(task_from_json(&v, Id("p".into())).is_err());
    }

    #[test]
    fn rejects_model_declared_status() {
        let v = Json::parse(
            r#"{"title":"T","goal":"g","steps":[{"title":"s","status":"verified"}]}"#,
        )
        .unwrap();
        let err = task_from_json(&v, Id("p".into())).unwrap_err();
        assert!(err.contains("may not declare a status"));
    }

    #[test]
    fn rejects_too_many_steps() {
        let steps: Vec<String> = (0..40)
            .map(|i| format!("{{\"title\":\"s{}\"}}", i))
            .collect();
        let v = Json::parse(&format!(
            "{{\"title\":\"T\",\"goal\":\"g\",\"steps\":[{}]}}",
            steps.join(",")
        ))
        .unwrap();
        assert!(task_from_json(&v, Id("p".into())).is_err());
    }

    #[test]
    fn warns_about_unverifiable_steps() {
        let v = Json::parse(r#"{"title":"T","goal":"g","steps":[{"title":"s"}]}"#).unwrap();
        let t = task_from_json(&v, Id("p".into())).unwrap();
        let report = validate_task(&t);
        assert!(report.is_ok());
        assert!(!report.warnings.is_empty());
    }
}
