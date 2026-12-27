//! Append-only, hash-chained audit log.
//!
//! Each entry commits to the previous entry's hash. Rewriting or deleting
//! history invalidates every later entry, which makes the audit trail
//! tamper-evident.

use cortex_core::error::Result;
use cortex_core::json::Json;
use cortex_core::sha256::sha256_hex;
use cortex_core::time::{now, Timestamp};

pub const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Debug, Clone)]
pub struct AuditEntry {
    pub seq: u64,
    pub ts: Timestamp,
    pub action: String,
    pub actor: String,
    pub detail: String,
    pub prev_hash: String,
    pub hash: String,
}

impl AuditEntry {
    pub fn compute_hash(
        seq: u64,
        ts: &Timestamp,
        action: &str,
        actor: &str,
        detail: &str,
        prev_hash: &str,
    ) -> String {
        let mut s = String::new();
        s.push_str(&seq.to_string());
        s.push('|');
        s.push_str(&ts.to_rfc3339());
        s.push('|');
        s.push_str(action);
        s.push('|');
        s.push_str(actor);
        s.push('|');
        s.push_str(detail);
        s.push('|');
        s.push_str(prev_hash);
        sha256_hex(s.as_bytes())
    }

    pub fn new(seq: u64, action: &str, actor: &str, detail: &str, prev_hash: &str) -> AuditEntry {
        let ts = now();
        let hash = AuditEntry::compute_hash(seq, &ts, action, actor, detail, prev_hash);
        AuditEntry {
            seq,
            ts,
            action: action.to_string(),
            actor: actor.to_string(),
            detail: detail.to_string(),
            prev_hash: prev_hash.to_string(),
            hash,
        }
    }

    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("seq", Json::u(self.seq)),
            ("ts", Json::s(self.ts.to_rfc3339())),
            ("action", Json::s(self.action.clone())),
            ("actor", Json::s(self.actor.clone())),
            ("detail", Json::s(self.detail.clone())),
            ("prev_hash", Json::s(self.prev_hash.clone())),
            ("hash", Json::s(self.hash.clone())),
        ])
    }

    pub fn from_json(v: &Json) -> Result<AuditEntry> {
        Ok(AuditEntry {
            seq: v.get("seq").and_then(|x| x.as_i64()).unwrap_or(0) as u64,
            ts: v
                .get("ts")
                .and_then(|x| x.as_str())
                .and_then(|s| Timestamp::from_rfc3339(s).ok())
                .unwrap_or_else(now),
            action: v
                .get("action")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            actor: v
                .get("actor")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            detail: v
                .get("detail")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            prev_hash: v
                .get("prev_hash")
                .and_then(|x| x.as_str())
                .unwrap_or(GENESIS)
                .to_string(),
            hash: v
                .get("hash")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
        })
    }
}

#[derive(Debug, Clone, Default)]
pub struct AuditLog {
    pub entries: Vec<AuditEntry>,
}

impl AuditLog {
    pub fn new() -> AuditLog {
        AuditLog { entries: Vec::new() }
    }

    pub fn last_hash(&self) -> String {
        self.entries
            .last()
            .map(|e| e.hash.clone())
            .unwrap_or_else(|| GENESIS.to_string())
    }

    pub fn next_seq(&self) -> u64 {
        self.entries.last().map(|e| e.seq + 1).unwrap_or(1)
    }

    pub fn append(&mut self, action: &str, actor: &str, detail: &str) -> AuditEntry {
        let seq = self.next_seq();
        let prev = self.last_hash();
        let e = AuditEntry::new(seq, action, actor, detail, &prev);
        self.entries.push(e.clone());
        e
    }

    pub fn load(path: &std::path::Path) -> Result<AuditLog> {
        let mut log = AuditLog::new();
        if !path.exists() {
            return Ok(log);
        }
        let data = std::fs::read_to_string(path)?;
        for line in data.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let v = Json::parse(line)?;
            log.entries.push(AuditEntry::from_json(&v)?);
        }
        Ok(log)
    }

    pub fn save(&self, path: &std::path::Path) -> Result<()> {
        let mut out = String::new();
        for e in &self.entries {
            out.push_str(&e.to_json().to_string());
            out.push('\n');
        }
        std::fs::write(path, out)?;
        Ok(())
    }

    /// Recompute the whole chain. Returns the index of the first broken entry.
    pub fn verify(&self) -> Result<Option<usize>> {
        let mut prev = GENESIS.to_string();
        for (i, e) in self.entries.iter().enumerate() {
            if e.prev_hash != prev {
                return Ok(Some(i));
            }
            let expect = AuditEntry::compute_hash(
                e.seq, &e.ts, &e.action, &e.actor, &e.detail, &e.prev_hash,
            );
            if expect != e.hash {
                return Ok(Some(i));
            }
            prev = e.hash.clone();
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_links() {
        let mut log = AuditLog::new();
        log.append("ingest", "cortex", "added 3 units");
        log.append("plan", "cortex", "created task");
        assert_eq!(log.entries[1].prev_hash, log.entries[0].hash);
        assert_eq!(log.verify().unwrap(), None);
    }

    #[test]
    fn tampering_is_detected() {
        let mut log = AuditLog::new();
        log.append("a", "cortex", "one");
        log.append("b", "cortex", "two");
        log.entries[0].detail = "tampered".into();
        assert_eq!(log.verify().unwrap(), Some(0));
    }

    #[test]
    fn reordering_is_detected() {
        let mut log = AuditLog::new();
        log.append("a", "cortex", "one");
        log.append("b", "cortex", "two");
        log.entries.swap(0, 1);
        assert!(log.verify().unwrap().is_some());
    }

    #[test]
    fn roundtrip_through_disk() {
        let dir = std::env::temp_dir().join(format!("cortex-audit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("audit.jsonl");
        let mut log = AuditLog::new();
        log.append("a", "cortex", "one");
        log.append("b", "cortex", "two");
        log.save(&p).unwrap();
        let back = AuditLog::load(&p).unwrap();
        assert_eq!(back.entries.len(), 2);
        assert_eq!(back.verify().unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
