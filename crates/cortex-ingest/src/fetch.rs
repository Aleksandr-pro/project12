//! Fetching a URL through the system `curl`.
//!
//! HTTPS needs TLS, and implementing TLS is out of scope for a dependency-free
//! core. `curl` is present on the target machine and does the crypto properly;
//! cortex treats it as the HTTP bridge and records its version in the
//! provenance of everything it downloads.

use std::path::PathBuf;
use std::process::Command;

use cortex_core::error::{Error, Result};

#[derive(Debug)]
pub struct FetchResult {
    pub text: String,
    pub final_url: String,
    pub content_type: String,
    pub tool: String,
}

pub fn curl_version() -> String {
    Command::new("curl")
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| {
            std::str::from_utf8(&o.stdout)
                .ok()
                .map(|s| s.lines().next().unwrap_or("curl").trim().to_string())
        })
        .unwrap_or_else(|| "curl (version unknown)".to_string())
}

pub fn curl_available() -> bool {
    Command::new("curl")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

pub fn fetch_url(url: &str, timeout_secs: u64) -> Result<FetchResult> {
    if !curl_available() {
        return Err(Error::Ingest(
            "curl is not installed; cannot fetch URLs".into(),
        ));
    }
    let tmp = PathBuf::from(std::env::temp_dir()).join(format!(
        "cortex-fetch-{}-{}.txt",
        std::process::id(),
        cortex_core::time::now().millis()
    ));
    let write_out = "%{url_effective}\t%{content_type}";
    let output = Command::new("curl")
        .arg("-sSL")
        .arg("--max-time")
        .arg(timeout_secs.to_string())
        .arg("--max-filesize")
        .arg("20000000")
        .arg("--compressed")
        .arg("-A")
        .arg("cortex/0.1.0 (+local engineering assistant)")
        .arg("-o")
        .arg(&tmp)
        .arg("-w")
        .arg(write_out)
        .arg(url)
        .output()
        .map_err(|e| Error::Ingest(format!("failed to run curl: {}", e)))?;
    if !output.status.success() {
        let _ = std::fs::remove_file(&tmp);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(Error::Ingest(format!(
            "curl failed for {}: {}",
            url,
            stderr.trim()
        )));
    }
    let meta = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let text = std::fs::read(&tmp)
        .map_err(|e| Error::Ingest(format!("curl produced no body for {}: {}", url, e)))?;
    let _ = std::fs::remove_file(&tmp);
    let (final_url, content_type) = match meta.split_once('\t') {
        Some((u, ct)) => (u.trim().to_string(), ct.trim().to_string()),
        None => (url.to_string(), String::new()),
    };
    Ok(FetchResult {
        text: String::from_utf8_lossy(&text).to_string(),
        final_url,
        content_type,
        tool: curl_version(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curl_is_present_in_this_environment() {
        assert!(curl_available());
        assert!(curl_version().to_lowercase().contains("curl"));
    }

    #[test]
    fn rejects_bad_scheme_without_running() {
        let err = fetch_url("ftp://example.com/x", 5).unwrap_err();
        assert!(err.to_string().contains("curl failed"));
    }
}
