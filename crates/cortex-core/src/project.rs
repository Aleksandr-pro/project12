//! A project the system has long-term memory about.

use crate::error::{Error, Result};
use crate::id::Id;
use crate::json::Json;
use crate::time::{now, Timestamp};

#[derive(Debug, Clone)]
pub struct Project {
    pub id: Id,
    pub name: String,
    pub root_path: String,
    pub description: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl Project {
    pub fn new(name: impl Into<String>, root_path: impl Into<String>) -> Project {
        let t = now();
        Project {
            id: Id::new("proj"),
            name: name.into(),
            root_path: root_path.into(),
            description: String::new(),
            created_at: t,
            updated_at: t,
        }
    }

    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("id", Json::s(self.id.as_str())),
            ("name", Json::s(self.name.clone())),
            ("root_path", Json::s(self.root_path.clone())),
            ("description", Json::s(self.description.clone())),
            ("created_at", Json::s(self.created_at.to_rfc3339())),
            ("updated_at", Json::s(self.updated_at.to_rfc3339())),
        ])
    }

    pub fn from_json(v: &Json) -> Result<Project> {
        let id = v
            .get("id")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("project.id missing".into()))?
            .to_string();
        Ok(Project {
            id: Id(id),
            name: v
                .get("name")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            root_path: v
                .get("root_path")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            description: v
                .get("description")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            created_at: v
                .get("created_at")
                .and_then(|x| x.as_str())
                .and_then(|s| Timestamp::from_rfc3339(s).ok())
                .unwrap_or_else(now),
            updated_at: v
                .get("updated_at")
                .and_then(|x| x.as_str())
                .and_then(|s| Timestamp::from_rfc3339(s).ok())
                .unwrap_or_else(now),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let p = Project::new("cortex", "/home/user/project12");
        let back = Project::from_json(&p.to_json()).unwrap();
        assert_eq!(back.name, "cortex");
        assert_eq!(back.root_path, "/home/user/project12");
    }
}
