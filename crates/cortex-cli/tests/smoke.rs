//! End-to-end smoke test of the whole circuit with the fixture runtime:
//! ingest -> search -> plan -> propose -> verify -> audit.
//!
//! This is the test that proves the system's central promise: a step cannot be
//! called done unless a command actually succeeded.

use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use cortex_core::status::EpistemicStatus;
use cortex_core::task::{StepStatus, TaskStatus};
use cortex_ingest::Ingester;
use cortex_model::fixture::FixtureRuntime;
use cortex_model::runtime::{CompletionRequest, Runtime};
use cortex_planner::{Planner, Proposal, SelfModifier, StepExecutor};
use cortex_store::store::Store;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn tmpdir(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let d = std::env::temp_dir().join(format!(
        "cortex-smoke-{}-{}-{}",
        tag,
        std::process::id(),
        n
    ));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

const PLAN_JSON: &str = r#"{
  "title": "Add search command",
  "goal": "Add a search command to the CLI",
  "steps": [
    {"title": "Write the search function", "detail": "BM25 over stored units",
     "acceptance": ["search returns ranked units"], "verify_commands": ["true"]},
    {"title": "Wire it into the CLI", "detail": "Expose cortex search",
     "acceptance": ["CLI prints results"], "verify_commands": ["false"]}
  ]
}"#;

fn fixture() -> FixtureRuntime {
    FixtureRuntime::new("fixture", "no model configured")
        .add_rule("Decompose the goal", PLAN_JSON)
        .with_context_window(4096)
}

#[test]
fn memory_roundtrip_search_and_audit() {
    let dir = tmpdir("memory");
    let mut store = Store::create(&dir, "demo", "/tmp/demo").unwrap();

    let mut ing = Ingester::new(&mut store);
    let r = ing
        .ingest_text(
            "Ownership",
            "Rust ownership: one owner per value. Borrowing is shared or mutable, never both.",
        )
        .unwrap();
    assert_eq!(r.units_added, 1);
    let r2 = ing
        .ingest_text(
            "Ownership",
            "Rust ownership: one owner per value. Borrowing is shared or mutable, never both.",
        )
        .unwrap();
    assert_eq!(r2.duplicates, 1, "identical content must be deduplicated");
    assert_eq!(store.units().len(), 1);

    let hits = store.search("borrowing ownership", 5);
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].unit.status, EpistemicStatus::Hypothesis);

    store.verify().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn plan_then_verify_and_status_is_honest() {
    let dir = tmpdir("plan");
    let mut store = Store::create(&dir, "demo", "/tmp/demo").unwrap();
    let rt = fixture();

    let mut planner = Planner::new(&rt, &mut store);
    let result = planner.plan("Add a search command to the CLI").unwrap();
    assert_eq!(result.task.steps.len(), 2);
    let task_id = result.task.id.as_str().to_string();
    assert_eq!(
        result.task.steps[0].status,
        StepStatus::Pending,
        "a model may not declare a step done"
    );

    let step1 = result.task.steps[0].id.as_str().to_string();
    let step2 = result.task.steps[1].id.as_str().to_string();

    let mut exec = StepExecutor::new(&rt, &mut store, dir.clone());
    let o1 = exec.run_step(&task_id, &step1).unwrap();
    assert_eq!(o1.status, StepStatus::Verified, "verify_commands was `true`");
    let o2 = exec.run_step(&task_id, &step2).unwrap();
    assert_eq!(o2.status, StepStatus::Failed, "verify_commands was `false`");

    let task = store.get_task(&task_id).unwrap();
    assert_eq!(task.steps[0].status, StepStatus::Verified);
    assert_eq!(task.steps[1].status, StepStatus::Failed);
    assert_eq!(task.status, TaskStatus::Blocked);
    assert!(task.steps[0]
        .evidence
        .iter()
        .any(|e| e.passed == Some(true)));
    assert!(task.steps[1]
        .evidence
        .iter()
        .any(|e| e.passed == Some(false)));

    store.verify().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ask_is_labelled_as_an_assumption() {
    let dir = tmpdir("ask");
    let mut store = Store::create(&dir, "demo", "/tmp/demo").unwrap();
    let mut ing = Ingester::new(&mut store);
    ing.ingest_text("Ownership", "A value has exactly one owner at a time.")
        .unwrap();
    drop(ing);
    let rt = fixture();
    let mut planner = Planner::new(&rt, &mut store);
    let answer = planner.ask("what is the ownership rule?").unwrap();
    // Context was found, so it is inferred — but it is still not verified.
    assert_eq!(answer.status, EpistemicStatus::Inferred);
    assert!(!answer.status.is_verified());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fixture_runtime_replays_without_a_model() {
    let rt = fixture();
    let out = rt
        .complete(&CompletionRequest::new("please Decompose the goal now"))
        .unwrap();
    assert!(out.text.contains("Add search command"));
    let out = rt
        .complete(&CompletionRequest::new("something else entirely"))
        .unwrap();
    assert_eq!(out.text, "no model configured");
}

#[test]
fn self_modification_commits_on_success_and_rolls_back_on_failure() {
    let repo = tmpdir("selfrepo");
    let run = |args: &[&str]| {
        let st = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(st.status.success(), "git {:?} failed", args);
    };
    run(&["init", "-q"]);
    run(&["config", "user.email", "cortex@test"]);
    run(&["config", "user.name", "cortex"]);
    std::fs::write(repo.join("base.txt"), "base\n").unwrap();
    run(&["add", "-A"]);
    run(&["commit", "-qm", "initial"]);
    let _before = String::from_utf8(
        Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap()
    .trim()
    .to_string();

    let store_dir = tmpdir("selfstore");
    let mut store = Store::create(&store_dir, "demo", "/tmp/demo").unwrap();

    let mut sm = SelfModifier::new(&mut store, repo.clone());
    let good = Proposal::new("add a file", "adds a file")
        .add_file("added.txt", "hello")
        .with_verify(vec!["test -f added.txt".to_string()]);
    assert!(sm.apply(&good).unwrap().is_applied());
    assert!(repo.join("added.txt").exists());
    let after_good = sm.head().unwrap();

    let bad = Proposal::new("broken", "must not survive")
        .add_file("broken.txt", "nope")
        .with_verify(vec!["exit 1".to_string()]);
    let out = sm.apply(&bad).unwrap();
    assert!(!out.is_applied());
    assert!(!repo.join("broken.txt").exists());
    assert_eq!(
        sm.head().unwrap(),
        after_good,
        "failed self-change must roll back to the commit it started from"
    );
    assert!(sm.is_clean().unwrap());

    let _ = std::fs::remove_dir_all(&repo);
    let _ = std::fs::remove_dir_all(&store_dir);
}
