//! The store: files on disk, records in memory, one audit chain across all of it.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use cortex_core::error::{Error, Result};
use cortex_core::id::Id;
use cortex_core::json::Json;
use cortex_core::project::Project;
use cortex_core::task::Task;
use cortex_core::unit::KnowledgeUnit;

use crate::audit::AuditLog;
use crate::index::{Index, ScoredHit};

const UNITS_FILE: &str = "units.jsonl";
const TASKS_FILE: &str = "tasks.jsonl";
const AUDIT_FILE: &str = "audit.jsonl";
const PROJECT_FILE: &str = "project.json";
const INDEX_FILE: &str = "index.json";

#[derive(Debug, Clone)]
pub struct StoreStats {
    pub units: usize,
    pub tasks: usize,
    pub audit_entries: usize,
    /// Some(index) if the audit hash chain is broken at that entry.
    pub audit_broken_at: Option<usize>,
}

pub struct PutResult {
    pub id: Id,
    /// True when an identical record (same project + content hash) already existed.
    pub duplicate: bool,
}

pub struct Store {
    root: PathBuf,
    pub project: Project,
    units: Vec<KnowledgeUnit>,
    tasks: Vec<Task>,
    index: Index,
    audit: AuditLog,
    audit_broken_at: Option<usize>,
}

impl Store {
    /// Create a brand new store. Refuses to touch an existing one.
    pub fn create(root: &Path, name: &str, project_root: &str) -> Result<Store> {
        if root.join(PROJECT_FILE).exists() {
            return Err(Error::Config(format!(
                "a store already exists at {}",
                root.display()
            )));
        }
        std::fs::create_dir_all(root)?;
        let mut project = Project::new(name, project_root);
        project.updated_at = project.created_at;
        std::fs::write(
            root.join(PROJECT_FILE),
            project.to_json().to_pretty() + "\n",
        )?;
        for f in [UNITS_FILE, TASKS_FILE, AUDIT_FILE] {
            std::fs::write(root.join(f), "")?;
        }
        let mut store = Store {
            root: root.to_path_buf(),
            project,
            units: Vec::new(),
            tasks: Vec::new(),
            index: Index::default(),
            audit: AuditLog::new(),
            audit_broken_at: None,
        };
        store.audit(
            "store.init",
            "cortex",
            &format!("store created at {}", root.display()),
        )?;
        store.save_audit()?;
        store.save_index()?;
        Ok(store)
    }

