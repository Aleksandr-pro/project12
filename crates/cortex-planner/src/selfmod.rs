//! Self-modification that is verifiable and reversible.
//!
//! A proposal that changes cortex itself is treated like any other change:
//!
//! 1. the worktree must be clean, and the current commit is recorded;
//! 2. the change is written to disk;
//! 3. verification commands run;
//! 4. on success the change is committed; on failure the worktree is reset to
//!    the recorded commit and the failure is reported.
//!
//! There is no path where a failing self-change survives.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use cortex_core::confidence::Confidence;
use cortex_core::error::{Error, Result};
use cortex_core::id::Id;
use cortex_core::json::Json;
use cortex_core::provenance::{OriginKind, Provenance};
use cortex_core::status::EpistemicStatus;
use cortex_core::unit::{KnowledgeKind, KnowledgeUnit};
use cortex_store::store::Store;

use crate::verify::run_command;

#[derive(Debug, Clone)]
pub struct ProposedFile {
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct Proposal {
    pub id: Id,
    pub title: String,
    pub summary: String,
    pub files: Vec<ProposedFile>,
    pub verify_commands: Vec<String>,
}

impl Proposal {
    pub fn new(title: impl Into<String>, summary: impl Into<String>) -> Proposal {
        Proposal {
            id: Id::new("prop"),
            title: title.into(),
            summary: summary.into(),
            files: Vec::new(),
            verify_commands: Vec::new(),
        }
    }

    pub fn add_file(mut self, path: impl Into<String>, content: impl Into<String>) -> Self {
        self.files.push(ProposedFile {
            path: path.into(),
            content: content.into(),
        });
        self
    }

