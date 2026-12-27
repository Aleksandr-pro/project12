//! A tiny HTTP/1.1 client, plain `TcpStream`, no TLS.
//!
//! Scope: talking to a model server on localhost, which needs no encryption.
//! Fetching public HTTPS pages is deliberately *not* done here; that job
//! belongs to the ingest pipeline, which uses the system `curl`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use cortex_core::error::{Error, Result};

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

impl HttpResponse {
    pub fn is_ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

#[derive(Debug, Clone)]
pub struct HttpClient {
    pub timeout: Duration,
}

impl Default for HttpClient {
    fn default() -> Self {
        HttpClient {
            timeout: Duration::from_secs(120),
        }
    }
}

struct Url {
    host: String,
    port: u16,
    path: String,
}

fn parse_url(url: &str) -> Result<Url> {
    let rest = url
        .strip_prefix("http://")
        .ok_or_else(|| Error::External(format!("only http:// is supported, got: {}", url)))?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], rest[i..].to_string()),
        None => (rest, "/".to_string()),
    };
    if authority.is_empty() {
        return Err(Error::External("missing host".into()));
    }
    let (host, port) = match authority.rfind(':') {
        Some(i) => {
            let port: u16 = authority[i + 1..]
                .parse()
                .map_err(|_| Error::External(format!("bad port in {}", url)))?;
            (authority[..i].to_string(), port)
        }
        None => (authority.to_string(), 80),
    };
    Ok(Url { host, port, path })
}

impl HttpClient {
    pub fn new(timeout: Duration) -> HttpClient {
        HttpClient { timeout }
    }

    pub fn post_json(&self, url: &str, json_body: &str) -> Result<HttpResponse> {
        let u = parse_url(url)?;
        let addr = format!("{}:{}", u.host, u.port);
        let mut stream = TcpStream::connect(&addr)
            .map_err(|e| Error::External(format!("connect {} failed: {}", addr, e)))?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        let mut req = String::new();
        req.push_str(&format!("POST {} HTTP/1.1\r\n", u.path));
        req.push_str(&format!("Host: {}\r\n", u.host));
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", json_body.len()));
        req.push_str("Connection: close\r\n\r\n");
        req.push_str(json_body);
        stream
            .write_all(req.as_bytes())
            .map_err(|e| Error::External(format!("write failed: {}", e)))?;
        let mut buf = Vec::new();
        stream
            .read_to_end(&mut buf)
            .map_err(|e| Error::External(format!("read failed: {}", e)))?;
        parse_response(&buf)
    }

    pub fn get(&self, url: &str) -> Result<HttpResponse> {
        let u = parse_url(url)?;
        let addr = format!("{}:{}", u.host, u.port);
        let mut stream = TcpStream::connect(&addr)
            .map_err(|e| Error::External(format!("connect {} failed: {}", addr, e)))?;
        stream.set_read_timeout(Some(self.timeout))?;
        stream.set_write_timeout(Some(self.timeout))?;
        let req = format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nConnection: close\r\n\r\n",
            u.path, u.host
        );
        stream
            .write_all(req.as_bytes())
            .map_err(|e| Error::External(format!("write failed: {}", e)))?;
        let mut buf = Vec::new();
        stream
            .read_to_end(&mut buf)
            .map_err(|e| Error::External(format!("read failed: {}", e)))?;
        parse_response(&buf)
    }
}

fn parse_response(raw: &[u8]) -> Result<HttpResponse> {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| Error::External("malformed HTTP response: no header terminator".into()))?;
    let mut lines = head.lines();
    let status_line = lines
        .next()
        .ok_or_else(|| Error::External("malformed HTTP response: empty".into()))?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| Error::External(format!("bad status line: {}", status_line)))?;
    let mut chunked = false;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            let k = k.trim().to_ascii_lowercase();
            let v = v.trim();
            if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            }
        }
    }
    let body = if chunked {
        decode_chunked(body)
    } else {
        body.to_string()
    };
    Ok(HttpResponse { status, body })
}

fn decode_chunked(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    loop {
        let Some(line_end) = rest.find("\r\n") else {
            break;
        };
        let size_str = rest[..line_end].trim();
        let size = match usize::from_str_radix(size_str.split(';').next().unwrap_or(""), 16) {
            Ok(n) => n,
            Err(_) => break,
        };
        rest = &rest[line_end + 2..];
        if size == 0 {
            break;
        }
        if rest.len() < size {
            out.push_str(rest);
            break;
        }
        out.push_str(&rest[..size]);
        rest = &rest[size..];
        if rest.starts_with("\r\n") {
            rest = &rest[2..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    fn serve_once(response: &'static str) -> (u16, std::thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).unwrap();
                if n == 0 || line == "\r\n" {
                    break;
                }
                request.push_str(&line);
            }
            stream.write_all(response.as_bytes()).unwrap();
            request
        });
        (port, handle)
    }

    #[test]
    fn posts_json_and_reads_body() {
        let body = "{\"content\":\"hello\"}";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let (port, handle) = serve_once(Box::leak(resp.into_boxed_str()));
        let client = HttpClient::new(Duration::from_secs(5));
        let r = client
            .post_json(&format!("http://127.0.0.1:{}/completion", port), "{\"prompt\":\"x\"}")
            .unwrap();
        assert!(r.is_ok());
        assert_eq!(r.body, body);
        let req = handle.join().unwrap();
        assert!(req.starts_with("POST /completion HTTP/1.1\r\n"));
        assert!(req.contains("Content-Type: application/json\r\n"));
    }

    #[test]
    fn decodes_chunked_responses() {
        let body = "5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{}",
            body
        );
        let (port, handle) = serve_once(Box::leak(resp.into_boxed_str()));
        let client = HttpClient::new(Duration::from_secs(5));
        let r = client
            .get(&format!("http://127.0.0.1:{}/x", port))
            .unwrap();
        assert_eq!(r.body, "hello world");
        handle.join().unwrap();
    }

    #[test]
    fn reports_http_errors() {
        let resp = "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 3\r\nConnection: close\r\n\r\nboom";
        let (port, handle) = serve_once(resp);
        let client = HttpClient::new(Duration::from_secs(5));
        let r = client
            .get(&format!("http://127.0.0.1:{}/x", port))
            .unwrap();
        assert_eq!(r.status, 500);
        assert!(!r.is_ok());
        handle.join().unwrap();
    }

    #[test]
    fn rejects_https() {
        let client = HttpClient::new(Duration::from_secs(1));
        assert!(client.get("https://example.com").is_err());
    }
}