    /// Open an existing store, rebuilding the retrieval index if needed.
    pub fn open(root: &Path) -> Result<Store> {
        let pj_path = root.join(PROJECT_FILE);
        if !pj_path.exists() {
            return Err(Error::Config(format!(
                "no cortex store at {} (run `cortex init` first)",
                root.display()
            )));
        }
        let project = Project::from_json(&Json::parse(&std::fs::read_to_string(pj_path)?)?)?;
        let units = load_units(&root.join(UNITS_FILE))?;
        let tasks = load_tasks(&root.join(TASKS_FILE))?;
        let audit = AuditLog::load(&root.join(AUDIT_FILE))?;
        let audit_broken_at = audit.verify()?;
        let index = std::fs::read_to_string(root.join(INDEX_FILE))
            .ok()
            .and_then(|s| Json::parse(&s).ok())
            .and_then(|j| Index::from_json(&j).ok())
            .filter(|i| i.is_compatible(&units))
            .unwrap_or_else(|| Index::build(&units));
        Ok(Store {
            root: root.to_path_buf(),
            project,
            units,
            tasks,
            index,
            audit,
            audit_broken_at,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn units(&self) -> &[KnowledgeUnit] {
        &self.units
    }

    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    pub fn audit_entries(&self) -> &[crate::audit::AuditEntry] {
        &self.audit.entries
    }

    pub fn audit_broken_at(&self) -> Option<usize> {
        self.audit_broken_at
    }

    pub fn stats(&self) -> StoreStats {
        StoreStats {
            units: self.units.len(),
            tasks: self.tasks.len(),
            audit_entries: self.audit.entries.len(),
            audit_broken_at: self.audit_broken_at,
        }
    }

    pub fn get_unit(&self, id: &str) -> Option<&KnowledgeUnit> {
        self.units.iter().find(|u| u.id.as_str() == id)
    }

    pub fn get_task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id.as_str() == id)
    }

    pub fn find_by_hash(&self, content_hash: &str) -> Option<&KnowledgeUnit> {
        self.units
            .iter()
            .find(|u| u.provenance.content_hash == content_hash)
    }

    /// Insert a unit. Duplicate content (same hash) is rejected, not duplicated.
    pub fn put_unit(&mut self, unit: KnowledgeUnit) -> Result<PutResult> {
        let duplicate = self
            .units
            .iter()
            .find(|u| u.provenance.content_hash == unit.provenance.content_hash)
            .map(|u| u.id.clone());
        if let Some(existing_id) = duplicate {
            self.audit(
                "unit.duplicate",
                "cortex",
                &format!(
                    "hash {} already stored as {}",
                    unit.provenance.content_hash, existing_id
                ),
            )?;
            self.save_audit()?;
            return Ok(PutResult {
                id: existing_id,
                duplicate: true,
            });
        }
        let id = unit.id.clone();
        append_line(&self.root.join(UNITS_FILE), &unit.to_json().to_string())?;
        self.index.push(&unit);
        self.units.push(unit);
        self.save_index()?;
        self.audit("unit.add", "cortex", &format!("unit {} added", id))?;
        self.save_audit()?;
        Ok(PutResult {
            id,
            duplicate: false,
        })
    }

    /// Replace a unit in place. Appends a new record to the JSONL file, so the
    /// previous version is still recoverable from disk.
    pub fn replace_unit(&mut self, unit: KnowledgeUnit) -> Result<()> {
        let id = unit.id.clone();
        match self.units.iter().position(|u| u.id == id) {
            Some(pos) => {
                self.units[pos] = unit;
            }
            None => self.units.push(unit),
        }
        append_line(&self.root.join(UNITS_FILE), &{
            let u = self
                .units
                .iter()
                .find(|u| u.id == id)
                .ok_or_else(|| Error::Invalid("unit vanished".into()))?;
            u.to_json().to_string()
        })?;
        self.index = Index::build(&self.units);
        self.save_index()?;
        self.audit("unit.update", "cortex", &format!("unit {} updated", id))?;
        self.save_audit()?;
        Ok(())
    }

    pub fn put_task(&mut self, task: Task) -> Result<()> {
        let id = task.id.clone();
        append_line(&self.root.join(TASKS_FILE), &task.to_json().to_string())?;
        match self.tasks.iter().position(|t| t.id == id) {
            Some(pos) => self.tasks[pos] = task,
            None => self.tasks.push(task),
        }
        self.audit("task.put", "cortex", &format!("task {} saved", id))?;
        self.save_audit()?;
        Ok(())
    }

    pub fn search(&self, query: &str, limit: usize) -> Vec<ScoredHit<'_>> {
        self.index.search(&self.units, query, limit)
    }

    /// Every unit whose status is still an assumption.
    pub fn unverified(&self) -> Vec<&KnowledgeUnit> {
        self.units
            .iter()
            .filter(|u| u.status.is_assumption())
            .collect()
    }

    pub fn audit(&mut self, action: &str, actor: &str, detail: &str) -> Result<()> {
        self.audit.append(action, actor, detail);
        Ok(())
    }

    pub fn save_audit(&self) -> Result<()> {
        self.audit.save(&self.root.join(AUDIT_FILE))
    }

    pub fn save_index(&self) -> Result<()> {
        std::fs::write(
            self.root.join(INDEX_FILE),
            self.index.to_json().to_string() + "\n",
        )?;
        Ok(())
    }

    pub fn save_project(&self) -> Result<()> {
        std::fs::write(
            self.root.join(PROJECT_FILE),
            self.project.to_json().to_pretty() + "\n",
        )?;
        Ok(())
    }

    /// Full integrity check: audit chain plus provenance on every record.
    pub fn verify(&self) -> Result<()> {
        if let Some(i) = self.audit.verify()? {
            return Err(Error::Verify(format!(
                "audit chain broken at entry {} — history was modified",
                i
            )));
        }
        for u in &self.units {
            if u.provenance.content_hash.is_empty() {
                return Err(Error::Verify(format!(
                    "unit {} has no provenance hash",
                    u.id
                )));
            }
        }
        Ok(())
    }

    pub fn export(&self, path: &Path) -> Result<()> {
        let mut out = String::new();
        out.push_str("# cortex store export\n");
        out.push_str(&format!("# project: {}\n", self.project.name));
        out.push_str("# units:\n");
        for u in &self.units {
            out.push_str(&u.to_json().to_string());
            out.push('\n');
        }
        out.push_str("# tasks:\n");
        for t in &self.tasks {
            out.push_str(&t.to_json().to_string());
            out.push('\n');
        }
        std::fs::write(path, out)?;
        Ok(())
    }
}

