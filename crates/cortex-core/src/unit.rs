//! Knowledge units: the atoms of long-term memory.

use crate::confidence::Confidence;
use crate::error::{Error, Result};
use crate::id::Id;
use crate::json::Json;
use crate::provenance::Provenance;
use crate::status::EpistemicStatus;
use crate::time::{now, Timestamp};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KnowledgeKind {
    Fact,
    Pattern,
    Decision,
    Constraint,
    ApiDoc,
    CodeExample,
    TaskContext,
    TestResult,
    Lesson,
}

impl KnowledgeKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            KnowledgeKind::Fact => "fact",
            KnowledgeKind::Pattern => "pattern",
            KnowledgeKind::Decision => "decision",
            KnowledgeKind::Constraint => "constraint",
            KnowledgeKind::ApiDoc => "api_doc",
            KnowledgeKind::CodeExample => "code_example",
            KnowledgeKind::TaskContext => "task_context",
            KnowledgeKind::TestResult => "test_result",
            KnowledgeKind::Lesson => "lesson",
        }
    }

    pub fn from_str(s: &str) -> Option<KnowledgeKind> {
        match s {
            "fact" => Some(KnowledgeKind::Fact),
            "pattern" => Some(KnowledgeKind::Pattern),
            "decision" => Some(KnowledgeKind::Decision),
            "constraint" => Some(KnowledgeKind::Constraint),
            "api_doc" => Some(KnowledgeKind::ApiDoc),
            "code_example" => Some(KnowledgeKind::CodeExample),
            "task_context" => Some(KnowledgeKind::TaskContext),
            "test_result" => Some(KnowledgeKind::TestResult),
            "lesson" => Some(KnowledgeKind::Lesson),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct KnowledgeUnit {
    pub id: Id,
    pub project_id: Id,
    pub kind: KnowledgeKind,
    pub title: String,
    pub body: String,
    pub tags: Vec<String>,
    pub provenance: Provenance,
    pub confidence: Confidence,
    pub status: EpistemicStatus,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    /// If this unit was derived from another one, that unit's id.
    pub source: Option<Id>,
}

impl KnowledgeUnit {
    pub fn new(
        project_id: Id,
        kind: KnowledgeKind,
        title: impl Into<String>,
        body: impl Into<String>,
        provenance: Provenance,
    ) -> KnowledgeUnit {
        let t = now();
        KnowledgeUnit {
            id: Id::new("unit"),
            project_id,
            kind,
            title: title.into(),
            body: body.into(),
            tags: Vec::new(),
            confidence: provenance.origin.default_confidence(),
            status: if provenance.origin == crate::provenance::OriginKind::Tool {
                EpistemicStatus::Verified
            } else {
                EpistemicStatus::Hypothesis
            },
            provenance,
            created_at: t,
            updated_at: t,
            source: None,
        }
    }

    /// A unit is only "established" when a tool verified it.
    pub fn mark_verified(&mut self, confidence: Confidence) {
        self.status = EpistemicStatus::Verified;
        self.confidence = confidence;
        self.updated_at = now();
    }

    pub fn mark_refuted(&mut self) {
        self.status = EpistemicStatus::Unknown;
        self.confidence = Confidence::Speculative;
        self.updated_at = now();
    }

    pub fn touch(&mut self) {
        self.updated_at = now();
    }

    /// Short text used when the unit is injected into a prompt.
    pub fn excerpt(&self, max_chars: usize) -> String {
        let mut s = String::new();
        s.push_str(&format!("title: {}\n", self.title));
        s.push_str(&format!("kind: {}\n", self.kind.as_str()));
        s.push_str(&format!(
            "status: {} (confidence: {})\n",
            self.status.label(),
            self.confidence.label()
        ));
        s.push_str(&format!("source: {}\n", self.provenance.cite()));
        s.push_str("body:\n");
        let body: String = self.body.chars().take(max_chars).collect();
        s.push_str(&body);
        if self.body.chars().count() > max_chars {
            s.push_str("…");
        }
        s
    }

    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("id", Json::s(self.id.as_str())),
            ("project_id", Json::s(self.project_id.as_str())),
            ("kind", Json::s(self.kind.as_str())),
            ("title", Json::s(self.title.clone())),
            ("body", Json::s(self.body.clone())),
            (
                "tags",
                Json::arr(self.tags.iter().map(|t| Json::s(t.clone())).collect()),
            ),
            ("provenance", self.provenance.to_json()),
            ("confidence", self.confidence.to_json()),
            ("status", self.status.to_json()),
            ("created_at", Json::s(self.created_at.to_rfc3339())),
            ("updated_at", Json::s(self.updated_at.to_rfc3339())),
            (
                "source",
                match &self.source {
                    Some(id) => Json::s(id.as_str()),
                    None => Json::Null,
                },
            ),
        ])
    }

    pub fn from_json(v: &Json) -> Result<KnowledgeUnit> {
        let id = v
            .get("id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("unit.id missing".into()))?
            .to_string();
        let project_id = v
            .get("project_id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("unit.project_id missing".into()))?
            .to_string();
        let kind_s = v
            .get("kind")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("unit.kind missing".into()))?;
        let kind = KnowledgeKind::from_str(kind_s)
            .ok_or_else(|| Error::Json(format!("unknown kind: {}", kind_s)))?;
        let title = v
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let body = v
            .get("body")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let tags = v
            .get("tags")
            .and_then(|x| x.as_arr())
            .map(|a| {
                a.iter()
                    .filter_map(|t| t.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let provenance = v
            .get("provenance")
            .ok_or_else(|| Error::Json("unit.provenance missing".into()))
            .and_then(Provenance::from_json)?;
        let confidence = v
            .get("confidence")
            .map(Confidence::from_json)
            .transpose()?
            .unwrap_or_else(|| provenance.origin.default_confidence());
        let status = v
            .get("status")
            .map(EpistemicStatus::from_json)
            .transpose()?
            .unwrap_or(EpistemicStatus::Unknown);
        let created_at = v
            .get("created_at")
            .and_then(|x| x.as_str())
            .and_then(|s| Timestamp::from_rfc3339(s).ok())
            .unwrap_or_else(now);
        let updated_at = v
            .get("updated_at")
            .and_then(|x| x.as_str())
            .and_then(|s| Timestamp::from_rfc3339(s).ok())
            .unwrap_or(created_at);
        let source = v
            .get("source")
            .and_then(|x| x.as_str())
            .map(|s| Id(s.to_string()));
        Ok(KnowledgeUnit {
            id: Id(id),
            project_id: Id(project_id),
            kind,
            title,
            body,
            tags,
            provenance,
            confidence,
            status,
            created_at,
            updated_at,
            source,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provenance::OriginKind;
    use crate::sha256::sha256_hex;

    fn unit_with(origin: OriginKind) -> KnowledgeUnit {
        KnowledgeUnit::new(
            Id("proj-1".into()),
            KnowledgeKind::Fact,
            "Rust edition",
            "The workspace uses edition 2021.",
            Provenance::new(origin, "user", sha256_hex(b"edition"), "cortex 0.1.0"),
        )
    }

    fn unit() -> KnowledgeUnit {
        unit_with(OriginKind::UserInput)
    }

    #[test]
    fn roundtrip() {
        let u = unit();
        let back = KnowledgeUnit::from_json(&u.to_json()).unwrap();
        assert_eq!(back.id, u.id);
        assert_eq!(back.kind, KnowledgeKind::Fact);
        assert_eq!(back.status, EpistemicStatus::Hypothesis);
    }

    #[test]
    fn user_input_is_not_verified_by_default() {
        let u = unit();
        assert!(u.status.is_assumption());
        assert!(!u.status.is_verified());
    }

    #[test]
    fn tool_origin_is_verified_by_default() {
        let v = unit_with(OriginKind::Tool);
        assert_eq!(v.status, EpistemicStatus::Verified);
        assert_eq!(v.confidence, Confidence::Certain);
    }

    #[test]
    fn changing_origin_after_construction_does_not_retroactively_verify() {
        let mut u = unit();
        u.provenance.origin = OriginKind::Tool;
        // Status is a stored fact, not a derived one: it only changes through
        // explicit, audited transitions.
        assert_eq!(u.status, EpistemicStatus::Hypothesis);
    }

    #[test]
    fn excerpt_is_bounded() {
        let mut u = unit();
        u.body = "x".repeat(5000);
        let e = u.excerpt(100);
        assert!(e.contains('…'));
        assert!(e.len() < 1000);
    }
}