    pub fn with_verify(mut self, cmds: Vec<String>) -> Self {
        self.verify_commands = cmds;
        self
    }

    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("id", Json::s(self.id.as_str())),
            ("title", Json::s(self.title.clone())),
            ("summary", Json::s(self.summary.clone())),
            (
                "files",
                Json::arr(
                    self.files
                        .iter()
                        .map(|f| {
                            Json::obj(vec![
                                ("path", Json::s(f.path.clone())),
                                ("content", Json::s(f.content.clone())),
                            ])
                        })
                        .collect(),
                ),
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
        ])
    }

    pub fn from_json(v: &Json) -> Result<Proposal> {
        let id = v
            .get("id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("proposal.id missing".into()))?
            .to_string();
        let files = v
            .get("files")
            .and_then(|x| x.as_arr())
            .map(|a| {
                a.iter()
                    .map(|f| {
                        Ok(ProposedFile {
                            path: f
                                .get("path")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string(),
                            content: f
                                .get("content")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string(),
                        })
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .transpose()?
            .unwrap_or_default();
        Ok(Proposal {
            id: Id(id),
            title: v
                .get("title")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            summary: v
                .get("summary")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            files,
            verify_commands: v
                .get("verify_commands")
                .and_then(|x| x.as_arr())
                .map(|a| {
                    a.iter()
                        .filter_map(|c| c.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default(),
        })
    }
}

#[derive(Debug, Clone)]
pub enum ApplyOutcome {
    Applied {
        commit: String,
    },
    Reverted {
        reason: String,
        restored_to: String,
    },
}

impl ApplyOutcome {
    pub fn is_applied(&self) -> bool {
        matches!(self, ApplyOutcome::Applied { .. })
    }
}

pub struct SelfModifier<'a> {
    store: &'a mut Store,
    pub repo_root: PathBuf,
    pub default_verify: Vec<String>,
}

impl<'a> SelfModifier<'a> {
    pub fn new(store: &'a mut Store, repo_root: PathBuf) -> SelfModifier<'a> {
        SelfModifier {
            store,
            repo_root,
            default_verify: vec!["cargo test --offline --workspace".to_string()],
        }
    }

    fn git(&self, args: &[&str]) -> Result<(bool, String, String)> {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.repo_root)
            .args(args)
            .output()
            .map_err(|e| Error::External(format!("cannot run git: {}", e)))?;
        Ok((
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        ))
    }

    pub fn head(&self) -> Result<String> {
        let (ok, stdout, stderr) = self.git(&["rev-parse", "HEAD"])?;
        if !ok {
            return Err(Error::External(format!(
                "not a git repository at {}: {}",
                self.repo_root.display(),
                stderr.trim()
            )));
        }
        Ok(stdout.trim().to_string())
    }

    pub fn is_clean(&self) -> Result<bool> {
        let (ok, stdout, _) = self.git(&["status", "--porcelain"])?;
        if !ok {
            return Err(Error::External("git status failed".into()));
        }
        Ok(stdout.trim().is_empty())
    }

    fn require_clean(&self) -> Result<()> {
        if !self.is_clean()? {
            return Err(Error::Verify(
                "the worktree has uncommitted changes; commit or stash them before self-modification"
                    .into(),
            ));
        }
        Ok(())
    }

    /// Refuse paths that escape the repository.
    fn safe_path(&self, rel: &str) -> Result<PathBuf> {
        if rel.starts_with('/') || rel.contains('\\') {
            return Err(Error::Invalid(format!(
                "proposal path must be relative to the repo root: {}",
                rel
            )));
        }
        let p = Path::new(rel);
        for comp in p.components() {
            if matches!(comp, std::path::Component::ParentDir) {
                return Err(Error::Invalid(format!(
                    "proposal path may not contain '..': {}",
                    rel
                )));
            }
        }
        Ok(self.repo_root.join(p))
    }

    fn restore(&self, commit: &str) -> Result<()> {
        let (ok, _, stderr) = self.git(&["reset", "--hard", commit])?;
        if !ok {
            return Err(Error::External(format!(
                "git reset --hard {} failed: {}",
                commit,
                stderr.trim()
            )));
        }
        let _ = self.git(&["clean", "-fd"]);
        Ok(())
    }

    /// Apply a proposal: write, verify, commit — or reset and report failure.
    pub fn apply(&mut self, proposal: &Proposal) -> Result<ApplyOutcome> {
        let head = self.head()?;
        self.require_clean()?;

        for f in &proposal.files {
            let target = self.safe_path(&f.path)?;
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&target, f.content.as_bytes())?;
        }

        let commands = if proposal.verify_commands.is_empty() {
            self.default_verify.clone()
        } else {
            proposal.verify_commands.clone()
        };
        let mut outputs = Vec::new();
        let mut ok = true;
        for cmd in &commands {
            let r = run_command(cmd, &self.repo_root, Duration::from_secs(1800))?;
            if !r.success() {
                ok = false;
            }
            outputs.push(r.summary());
        }

        let outcome = if ok {
            let (add_ok, _, add_err) = self.git(&["add", "-A"])?;
            if !add_ok {
                self.restore(&head)?;
                ApplyOutcome::Reverted {
                    reason: format!("git add failed: {}", add_err.trim()),
                    restored_to: head,
                }
            } else {
                let msg = format!("cortex: {}", proposal.title);
                let (commit_ok, _, commit_err) = self.git(&["commit", "-m", &msg])?;
                if !commit_ok {
                    self.restore(&head)?;
                    ApplyOutcome::Reverted {
                        reason: format!("git commit failed: {}", commit_err.trim()),
                        restored_to: head,
                    }
                } else {
                    let new_head = self.head()?;
                    ApplyOutcome::Applied {
                        commit: new_head.clone(),
                    }
                }
            }
        } else {
            self.restore(&head)?;
            ApplyOutcome::Reverted {
                reason: outputs.join("\n"),
                restored_to: head.clone(),
            }
        };

        self.record(proposal, &outcome, &outputs)?;
        Ok(outcome)
    }

    /// Undo a commit by resetting to an earlier one.
    pub fn rollback(&mut self, commit: &str) -> Result<()> {
        self.restore(commit)?;
        self.store.audit(
            "self.rollback",
            "cortex",
            &format!("worktree reset to {}", commit),
        )?;
        self.store.save_audit()?;
        Ok(())
    }

    pub fn history(&self, n: usize) -> Result<Vec<String>> {
        let (ok, stdout, stderr) = self.git(&["log", &format!("--oneline", ), "-n", &n.to_string()])?;
        if !ok {
            return Err(Error::External(format!("git log failed: {}", stderr.trim())));
        }
        Ok(stdout.lines().map(|s| s.to_string()).collect())
    }

    fn record(
        &mut self,
        proposal: &Proposal,
        outcome: &ApplyOutcome,
        outputs: &[String],
    ) -> Result<()> {
        let (status, confidence) = if outcome.is_applied() {
            (EpistemicStatus::Verified, Confidence::Certain)
        } else {
            (EpistemicStatus::Hypothesis, Confidence::Low)
        };
        let prov = Provenance::new(
            OriginKind::Tool,
            format!("selfmod:{}", proposal.id),
            cortex_core::sha256::sha256_hex(proposal.to_json().to_string().as_bytes()),
            "cortex-planner 0.1.0",
        );
        let mut unit = KnowledgeUnit::new(
            self.store.project.id.clone(),
            KnowledgeKind::Decision,
            format!("self-change: {}", proposal.title),
            format!(
                "{}\n\nproposal:\n{}\n\noutcome: {}\n\nverification:\n{}",
                proposal.summary,
                proposal.to_json().to_pretty(),
                match outcome {
                    ApplyOutcome::Applied { commit } => format!("applied at {}", commit),
                    ApplyOutcome::Reverted {
                        reason,
                        restored_to,
                    } => format!("reverted to {}: {}", restored_to, reason),
                },
                outputs.join("\n")
            ),
            prov,
        );
        unit.status = status;
        unit.confidence = confidence;
        let _ = self.store.put_unit(unit)?;
        self.store.audit(
            if outcome.is_applied() {
                "self.apply"
            } else {
                "self.revert"
            },
            "cortex",
            &format!("proposal {}: {}", proposal.id, proposal.title),
        )?;
        self.store.save_audit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_repo(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cortex-self-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let st = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .unwrap();
            assert!(st.status.success(), "git {:?} failed", args);
        };
        run(&["init", "-q"]);
        run(&["config", "user.email", "cortex@test"]);
        run(&["config", "user.name", "cortex"]);
        std::fs::write(dir.join("file.txt"), "one\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-qm", "initial"]);
        dir
    }

    fn store(tag: &str) -> (Store, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "cortex-self-store-{}-{}",
            tag,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Store::create(&dir, "demo", "/tmp/demo").unwrap();
        (s, dir)
    }

    #[test]
    fn rejects_escaping_paths() {
        let repo = init_repo("escape");
        let (mut s, sdir) = store("escape");
        let mut sm = SelfModifier::new(&mut s, repo.clone());
        let p = Proposal::new("bad", "x").add_file("../outside.txt", "nope");
        assert!(sm.apply(&p).is_err());
        let p = Proposal::new("bad", "x").add_file("/etc/evil", "nope");
        assert!(sm.apply(&p).is_err());
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&sdir);
    }

    #[test]
    fn refuses_dirty_worktree() {
        let repo = init_repo("dirty");
        std::fs::write(repo.join("file.txt"), "changed\n").unwrap();
        let (mut s, sdir) = store("dirty");
        let mut sm = SelfModifier::new(&mut s, repo.clone());
        let p = Proposal::new("t", "x").add_file("a.txt", "a");
        let err = sm.apply(&p).unwrap_err();
        assert!(err.to_string().contains("uncommitted changes"));
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&sdir);
    }

    #[test]
    fn applied_change_is_committed() {
        let repo = init_repo("apply");
        let (mut s, sdir) = store("apply");
        let mut sm = SelfModifier::new(&mut s, repo.clone());
        let p = Proposal::new("add file", "add a file")
            .add_file("added.txt", "hello")
            .with_verify(vec!["test -f added.txt".to_string()]);
        let out = sm.apply(&p).unwrap();
        assert!(out.is_applied());
        assert!(repo.join("added.txt").exists());
        assert!(sm.is_clean().unwrap());
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&sdir);
    }

    #[test]
    fn failing_verification_is_rolled_back() {
        let repo = init_repo("rollback");
        let before = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["rev-parse", "HEAD"])
            .output()
            .unwrap();
        let before = String::from_utf8_lossy(&before.stdout).trim().to_string();
        let (mut s, sdir) = store("rollback");
        let mut sm = SelfModifier::new(&mut s, repo.clone());
        let p = Proposal::new("broken", "this must not survive")
            .add_file("broken.txt", "will be reverted")
            .with_verify(vec!["exit 1".to_string()]);
        let out = sm.apply(&p).unwrap();
        assert!(!out.is_applied());
        assert!(!repo.join("broken.txt").exists());
        assert_eq!(sm.head().unwrap(), before);
        assert!(sm.is_clean().unwrap());
        let _ = std::fs::remove_dir_all(&repo);
        let _ = std::fs::remove_dir_all(&sdir);
    }

    #[test]
    fn proposal_json_roundtrip() {
        let p = Proposal::new("t", "s")
            .add_file("a.txt", "content")
            .with_verify(vec!["cargo test".to_string()]);
        let back = Proposal::from_json(&p.to_json()).unwrap();
        assert_eq!(back.title, "t");
        assert_eq!(back.files.len(), 1);
        assert_eq!(back.files[0].path, "a.txt");
        assert_eq!(back.verify_commands, vec!["cargo test".to_string()]);
    }
}