fn append_line(path: &Path, line: &str) -> Result<()> {
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(line.as_bytes())?;
    f.write_all(b"\n")?;
    Ok(())
}

/// Append-only files may contain several versions of the same record; the last
/// one wins, earlier ones remain on disk for recovery.
fn load_units(path: &Path) -> Result<Vec<KnowledgeUnit>> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, KnowledgeUnit> = HashMap::new();
    if !path.exists() {
        return Ok(Vec::new());
    }
    for line in std::fs::read_to_string(path)?.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v = Json::parse(line)?;
        let u = KnowledgeUnit::from_json(&v)?;
        if !map.contains_key(u.id.as_str()) {
            order.push(u.id.as_str().to_string());
        }
        map.insert(u.id.as_str().to_string(), u);
    }
    Ok(order.into_iter().filter_map(|id| map.remove(&id)).collect())
}

fn load_tasks(path: &Path) -> Result<Vec<Task>> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, Task> = HashMap::new();
    if !path.exists() {
        return Ok(Vec::new());
    }
    for line in std::fs::read_to_string(path)?.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let v = Json::parse(line)?;
        let t = Task::from_json(&v)?;
        if !map.contains_key(t.id.as_str()) {
            order.push(t.id.as_str().to_string());
        }
        map.insert(t.id.as_str().to_string(), t);
    }
    Ok(order.into_iter().filter_map(|id| map.remove(&id)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortex_core::confidence::Confidence;
    use cortex_core::provenance::{OriginKind, Provenance};
    use cortex_core::sha256::sha256_hex;
    use cortex_core::status::EpistemicStatus;
    use cortex_core::unit::{KnowledgeKind, KnowledgeUnit};

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cortex-store-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn unit(body: &str) -> KnowledgeUnit {
        KnowledgeUnit::new(
            Id("p".into()),
            KnowledgeKind::Fact,
            body,
            body,
            Provenance::new(OriginKind::UserInput, "user", sha256_hex(body.as_bytes()), "test"),
        )
    }

    #[test]
    fn create_and_reopen() {
        let dir = tmpdir("create");
        {
            let mut s = Store::create(&dir, "demo", "/tmp/demo").unwrap();
            s.put_unit(unit("first")).unwrap();
            s.put_unit(unit("second")).unwrap();
        }
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.units().len(), 2);
        assert_eq!(s.stats().audit_entries, 3);
        assert!(s.audit_broken_at().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_content_is_rejected() {
        let dir = tmpdir("dup");
        let mut s = Store::create(&dir, "demo", "/tmp/demo").unwrap();
        let a = s.put_unit(unit("same body")).unwrap();
        let b = s.put_unit(unit("same body")).unwrap();
        assert!(!a.duplicate);
        assert!(b.duplicate);
        assert_eq!(a.id, b.id);
        assert_eq!(s.units().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_finds_ingested_text() {
        let dir = tmpdir("search");
        let mut s = Store::create(&dir, "demo", "/tmp/demo").unwrap();
        let mut u = unit("The borrow checker guarantees memory safety in Rust.");
        u.tags = vec!["rust".into(), "memory".into()];
        s.put_unit(u).unwrap();
        let hits = s.search("borrow checker", 5);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].score > 0.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replace_appends_and_keeps_history() {
        let dir = tmpdir("replace");
        let mut s = Store::create(&dir, "demo", "/tmp/demo").unwrap();
        let mut u = unit("original");
        s.put_unit(u.clone()).unwrap();
        u.body = "updated".into();
        u.mark_verified(Confidence::High);
        s.replace_unit(u).unwrap();
        assert_eq!(s.units().len(), 1);
        assert!(s.get_unit("does-not-exist").is_none());
        let raw = std::fs::read_to_string(dir.join(UNITS_FILE)).unwrap();
        assert_eq!(raw.lines().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn audit_chain_survives_reopen() {
        let dir = tmpdir("audit");
        {
            let mut s = Store::create(&dir, "demo", "/tmp/demo").unwrap();
            s.put_unit(unit("x")).unwrap();
        }
        let s = Store::open(&dir).unwrap();
        assert!(s.verify().is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unverified_lists_assumptions() {
        let dir = tmpdir("unverified");
        let mut s = Store::create(&dir, "demo", "/tmp/demo").unwrap();
        let mut u = unit("claim");
        s.put_unit(u.clone()).unwrap();
        assert_eq!(s.unverified().len(), 1);
        u.mark_verified(Confidence::High);
        s.replace_unit(u).unwrap();
        assert!(s.unverified().is_empty());
        assert_eq!(s.units()[0].status, EpistemicStatus::Verified);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
