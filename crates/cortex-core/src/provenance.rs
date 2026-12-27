//! Where knowledge came from.
//!
//! Every unit in the system must be traceable to an origin: a URL, a git
//! commit, a file, the user, a tool run, or the model itself.

use crate::confidence::Confidence;
use crate::error::{Error, Result};
use crate::json::Json;
use crate::time::{now, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OriginKind {
    Url,
    GitRepo,
    GitCommit,
    FilePath,
    UserInput,
    Model,
    Tool,
    SelfMade,
}

impl OriginKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            OriginKind::Url => "url",
            OriginKind::GitRepo => "git_repo",
            OriginKind::GitCommit => "git_commit",
            OriginKind::FilePath => "file_path",
            OriginKind::UserInput => "user_input",
            OriginKind::Model => "model",
            OriginKind::Tool => "tool",
            OriginKind::SelfMade => "self_made",
        }
    }

    pub fn from_str(s: &str) -> Option<OriginKind> {
        match s {
            "url" => Some(OriginKind::Url),
            "git_repo" => Some(OriginKind::GitRepo),
            "git_commit" => Some(OriginKind::GitCommit),
            "file_path" => Some(OriginKind::FilePath),
            "user_input" => Some(OriginKind::UserInput),
            "model" => Some(OriginKind::Model),
            "tool" => Some(OriginKind::Tool),
            "self_made" => Some(OriginKind::SelfMade),
            _ => None,
        }
    }

    /// External material that was fetched from somewhere else.
    pub fn is_external(&self) -> bool {
        matches!(
            self,
            OriginKind::Url | OriginKind::GitRepo | OriginKind::GitCommit
        )
    }

    /// Conservative default confidence for a fresh statement from this origin.
    pub fn default_confidence(&self) -> Confidence {
        match self {
            OriginKind::Tool => Confidence::Certain,
            OriginKind::GitCommit => Confidence::High,
            OriginKind::GitRepo => Confidence::High,
            OriginKind::FilePath => Confidence::High,
            OriginKind::UserInput => Confidence::High,
            OriginKind::Url => Confidence::Medium,
            OriginKind::SelfMade => Confidence::Medium,
            OriginKind::Model => Confidence::Low,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Provenance {
    pub origin: OriginKind,
    /// Where exactly: full URL, `repo_url@commit`, absolute path, or `"user"`.
    pub locator: String,
    /// Hash of the exact bytes this knowledge was derived from.
    pub content_hash: String,
    pub fetched_at: Timestamp,
    /// Which tool and version produced it, e.g. `curl 8.5.0` or `cortex-ingest 0.1.0`.
    pub tool: String,
}

impl Provenance {
    pub fn new(
        origin: OriginKind,
        locator: impl Into<String>,
        content_hash: impl Into<String>,
        tool: impl Into<String>,
    ) -> Provenance {
        Provenance {
            origin,
            locator: locator.into(),
            content_hash: content_hash.into(),
            fetched_at: now(),
            tool: tool.into(),
        }
    }

    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("origin", Json::s(self.origin.as_str())),
            ("locator", Json::s(self.locator.clone())),
            ("content_hash", Json::s(self.content_hash.clone())),
            ("fetched_at", Json::s(self.fetched_at.to_rfc3339())),
            ("tool", Json::s(self.tool.clone())),
        ])
    }

    pub fn from_json(v: &Json) -> Result<Provenance> {
        let origin_s = v
            .get("origin")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("provenance.origin missing".into()))?;
        let origin = OriginKind::from_str(origin_s)
            .ok_or_else(|| Error::Json(format!("unknown origin: {}", origin_s)))?;
        let locator = v
            .get("locator")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let content_hash = v
            .get("content_hash")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let fetched_at = v
            .get("fetched_at")
            .and_then(|x| x.as_str())
            .and_then(|s| Timestamp::from_rfc3339(s).ok())
            .unwrap_or_else(now);
        let tool = v
            .get("tool")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        Ok(Provenance {
            origin,
            locator,
            content_hash,
            fetched_at,
            tool,
        })
    }

    /// Human-readable one-liner used in reports and citations.
    pub fn cite(&self) -> String {
        format!(
            "[{}: {} | hash {} | {} | {}]",
            self.origin.as_str(),
            self.locator,
            &self.content_hash[..self.content_hash.len().min(12)],
            self.fetched_at.to_rfc3339(),
            self.tool
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let p = Provenance::new(OriginKind::Url, "https://example.com", "abc123", "curl 8.5");
        let j = p.to_json();
        let back = Provenance::from_json(&j).unwrap();
        assert_eq!(back.origin, OriginKind::Url);
        assert_eq!(back.locator, "https://example.com");
        assert_eq!(back.content_hash, "abc123");
        assert_eq!(back.tool, "curl 8.5");
    }

    #[test]
    fn citation_contains_origin() {
        let p = Provenance::new(OriginKind::UserInput, "user", "h", "cortex 0.1");
        assert!(p.cite().contains("user_input"));
    }
}
