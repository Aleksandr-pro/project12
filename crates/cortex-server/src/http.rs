//! A minimal HTTP/1.1 server on `std::net::TcpListener`.
//!
//! Deliberately small: one thread per connection, a request struct, a response
//! struct, and a `Handler` trait. It serves JSON for the API and a handful of
//! static files for the web UI.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use cortex_core::error::{Error, Result};
use cortex_core::json::Json;

pub trait Handler: Send + Sync {
    fn handle(&mut self, req: &Request) -> Response;
}

#[derive(Debug, Clone)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn query_param(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).to_string()
    }

    pub fn body_json(&self) -> Option<Json> {
        Json::parse_lenient(&self.body_text()).ok()
    }
}

pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub body: Vec<u8>,
}

pub fn status_text(code: u16) -> &'static str {
    match code {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "OK",
    }
}

impl Response {
    pub fn json(status: u16, v: &Json) -> Response {
        Response {
            status,
            content_type: "application/json; charset=utf-8".into(),
            body: v.to_string().into_bytes(),
        }
    }

    pub fn text(status: u16, content_type: &str, body: &str) -> Response {
        Response {
            status,
            content_type: content_type.to_string(),
            body: body.as_bytes().to_vec(),
        }
    }

    pub fn error(status: u16, message: &str) -> Response {
        let v = Json::obj(vec![("error", Json::s(message))]);
        Response::json(status, &v)
    }

    pub fn html(body: &str) -> Response {
        Response::text(200, "text/html; charset=utf-8", body)
    }

    pub fn javascript(body: &str) -> Response {
        Response::text(200, "application/javascript; charset=utf-8", body)
    }

    pub fn css(body: &str) -> Response {
        Response::text(200, "text/css; charset=utf-8", body)
    }

    fn write(&self, stream: &mut TcpStream) -> std::io::Result<()> {
        let mut head = String::new();
        head.push_str(&format!(
            "HTTP/1.1 {} {}\r\n",
            self.status,
            status_text(self.status)
        ));
        head.push_str(&format!("Content-Type: {}\r\n", self.content_type));
        head.push_str(&format!("Content-Length: {}\r\n", self.body.len()));
        head.push_str("Connection: close\r\n");
        head.push_str("Cache-Control: no-store\r\n");
        head.push_str("Access-Control-Allow-Origin: *\r\n");
        head.push_str("Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n");
        head.push_str("Access-Control-Allow-Headers: Authorization, Content-Type\r\n");
        head.push_str("\r\n");
        stream.write_all(head.as_bytes())?;
        stream.write_all(&self.body)?;
        stream.flush()
    }
}

/// Accept connections until the process is stopped. Each connection gets a
/// thread, which is fine for a single-user local service.
pub fn serve(listener: TcpListener, handler: Arc<Mutex<dyn Handler>>) -> Result<()> {
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let handler = Arc::clone(&handler);
        std::thread::spawn(move || {
            let _ = handle_connection(stream, handler);
        });
    }
    Ok(())
}

fn handle_connection(
    mut stream: TcpStream,
    handler: Arc<Mutex<dyn Handler>>,
) -> Result<()> {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(30)));
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end;
    loop {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            return Err(Error::External("connection closed mid-request".into()));
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = find_subsequence(&buf, b"\r\n\r\n") {
            header_end = pos + 4;
            break;
        }
        if buf.len() > 1_000_000 {
            return Err(Error::External("request headers too large".into()));
        }
    }
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let content_length: usize = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse().ok())
        .unwrap_or(0);
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    body.truncate(content_length);

    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), parse_query(q)),
        None => (target.clone(), Vec::new()),
    };

    if method.eq_ignore_ascii_case("OPTIONS") {
        let response = Response {
            status: 204,
            content_type: "text/plain".into(),
            body: Vec::new(),
        };
        response.write(&mut stream)?;
        return Ok(());
    }

    let request = Request {
        method,
        path,
        query,
        headers,
        body,
    };
    let response = {
        let mut h = handler.lock().map_err(|_| Error::External("handler poisoned".into()))?;
        h.handle(&request)
    };
    response.write(&mut stream)?;
    Ok(())
}

fn parse_query(q: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.split_once('=') {
            Some((k, v)) => (k, v),
            None => (pair, ""),
        };
        out.push((percent_decode(k), percent_decode(v)));
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct EchoHandler {
        calls: AtomicUsize,
    }

    impl Handler for EchoHandler {
        fn handle(&mut self, req: &Request) -> Response {
            self.calls.fetch_add(1, Ordering::Relaxed);
            Response::json(
                200,
                &Json::obj(vec![
                    ("method", Json::s(req.method.clone())),
                    ("path", Json::s(req.path.clone())),
                    ("q", Json::s(req.query_param("q").unwrap_or("").to_string())),
                    ("body", Json::s(req.body_text())),
                ]),
            )
        }
    }

    #[test]
    fn serves_json_and_static() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handler: Arc<Mutex<dyn Handler>> =
            Arc::new(Mutex::new(EchoHandler { calls: AtomicUsize::new(0) }));
        let h2 = Arc::clone(&handler);
        std::thread::spawn(move || {
            let _ = serve(listener, h2);
        });

        let mut stream = TcpStream::connect(format!("127.0.0.1:{}", port)).unwrap();
        let req = "POST /hello?q=world HTTP/1.1\r\nHost: x\r\nContent-Length: 5\r\nConnection: close\r\n\r\nabcde";
        stream.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        std::io::Read::read_to_string(&mut stream, &mut out).unwrap();
        assert!(out.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(out.contains("application/json"));
        let body = out.split("\r\n\r\n").nth(1).unwrap();
        let v = Json::parse(body).unwrap();
        assert_eq!(v.get("method").unwrap().as_str(), Some("POST"));
        assert_eq!(v.get("path").unwrap().as_str(), Some("/hello"));
        assert_eq!(v.get("q").unwrap().as_str(), Some("world"));
        assert_eq!(v.get("body").unwrap().as_str(), Some("abcde"));
    }

    #[test]
    fn parses_percent_encoding() {
        assert_eq!(percent_decode("a+b%20c"), "a b c");
        assert_eq!(percent_decode("%D0%B1"), "б");
    }

    #[test]
    fn reports_error_status_text() {
        assert_eq!(status_text(401), "Unauthorized");
        assert_eq!(status_text(404), "Not Found");
    }
}
