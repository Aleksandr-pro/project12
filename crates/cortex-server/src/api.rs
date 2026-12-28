//! The JSON API surface.
//!
//! Every response that comes from memory carries provenance and status, so the
//! phone UI can show *where a statement came from* and *whether it is verified* —
//! the same honesty rules as the CLI.

use std::path::PathBuf;

use cortex_core::error::{Error, Result};
use cortex_core::json::Json;
use cortex_core::task::Task;
use cortex_core::unit::KnowledgeUnit;
use cortex_ingest::Ingester;
use cortex_model::config::ModelConfig;
use cortex_model::native::NativeRuntime;
use cortex_model::runtime::Runtime;
use cortex_planner::{Planner, Proposal, SelfModifier, StepExecutor};
use cortex_store::store::Store;

use crate::http::{Handler, Request, Response};
use crate::update::{self, Manifest};

pub const WEBUI_INDEX: &str = include_str!("../webui/index.html");
pub const WEBUI_APP: &str = include_str!("../webui/app.js");
pub const WEBUI_STYLE: &str = include_str!("../webui/style.css");

/// Directory, relative to the project root, where an applied web-UI update
/// lands. Files here override the copy compiled into the binary, so the phone
/// interface can change without reinstalling the APK or even replacing the
/// binary.
pub const MOBILE_ROOT: &str = ".cortex-mobile";

pub fn is_loopback(bind: &str) -> bool {
    bind == "localhost"
        || bind == "::1"
        || bind == "127.0.0.1"
        || bind.starts_with("127.")
}

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub project_root: PathBuf,
    pub store_root: PathBuf,
    pub config_path: PathBuf,
    pub cache_root: PathBuf,
    pub bind: String,
    pub port: u16,
    /// When set, every endpoint except `/api/v1/health` requires
    /// `Authorization: Bearer <token>`.
    pub token: Option<String>,
}

impl ServerConfig {
    pub fn local(port: u16) -> ServerConfig {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        ServerConfig {
            project_root: cwd.clone(),
            store_root: cwd.join(".cortex"),
            config_path: cwd.join("cortex.json"),
            cache_root: cwd.join("cortex-cache"),
            bind: "127.0.0.1".to_string(),
            port,
            token: None,
        }
    }
}

pub struct ApiHandler {
    cfg: ServerConfig,
    token: Option<String>,
    store: Store,
    model: ModelConfig,
}

