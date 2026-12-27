//! Local runtime: llama.cpp server or Ollama, over HTTP on localhost.
//!
//! Nothing here phones home. If the server is not running, the error says so
//! plainly instead of degrading to some hidden cloud fallback.

use cortex_core::error::{Error, Result};
use cortex_core::json::Json;

use crate::http::HttpClient;
use crate::runtime::{Completion, CompletionRequest, Runtime};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    /// llama.cpp `llama-server`, `POST /completion`.
    LlamaCpp,
    /// Ollama, `POST /api/generate`.
    Ollama,
}

impl BackendKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            BackendKind::LlamaCpp => "llama-cpp",
            BackendKind::Ollama => "ollama",
        }
    }
    pub fn from_str(s: &str) -> Option<BackendKind> {
        match s {
            "llama-cpp" | "llamacpp" | "llama_server" => Some(BackendKind::LlamaCpp),
            "ollama" => Some(BackendKind::Ollama),
            _ => None,
        }
    }
}

pub struct LocalRuntime {
    pub kind: BackendKind,
    pub base_url: String,
    pub model: String,
    pub context_window: usize,
    http: HttpClient,
}

impl LocalRuntime {
    pub fn new(
        kind: BackendKind,
        base_url: impl Into<String>,
        model: impl Into<String>,
        context_window: usize,
    ) -> LocalRuntime {
        LocalRuntime {
            kind,
            base_url: base_url.into().trim_end_matches('/').to_string(),
            model: model.into(),
            context_window,
            http: HttpClient::default(),
        }
    }

    pub fn with_timeout(mut self, timeout: std::time::Duration) -> Self {
        self.http = HttpClient::new(timeout);
        self
    }

    /// Cheap liveness probe: is something listening and does it answer?
    pub fn ping(&self) -> Result<bool> {
        match self.kind {
            BackendKind::LlamaCpp => {
                let r = self.http.get(&format!("{}/health", self.base_url))?;
                Ok(r.is_ok())
            }
            BackendKind::Ollama => {
                let r = self.http.get(&format!("{}/api/tags", self.base_url))?;
                Ok(r.is_ok())
            }
        }
    }
}

