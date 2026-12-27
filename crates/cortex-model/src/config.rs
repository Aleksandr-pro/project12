//! Model configuration.
//!
//! `cortex.json` (or any path you point at) fully describes which model to use.
//! Swapping the model is a configuration change, not a code change — that is a
//! hard requirement of the system.

use std::path::Path;

use cortex_core::error::{Error, Result};
use cortex_core::json::Json;

use crate::fixture::FixtureRuntime;
use crate::local::{BackendKind, LocalRuntime};
use crate::runtime::Runtime;

#[derive(Debug, Clone)]
pub struct FixtureConfig {
    pub default: String,
    pub rules: Vec<(String, String)>,
}

impl Default for FixtureConfig {
    fn default() -> Self {
        FixtureConfig {
            default: "I am a fixture runtime: no model is configured.".to_string(),
            rules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ModelConfig {
    /// "llama-cpp" | "ollama" | "fixture"
    pub backend: String,
    pub base_url: String,
    pub model: String,
    pub context_window: usize,
    pub max_tokens: usize,
    pub temperature: f64,
    /// Optional path to the local model file, so the system can enforce the
    /// "no more than 2 GB on disk" budget.
    pub model_path: Option<String>,
    pub fixture: FixtureConfig,
}

impl Default for ModelConfig {
    fn default() -> Self {
        ModelConfig {
            backend: "llama-cpp".to_string(),
            base_url: "http://127.0.0.1:8080".to_string(),
            model: "local".to_string(),
            context_window: 8192,
            max_tokens: 1024,
            temperature: 0.2,
            model_path: None,
            fixture: FixtureConfig::default(),
        }
    }
}

impl ModelConfig {
    pub fn load(path: &Path) -> Result<ModelConfig> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| Error::Config(format!("cannot read {}: {}", path.display(), e)))?;
        ModelConfig::from_json(&Json::parse(&text)?)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, self.to_json().to_pretty() + "\n")?;
        Ok(())
    }

    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("backend", Json::s(self.backend.clone())),
            ("base_url", Json::s(self.base_url.clone())),
            ("model", Json::s(self.model.clone())),
            ("context_window", Json::u(self.context_window as u64)),
            ("max_tokens", Json::u(self.max_tokens as u64)),
            ("temperature", Json::f(self.temperature)),
            (
                "model_path",
                match &self.model_path {
                    Some(p) => Json::s(p.clone()),
                    None => Json::Null,
                },
            ),
            (
                "fixture",
                Json::obj(vec![
                    ("default", Json::s(self.fixture.default.clone())),
                    (
                        "rules",
                        Json::arr(
                            self.fixture
                                .rules
                                .iter()
                                .map(|(n, r)| Json::arr(vec![Json::s(n.clone()), Json::s(r.clone())]))
                                .collect(),
                        ),
                    ),
                ]),
            ),
        ])
    }

    pub fn from_json(v: &Json) -> Result<ModelConfig> {
        let backend = v
            .get("backend")
            .and_then(|x| x.as_str())
            .unwrap_or("llama-cpp")
            .to_string();
        if BackendKind::from_str(&backend).is_none() && backend != "fixture" {
            return Err(Error::Config(format!(
                "unknown model backend '{}' (expected llama-cpp, ollama or fixture)",
                backend
            )));
        }
        let fixture = match v.get("fixture") {
            Some(f) => FixtureConfig {
                default: f
                    .get("default")
                    .and_then(|x| x.as_str())
                    .unwrap_or("I am a fixture runtime: no model is configured.")
                    .to_string(),
                rules: f
                    .get("rules")
                    .and_then(|x| x.as_arr())
                    .map(|a| {
                        a.iter()
                            .filter_map(|pair| {
                                let p = pair.as_arr()?;
                                Some((
                                    p.first()?.as_str()?.to_string(),
                                    p.get(1)?.as_str()?.to_string(),
                                ))
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
            },
            None => FixtureConfig::default(),
        };
        Ok(ModelConfig {
            backend,
            base_url: v
                .get("base_url")
                .and_then(|x| x.as_str())
                .unwrap_or("http://127.0.0.1:8080")
                .to_string(),
            model: v
                .get("model")
                .and_then(|x| x.as_str())
                .unwrap_or("local")
                .to_string(),
            context_window: v
                .get("context_window")
                .and_then(|x| x.as_usize())
                .unwrap_or(8192),
            max_tokens: v
                .get("max_tokens")
                .and_then(|x| x.as_usize())
                .unwrap_or(1024),
            temperature: v
                .get("temperature")
                .and_then(|x| x.as_f64())
                .unwrap_or(0.2),
            model_path: v
                .get("model_path")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
            fixture,
        })
    }

    /// Build the runtime described by this configuration.
    pub fn build_runtime(&self) -> Result<Box<dyn Runtime>> {
        match self.backend.as_str() {
            "fixture" => {
                let mut rt = FixtureRuntime::new("fixture", self.fixture.default.clone())
                    .with_context_window(self.context_window);
                for (needle, reply) in self.fixture.rules.clone() {
                    rt = rt.add_rule(needle, reply);
                }
                Ok(Box::new(rt))
            }
            other => {
                let kind = BackendKind::from_str(other)
                    .ok_or_else(|| Error::Config(format!("unknown backend: {}", other)))?;
                Ok(Box::new(LocalRuntime::new(
                    kind,
                    self.base_url.clone(),
                    self.model.clone(),
                    self.context_window,
                )))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let c = ModelConfig {
            backend: "ollama".into(),
            base_url: "http://127.0.0.1:11434".into(),
            model: "qwen2.5-coder:1.5b".into(),
            context_window: 4096,
            max_tokens: 512,
            temperature: 0.1,
            model_path: Some("/models/demo.gguf".into()),
            fixture: FixtureConfig::default(),
        };
        let back = ModelConfig::from_json(&c.to_json()).unwrap();
        assert_eq!(back.backend, "ollama");
        assert_eq!(back.model, "qwen2.5-coder:1.5b");
        assert_eq!(back.context_window, 4096);
    }

    #[test]
    fn rejects_unknown_backend() {
        let c = ModelConfig {
            backend: "openai".into(),
            ..Default::default()
        };
        assert!(ModelConfig::from_json(&c.to_json()).is_err());
    }

    #[test]
    fn builds_fixture_with_rules() {
        let c = ModelConfig {
            backend: "fixture".into(),
            fixture: FixtureConfig {
                default: "d".into(),
                rules: vec![("needle".into(), "reply".into())],
            },
            ..Default::default()
        };
        let rt = c.build_runtime().unwrap();
        assert_eq!(rt.name(), "fixture");
        let out = rt
            .complete(&crate::runtime::CompletionRequest::new("has needle inside"))
            .unwrap();
        assert_eq!(out.text, "reply");
    }

    #[test]
    fn save_and_load_from_disk() {
        let dir = std::env::temp_dir().join(format!("cortex-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("cortex.json");
        let c = ModelConfig::default();
        c.save(&p).unwrap();
        let back = ModelConfig::load(&p).unwrap();
        assert_eq!(back.backend, c.backend);
        assert_eq!(back.base_url, c.base_url);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