impl ApiHandler {
    /// Open the store and config, creating them on first run so a fresh phone
    /// install works without a separate setup step.
    pub fn open(cfg: ServerConfig) -> Result<ApiHandler> {
        if !is_loopback(&cfg.bind) && cfg.token.as_ref().map(|t| t.is_empty()).unwrap_or(true) {
            return Err(Error::Config(format!(
                "refusing to bind {} without a token — pass a bearer secret",
                cfg.bind
            )));
        }
        let store = if cfg.store_root.join("project.json").exists() {
            Store::open(&cfg.store_root)?
        } else {
            let name = cfg
                .project_root
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "cortex".to_string());
            Store::create(&cfg.store_root, &name, &cfg.project_root.display().to_string())?
        };
        let mut model = if cfg.config_path.exists() {
            ModelConfig::load(&cfg.config_path)?
        } else {
            let mut m = ModelConfig::default();
            m.model_path = Some(
                cfg.project_root
                    .join("cortex.cortexnet")
                    .display()
                    .to_string(),
            );
            m.save(&cfg.config_path)?;
            m
        };
        if model.backend == "native" {
            if model.model_path.as_ref().map(|s| s.is_empty()).unwrap_or(true) {
                model.model_path = Some(
                    cfg.project_root
                        .join("cortex.cortexnet")
                        .display()
                        .to_string(),
                );
                let _ = model.save(&cfg.config_path);
            }
            // Create/load weights before we accept HTTP so the first ask is the net.
            NativeRuntime::open_or_create(&model.weights_path())?;
        }
        let token = cfg.token.clone();
        Ok(ApiHandler {
            cfg,
            token,
            store,
            model,
        })
    }

    pub fn config(&self) -> &ServerConfig {
        &self.cfg
    }

    fn authorize(&self, req: &Request) -> Option<Response> {
        let Some(expected) = &self.token else {
            return None;
        };
        let ok = req
            .header("authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(|v| v == expected)
            .unwrap_or(false);
        if ok {
            None
        } else {
            Some(Response::error(401, "missing or wrong bearer token"))
        }
    }

    fn store_json(&self) -> Json {
        let st = self.store.stats();
        Json::obj(vec![
            ("path", Json::s(self.cfg.store_root.display().to_string())),
            ("name", Json::s(self.store.project.name.clone())),
            ("id", Json::s(self.store.project.id.as_str())),
            ("units", Json::u(st.units as u64)),
            ("tasks", Json::u(st.tasks as u64)),
            ("audit_entries", Json::u(st.audit_entries as u64)),
            ("audit_ok", Json::Bool(st.audit_broken_at.is_none())),
        ])
    }

    fn unit_json(u: &KnowledgeUnit) -> Json {
        Json::obj(vec![
            ("id", Json::s(u.id.as_str())),
            ("title", Json::s(u.title.clone())),
            ("kind", Json::s(u.kind.as_str())),
            ("status", u.status.to_json()),
            ("confidence", u.confidence.to_json()),
            ("body", Json::s(u.body.clone())),
            ("source", Json::s(u.provenance.cite())),
            ("origin", Json::s(u.provenance.origin.as_str())),
            ("locator", Json::s(u.provenance.locator.clone())),
            ("content_hash", Json::s(u.provenance.content_hash.clone())),
            ("tool", Json::s(u.provenance.tool.clone())),
            ("excerpt", Json::s(u.excerpt(400))),
            ("updated_at", Json::s(u.updated_at.to_rfc3339())),
        ])
    }

    fn task_json(t: &Task) -> Json {
        Json::obj(vec![
            ("id", Json::s(t.id.as_str())),
            ("title", Json::s(t.title.clone())),
            ("goal", Json::s(t.goal.clone())),
            ("status", Json::s(t.status.as_str())),
            ("progress", Json::f(t.progress())),
            (
                "steps",
                t.to_json().get("steps").cloned().unwrap_or(Json::Null),
            ),
        ])
    }

    fn runtime(&self) -> Result<Box<dyn Runtime>> {
        self.model.build_runtime()
    }

    fn handle_static(&self, path: &str) -> Option<Response> {
        let name = match path {
            "/" | "/index.html" => "index.html",
            "/app.js" => "app.js",
            "/style.css" => "style.css",
            _ => return None,
        };
        let disk = self
            .cfg
            .project_root
            .join(MOBILE_ROOT)
            .join("webui")
            .join(name);
        let owned = std::fs::read_to_string(&disk).unwrap_or_else(|_| match name {
            "index.html" => WEBUI_INDEX.to_string(),
            "app.js" => WEBUI_APP.to_string(),
            "style.css" => WEBUI_STYLE.to_string(),
            _ => String::new(),
        });
        Some(match name {
            "index.html" => Response::html(&owned),
            "app.js" => Response::javascript(&owned),
            "style.css" => Response::css(&owned),
            _ => return None,
        })
    }

    fn is_public(req: &Request) -> bool {
        if req.method == "GET" {
            matches!(
                req.path.as_str(),
                "/" | "/index.html" | "/app.js" | "/style.css" | "/api/v1/health"
            )
        } else {
            false
        }
    }

    fn ingest_report_json(&self, r: &cortex_ingest::IngestReport) -> Json {
        Json::obj(vec![
            ("source", Json::s(r.source.clone())),
            ("units_added", Json::u(r.units_added as u64)),
            ("duplicates", Json::u(r.duplicates as u64)),
            ("chunks_seen", Json::u(r.chunks_seen as u64)),
            ("skipped", Json::u(r.skipped as u64)),
            (
                "errors",
                Json::arr(r.errors.iter().map(|e| Json::s(e.clone())).collect()),
            ),
        ])
    }
}

impl Handler for ApiHandler {
    fn handle(&mut self, req: &Request) -> Response {
        if req.method == "GET" {
            if let Some(resp) = self.handle_static(&req.path) {
                return resp;
            }
        }
        if !Self::is_public(req) {
            if let Some(resp) = self.authorize(req) {
                return resp;
            }
        }
        let method = req.method.clone();
        let path = req.path.clone();
        let seg: Vec<String> = path
            .trim_start_matches('/')
            .split('/')
            .map(|s| s.to_string())
            .collect();
        self.route(&method, &seg, req)
    }
}