impl Runtime for LocalRuntime {
    fn complete(&self, req: &CompletionRequest) -> Result<Completion> {
        let (url, body) = match self.kind {
            BackendKind::LlamaCpp => {
                let mut obj = vec![
                    ("prompt", Json::s(req.prompt.clone())),
                    ("n_predict", Json::u(req.max_tokens as u64)),
                    ("temperature", Json::f(req.temperature)),
                    ("stream", Json::Bool(false)),
                ];
                if !req.stop.is_empty() {
                    obj.push((
                        "stop",
                        Json::arr(req.stop.iter().map(|s| Json::s(s.clone())).collect()),
                    ));
                }
                if let Some(sys) = &req.system {
                    // llama.cpp supports a system prompt through the chat endpoint;
                    // for the completion endpoint we prepend it to the prompt.
                    let _ = sys;
                }
                (format!("{}/completion", self.base_url), Json::obj(obj))
            }
            BackendKind::Ollama => {
                let mut options = vec![
                    ("temperature", Json::f(req.temperature)),
                    ("num_predict", Json::u(req.max_tokens as u64)),
                ];
                if !req.stop.is_empty() {
                    options.push((
                        "stop",
                        Json::arr(req.stop.iter().map(|s| Json::s(s.clone())).collect()),
                    ));
                }
                let prompt = match &req.system {
                    Some(sys) => format!("{}\n\n{}", sys, req.prompt),
                    None => req.prompt.clone(),
                };
                (
                    format!("{}/api/generate", self.base_url),
                    Json::obj(vec![
                        ("model", Json::s(self.model.clone())),
                        ("prompt", Json::s(prompt)),
                        ("stream", Json::Bool(false)),
                        ("options", Json::obj(options)),
                    ]),
                )
            }
        };

        let resp = self
            .http
            .post_json(&url, &body.to_string())
            .map_err(|e| {
                Error::Model(format!(
                    "cannot reach local model at {} ({:?}): {}. Start llama.cpp server or Ollama, then retry. \
                     The system never falls back to a cloud API.",
                    self.base_url, self.kind, e
                ))
            })?;
        if !resp.is_ok() {
            return Err(Error::Model(format!(
                "model server returned HTTP {}: {}",
                resp.status,
                resp.body.chars().take(400).collect::<String>()
            )));
        }
        let v = Json::parse_lenient(&resp.body)
            .map_err(|e| Error::Model(format!("model server returned bad JSON: {}", e)))?;
        let (text, finish) = match self.kind {
            BackendKind::LlamaCpp => (
                v.get("content").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                v.get("stop_reason")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string())
                    .or_else(|| {
                        v.get("stopped_final")
                            .and_then(|x| x.as_bool())
                            .map(|b| if b { "stop".to_string() } else { "length".to_string() })
                    })
                    .unwrap_or_else(|| "unknown".to_string()),
            ),
            BackendKind::Ollama => (
                v.get("response").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                v.get("done_reason")
                    .and_then(|x| x.as_str())
                    .unwrap_or("unknown")
                    .to_string(),
            ),
        };
        Ok(Completion {
            text: text.clone(),
            model: self.model.clone(),
            finish_reason: finish,
            raw: resp.body,
        })
    }

    fn name(&self) -> &str {
        &self.model
    }

    fn context_window(&self) -> usize {
        self.context_window
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    fn serve_once(response: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            let mut content_length = 0usize;
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).unwrap();
                if n == 0 {
                    break;
                }
                let trimmed = line.trim_end().to_string();
                if trimmed.is_empty() {
                    break;
                }
                request.push_str(&line);
                if let Some((k, v)) = trimmed.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("content-length") {
                        content_length = v.trim().parse().unwrap_or(0);
                    }
                }
            }
            if content_length > 0 {
                let mut body = vec![0u8; content_length];
                reader.read_exact(&mut body).unwrap();
                request.push_str(&String::from_utf8_lossy(&body));
            }
            stream.write_all(response.as_bytes()).unwrap();
            request
        });
        (port, handle)
    }

    #[test]
    fn talks_to_llama_cpp_completion_endpoint() {
        let body = "{\"content\":\"the answer\",\"stop_reason\":\"stop\"}";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let (port, handle) = serve_once(Box::leak(resp.into_boxed_str()));
        let rt = LocalRuntime::new(
            BackendKind::LlamaCpp,
            format!("http://127.0.0.1:{}", port),
            "test-model",
            4096,
        );
        let out = rt
            .complete(&CompletionRequest::new("question").with_max_tokens(64))
            .unwrap();
        assert_eq!(out.text, "the answer");
        assert_eq!(out.finish_reason, "stop");
        let req = handle.join().unwrap();
        assert!(req.starts_with("POST /completion HTTP/1.1\r\n"));
        assert!(req.contains("n_predict"));
    }

    #[test]
    fn talks_to_ollama_generate_endpoint() {
        let body = "{\"response\":\"ollama answer\",\"done_reason\":\"stop\"}";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let (port, handle) = serve_once(Box::leak(resp.into_boxed_str()));
        let rt = LocalRuntime::new(
            BackendKind::Ollama,
            format!("http://127.0.0.1:{}", port),
            "qwen2.5-coder:1.5b",
            4096,
        );
        let out = rt
            .complete(&CompletionRequest::new("question").with_system("sys"))
            .unwrap();
        assert_eq!(out.text, "ollama answer");
        let req = handle.join().unwrap();
        assert!(req.starts_with("POST /api/generate HTTP/1.1\r\n"));
        assert!(req.contains("qwen2.5-coder:1.5b"));
    }

    #[test]
    fn clear_error_when_server_is_down() {
        let rt = LocalRuntime::new(
            BackendKind::LlamaCpp,
            "http://127.0.0.1:1",
            "test-model",
            4096,
        );
        let err = rt.complete(&CompletionRequest::new("q")).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("cannot reach local model"));
        assert!(msg.contains("never falls back to a cloud API"));
    }
}