impl ApiHandler {
    fn route(&mut self, method: &str, seg: &[String], req: &Request) -> Response {
        if seg.len() >= 3 && seg[0] == "api" && seg[1] == "v1" {
            if let Some(r) = self.api(method, &seg[2..], req) {
                return r;
            }
        }
        Response::error(404, "not found")
    }

    fn api(&mut self, method: &str, rest: &[String], req: &Request) -> Option<Response> {
        let resource = rest.first()?.as_str();
        let tail = &rest[1..];

        // Readiness probes stay reachable without a token.
        if method == "GET" && resource == "health" && tail.is_empty() {
            return Some(Response::json(
                200,
                &Json::obj(vec![
                    ("ok", Json::Bool(true)),
                    ("version", Json::s(env!("CARGO_PKG_VERSION"))),
                    (
                        "model",
                        Json::obj(vec![
                            ("backend", Json::s(self.model.backend.clone())),
                            ("name", Json::s(self.model.model.clone())),
                            ("base_url", Json::s(self.model.base_url.clone())),
                            (
                                "in_process",
                                Json::Bool(self.model.backend == "native"),
                            ),
                        ]),
                    ),
                    ("store", self.store_json()),
                ]),
            ));
        }

        match (method, resource) {
            ("GET", "stats") => Some(Response::json(
                200,
                &Json::obj(vec![
                    ("store", self.store_json()),
                    ("model", self.model.to_json()),
                ]),
            )),

            ("GET", "search") => {
                let q = req.query_param("q").unwrap_or("").to_string();
                let limit = req
                    .query_param("limit")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(8);
                let hits: Vec<Json> = self
                    .store
                    .search(&q, limit)
                    .into_iter()
                    .map(|h| {
                        Json::obj(vec![
                            ("id", Json::s(h.unit.id.as_str())),
                            ("title", Json::s(h.unit.title.clone())),
                            ("score", Json::f(h.score)),
                            ("kind", Json::s(h.unit.kind.as_str())),
                            ("status", h.unit.status.to_json()),
                            ("confidence", h.unit.confidence.to_json()),
                            ("source", Json::s(h.unit.provenance.cite())),
                            ("excerpt", Json::s(h.unit.excerpt(400))),
                        ])
                    })
                    .collect();
                Some(Response::json(
                    200,
                    &Json::obj(vec![("query", Json::s(q)), ("hits", Json::arr(hits))]),
                ))
            }

            ("GET", "units") => {
                if let Some(id) = req.query_param("id") {
                    if !id.is_empty() {
                        return Some(match self.store.get_unit(id).cloned() {
                            Some(u) => Response::json(200, &Self::unit_json(&u)),
                            None => Response::error(404, "unit not found"),
                        });
                    }
                }
                let status_filter = req.query_param("status").unwrap_or("");
                let limit = req
                    .query_param("limit")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(50);
                let units: Vec<Json> = self
                    .store
                    .units()
                    .iter()
                    .filter(|u| {
                        if status_filter == "verified" {
                            u.status.is_verified()
                        } else if status_filter == "unverified" {
                            !u.status.is_verified()
                        } else {
                            true
                        }
                    })
                    .take(limit)
                    .map(Self::unit_json)
                    .collect();
                Some(Response::json(
                    200,
                    &Json::obj(vec![("units", Json::arr(units))]),
                ))
            }

            ("POST", "ingest") => {
                let Some(v) = req.body_json() else {
                    return Some(Response::error(400, "expected a JSON body"));
                };
                let kind = v.get("kind").and_then(|x| x.as_str()).unwrap_or("");
                let mut ing = Ingester::new(&mut self.store);
                let result = match kind {
                    "url" => match v.get("url").and_then(|x| x.as_str()) {
                        Some(u) => ing.ingest_url(u),
                        None => Err(Error::Invalid("url missing".into())),
                    },
                    "repo" => match v.get("url").and_then(|x| x.as_str()) {
                        Some(u) => ing.ingest_repo(u, &self.cfg.cache_root),
                        None => Err(Error::Invalid("url missing".into())),
                    },
                    "text" => {
                        let title = v.get("title").and_then(|x| x.as_str()).unwrap_or("text");
                        let text = v.get("text").and_then(|x| x.as_str()).unwrap_or("");
                        ing.ingest_text(title, text)
                    }
                    "path" => match v.get("path").and_then(|x| x.as_str()) {
                        Some(p) => {
                            let full = self.cfg.project_root.join(p);
                            ing.ingest_path(&full)
                        }
                        None => Err(Error::Invalid("path missing".into())),
                    },
                    other => {
                        return Some(Response::error(
                            400,
                            &format!("unknown ingest kind: {}", other),
                        ))
                    }
                };
                Some(match result {
                    Ok(r) => Response::json(201, &self.ingest_report_json(&r)),
                    Err(e) => Response::error(502, &e.to_string()),
                })
            }

            ("POST", "ask") => {
                let Some(v) = req.body_json() else {
                    return Some(Response::error(400, "expected a JSON body"));
                };
                let q = v.get("question").and_then(|x| x.as_str()).unwrap_or("");
                if q.trim().is_empty() {
                    return Some(Response::error(400, "question is empty"));
                }
                let runtime = match self.runtime() {
                    Ok(r) => r,
                    Err(e) => return Some(Response::error(503, &e.to_string())),
                };
                let mut planner = Planner::new(runtime.as_ref(), &mut self.store);
                Some(match planner.ask(q) {
                    Ok(a) => Response::json(
                        200,
                        &Json::obj(vec![
                            ("answer", Json::s(a.text.clone())),
                            ("status", a.status.to_json()),
                            (
                                "sources",
                                Json::arr(
                                    a.sources.iter().map(|s| Json::s(s.clone())).collect(),
                                ),
                            ),
                            ("verified", Json::Bool(a.status.is_verified())),
                        ]),
                    ),
                    Err(e) => Response::error(502, &e.to_string()),
                })
            }

            ("POST", "plan") => {
                let Some(v) = req.body_json() else {
                    return Some(Response::error(400, "expected a JSON body"));
                };
                let goal = v.get("goal").and_then(|x| x.as_str()).unwrap_or("");
                if goal.trim().is_empty() {
                    return Some(Response::error(400, "goal is empty"));
                }
                let runtime = match self.runtime() {
                    Ok(r) => r,
                    Err(e) => return Some(Response::error(503, &e.to_string())),
                };
                let mut planner = Planner::new(runtime.as_ref(), &mut self.store);
                Some(match planner.plan(goal) {
                    Ok(p) => Response::json(
                        201,
                        &Json::obj(vec![
                            ("task", Self::task_json(&p.task)),
                            (
                                "warnings",
                                Json::arr(
                                    p.report
                                        .warnings
                                        .iter()
                                        .map(|w| Json::s(w.clone()))
                                        .collect(),
                                ),
                            ),
                        ]),
                    ),
                    Err(e) => Response::error(502, &e.to_string()),
                })
            }

            ("GET", "tasks") if tail.is_empty() => {
                let tasks: Vec<Json> = self.store.tasks().iter().map(Self::task_json).collect();
                Some(Response::json(
                    200,
                    &Json::obj(vec![("tasks", Json::arr(tasks))]),
                ))
            }

            ("GET", "tasks") if tail.len() == 1 => {
                let id = tail[0].as_str();
                Some(match self.store.get_task(id) {
                    Some(t) => Response::json(200, &Self::task_json(t)),
                    None => Response::error(404, "task not found"),
                })
            }

            ("POST", "step") if tail.len() == 3 => {
                let task_id = tail[0].as_str();
                let step_id = tail[1].as_str();
                let action = tail[2].as_str();
                let runtime = match self.runtime() {
                    Ok(r) => r,
                    Err(e) => return Some(Response::error(503, &e.to_string())),
                };
                let cwd = self.cfg.project_root.clone();
                let mut exec = StepExecutor::new(runtime.as_ref(), &mut self.store, cwd);
                let outcome = match action {
                    "run" => exec.run_step(task_id, step_id),
                    "propose" => exec.propose(task_id, step_id),
                    "verify" => exec.verify(task_id, step_id),
                    other => Err(Error::Invalid(format!("unknown action: {}", other))),
                };
                Some(match outcome {
                    Ok(o) => Response::json(
                        200,
                        &Json::obj(vec![
                            ("step_id", Json::s(o.step_id.as_str())),
                            ("status", Json::s(o.status.as_str())),
                            ("note", Json::s(o.note.clone())),
                            (
                                "proposal",
                                match &o.proposal {
                                    Some(p) => Json::s(p.clone()),
                                    None => Json::Null,
                                },
                            ),
                            (
                                "outputs",
                                Json::arr(o.outputs.iter().map(|s| Json::s(s.clone())).collect()),
                            ),
                        ]),
                    ),
                    Err(e) => Response::error(502, &e.to_string()),
                })
            }

            ("GET", "audit") if tail.first().map(|s| s.as_str()) == Some("log") => {
                let n = req
                    .query_param("n")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(10);
                let entries: Vec<Json> = self
                    .store
                    .audit_entries()
                    .iter()
                    .rev()
                    .take(n)
                    .map(|e| {
                        Json::obj(vec![
                            ("seq", Json::u(e.seq)),
                            ("ts", Json::s(e.ts.to_rfc3339())),
                            ("action", Json::s(e.action.clone())),
                            ("actor", Json::s(e.actor.clone())),
                            ("detail", Json::s(e.detail.clone())),
                        ])
                    })
                    .collect();
                Some(Response::json(
                    200,
                    &Json::obj(vec![("entries", Json::arr(entries))]),
                ))
            }

            ("GET", "audit") => {
                let ok = self.store.verify().is_ok();
                Some(Response::json(
                    200,
                    &Json::obj(vec![
                        ("ok", Json::Bool(ok)),
                        ("entries", Json::u(self.store.audit_entries().len() as u64)),
                    ]),
                ))
            }

            ("GET", "model") => Some(Response::json(200, &self.model.to_json())),

            ("POST", "model") if tail.first().map(|s| s.as_str()) == Some("train") => {
                if self.model.backend != "native" {
                    return Some(Response::error(
                        400,
                        "train only works with backend=native",
                    ));
                }
                let steps = req
                    .body_json()
                    .and_then(|v| v.get("steps").and_then(|x| x.as_usize()))
                    .unwrap_or(80);
                let texts: Vec<String> = self
                    .store
                    .units()
                    .iter()
                    .map(|u| format!("{}\n{}", u.title, u.body))
                    .collect();
                let rt = match NativeRuntime::open_or_create(&self.model.weights_path()) {
                    Ok(rt) => rt,
                    Err(e) => return Some(Response::error(500, &e.to_string())),
                };
                Some(match rt.train_on(&texts, steps) {
                    Ok(r) => Response::json(
                        200,
                        &Json::obj(vec![
                            ("ok", Json::Bool(true)),
                            ("steps", Json::u(r.steps as u64)),
                            ("loss_start", Json::f(r.loss_start as f64)),
                            ("loss_end", Json::f(r.loss_end as f64)),
                            ("bytes_seen", Json::u(r.bytes_seen as u64)),
                            ("path", Json::s(r.path)),
                            ("units", Json::u(texts.len() as u64)),
                        ]),
                    ),
                    Err(e) => Response::error(500, &e.to_string()),
                })
            }

            ("POST", "model") => {
                let Some(v) = req.body_json() else {
                    return Some(Response::error(400, "expected a JSON body"));
                };
                let mut next = self.model.clone();
                if let Some(b) = v.get("backend").and_then(|x| x.as_str()) {
                    next.backend = b.to_string();
                }
                if let Some(u) = v.get("base_url").and_then(|x| x.as_str()) {
                    next.base_url = u.to_string();
                }
                if let Some(m) = v.get("model").and_then(|x| x.as_str()) {
                    next.model = m.to_string();
                }
                if let Some(p) = v.get("model_path").and_then(|x| x.as_str()) {
                    next.model_path = Some(p.to_string());
                }
                if let Some(c) = v.get("context_window").and_then(|x| x.as_i64()) {
                    next.context_window = c as usize;
                }
                if let Err(e) = next.save(&self.cfg.config_path) {
                    return Some(Response::error(500, &e.to_string()));
                }
                self.model = next;
                Some(Response::json(200, &self.model.to_json()))
            }

            ("GET", "self") => {
                let n = req
                    .query_param("n")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(10);
                let sm = SelfModifier::new(&mut self.store, self.cfg.project_root.clone());
                Some(match sm.history(n) {
                    Ok(lines) => Response::json(
                        200,
                        &Json::obj(vec![(
                            "log",
                            Json::arr(lines.iter().map(|l| Json::s(l.clone())).collect()),
                        )]),
                    ),
                    Err(e) => Response::error(502, &e.to_string()),
                })
            }

            ("POST", "self") if tail.first().map(|s| s.as_str()) == Some("apply") => {
                let Some(v) = req.body_json() else {
                    return Some(Response::error(400, "expected a JSON body"));
                };
                let proposal = match Proposal::from_json(&v) {
                    Ok(p) => p,
                    Err(e) => return Some(Response::error(400, &e.to_string())),
                };
                let mut sm = SelfModifier::new(&mut self.store, self.cfg.project_root.clone());
                Some(match sm.apply(&proposal) {
                    Ok(o) => Response::json(
                        200,
                        &Json::obj(vec![
                            ("applied", Json::Bool(o.is_applied())),
                            (
                                "detail",
                                match o {
                                    cortex_planner::ApplyOutcome::Applied { commit } => {
                                        Json::s(format!("applied at {}", commit))
                                    }
                                    cortex_planner::ApplyOutcome::Reverted {
                                        reason,
                                        restored_to,
                                    } => {
                                        Json::s(format!("reverted to {}: {}", restored_to, reason))
                                    }
                                },
                            ),
                        ]),
                    ),
                    Err(e) => Response::error(502, &e.to_string()),
                })
            }

            ("POST", "self") if tail.first().map(|s| s.as_str()) == Some("rollback") => {
                let Some(v) = req.body_json() else {
                    return Some(Response::error(400, "expected a JSON body"));
                };
                let commit = v.get("commit").and_then(|x| x.as_str()).unwrap_or("");
                let mut sm = SelfModifier::new(&mut self.store, self.cfg.project_root.clone());
                Some(match sm.rollback(commit) {
                    Ok(()) => Response::json(
                        200,
                        &Json::obj(vec![("restored", Json::s(commit.to_string()))]),
                    ),
                    Err(e) => Response::error(502, &e.to_string()),
                })
            }

            ("POST", "update") if tail.first().map(|s| s.as_str()) == Some("rollback") => {
                let root = self.cfg.project_root.join(MOBILE_ROOT);
                Some(match update::rollback(&root) {
                    Ok(files) => Response::json(
                        200,
                        &Json::obj(vec![(
                            "restored",
                            Json::arr(files.iter().map(|f| Json::s(f.clone())).collect()),
                        )]),
                    ),
                    Err(e) => Response::error(500, &e.to_string()),
                })
            }

            ("POST", "update") => {
                let Some(v) = req.body_json() else {
                    return Some(Response::error(400, "expected a JSON body"));
                };
                let manifest_url = v
                    .get("manifest_url")
                    .and_then(|x| x.as_str())
                    .unwrap_or("");
                if manifest_url.is_empty() {
                    return Some(Response::error(400, "manifest_url is required"));
                }
                let manifest: Manifest = match update::load_manifest(manifest_url) {
                    Ok(m) => m,
                    Err(e) => return Some(Response::error(502, &e.to_string())),
                };
                let root = self.cfg.project_root.join(
                    v.get("root")
                        .and_then(|x| x.as_str())
                        .unwrap_or(MOBILE_ROOT),
                );
                let report = match update::apply_manifest(&manifest, &root, &self.cfg.cache_root)
                {
                    Ok(r) => r,
                    Err(e) => return Some(Response::error(500, &e.to_string())),
                };
                let status = if report.is_clean() { 200 } else { 502 };
                Some(Response::json(status, &report.to_json()))
            }

            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn tmp() -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!(
            "cortex-api-{}-{}",
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn cfg_at(root: PathBuf, token: Option<String>) -> ServerConfig {
        let config_path = root.join("cortex.json");
        let mut m = ModelConfig::default();
        m.backend = "fixture".into();
        m.save(&config_path).unwrap();
        ServerConfig {
            store_root: root.join(".cortex"),
            config_path,
            cache_root: root.join("cortex-cache"),
            project_root: root,
            bind: "127.0.0.1".to_string(),
            port: 0,
            token,
        }
    }

    fn get(path: &str) -> Request {
        req("GET", path, "", None)
    }

    fn req(method: &str, path: &str, body: &str, token: Option<&str>) -> Request {
        let (path, query) = match path.split_once('?') {
            Some((p, q)) => {
                let mut pairs = Vec::new();
                for pair in q.split('&') {
                    if pair.is_empty() {
                        continue;
                    }
                    let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                    pairs.push((k.replace('+', " "), v.replace('+', " ")));
                }
                (p.to_string(), pairs)
            }
            None => (path.to_string(), Vec::new()),
        };
        let mut headers = Vec::new();
        if let Some(t) = token {
            headers.push(("Authorization".into(), format!("Bearer {}", t)));
        }
        Request {
            method: method.to_string(),
            path,
            query,
            headers,
            body: body.as_bytes().to_vec(),
        }
    }

    fn body_json(resp: &Response) -> Json {
        Json::parse(std::str::from_utf8(&resp.body).unwrap()).unwrap()
    }

    #[test]
    fn health_and_ui_are_public() {
        let d = tmp();
        let mut h = ApiHandler::open(cfg_at(d.clone(), Some("secret".into()))).unwrap();
        let health = h.handle(&get("/api/v1/health"));
        assert_eq!(health.status, 200);
        let v = body_json(&health);
        assert_eq!(v.get("ok").and_then(|x| x.as_bool()), Some(true));
        let html = h.handle(&get("/"));
        assert_eq!(html.status, 200);
        assert!(html.content_type.starts_with("text/html"));
        let page = String::from_utf8_lossy(&html.body);
        assert!(page.contains("cortex"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn token_protects_the_api() {
        let d = tmp();
        let mut h = ApiHandler::open(cfg_at(d.clone(), Some("secret".into()))).unwrap();
        let denied = h.handle(&get("/api/v1/stats"));
        assert_eq!(denied.status, 401);
        let ok = h.handle(&req("GET", "/api/v1/stats", "", Some("secret")));
        assert_eq!(ok.status, 200);
        let wrong = h.handle(&req("GET", "/api/v1/stats", "", Some("nope")));
        assert_eq!(wrong.status, 401);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ingest_then_search_carries_provenance() {
        let d = tmp();
        let mut h = ApiHandler::open(cfg_at(d.clone(), None)).unwrap();
        let created = h.handle(&req(
            "POST",
            "/api/v1/ingest",
            r#"{"kind":"text","title":"Ownership","text":"Rust ownership: one owner per value. Borrowing is shared or mutable, never both."}"#,
            None,
        ));
        assert_eq!(created.status, 201, "{}", String::from_utf8_lossy(&created.body));
        let report = body_json(&created);
        assert_eq!(report.get("units_added").and_then(|x| x.as_i64()), Some(1));

        let search = h.handle(&get("/api/v1/search?q=borrowing+ownership&limit=5"));
        assert_eq!(search.status, 200);
        let v = body_json(&search);
        let hits = v.get("hits").and_then(|x| x.as_arr()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].get("status").and_then(|x| x.as_str()), Some("hypothesis"));
        let source = hits[0].get("source").and_then(|x| x.as_str()).unwrap_or("");
        assert!(source.contains("user"), "provenance must be visible: {}", source);

        let units = h.handle(&get("/api/v1/units?limit=10"));
        assert_eq!(units.status, 200);
        let listed = body_json(&units);
        assert_eq!(
            listed
                .get("units")
                .and_then(|x| x.as_arr())
                .map(|a| a.len()),
            Some(1)
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn disk_webui_overrides_the_embedded_copy() {
        let d = tmp();
        let dir = d.join(MOBILE_ROOT).join("webui");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), "<html>UPDATED-UI</html>").unwrap();
        let mut h = ApiHandler::open(cfg_at(d.clone(), None)).unwrap();
        let html = h.handle(&get("/"));
        let page = String::from_utf8_lossy(&html.body);
        assert!(
            page.contains("UPDATED-UI"),
            "updated UI must be served without rebuilding: {}",
            page
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn refuses_non_loopback_without_token() {
        let d = tmp();
        let mut cfg = cfg_at(d.clone(), None);
        cfg.bind = "0.0.0.0".into();
        let msg = match ApiHandler::open(cfg) {
            Err(e) => e.to_string(),
            Ok(_) => panic!("non-loopback bind without a token must be refused"),
        };
        assert!(msg.contains("token"), "{}", msg);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn unknown_route_is_404() {
        let d = tmp();
        let mut h = ApiHandler::open(cfg_at(d.clone(), None)).unwrap();
        let r = h.handle(&get("/no/such"));
        assert_eq!(r.status, 404);
        let _ = std::fs::remove_dir_all(&d);
    }
}
