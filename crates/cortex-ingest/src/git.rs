//! Cloning a git repository into the local cache.

use std::path::{Path, PathBuf};
use std::process::Command;

use cortex_core::error::{Error, Result};
use cortex_core::sha256::sha256_hex;

#[derive(Debug)]
pub struct RepoInfo {
    pub url: String,
    pub commit: String,
    pub dest: PathBuf,
}

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Deterministic cache directory for a repository URL.
pub fn cache_dir_for(cache_root: &Path, url: &str) -> PathBuf {
    cache_root.join(&sha256_hex(url.as_bytes())[..16])
}

pub fn clone_repo(url: &str, cache_root: &Path) -> Result<RepoInfo> {
    if !git_available() {
        return Err(Error::Ingest("git is not installed".into()));
    }
    std::fs::create_dir_all(cache_root)?;
    let dest = cache_dir_for(cache_root, url);
    if dest.exists() {
        // Our own cache directory, keyed by the URL: safe to refresh.
        std::fs::remove_dir_all(&dest)?;
    }
    let out = Command::new("git")
        .arg("clone")
        .arg("--quiet")
        .arg("--depth")
        .arg("1")
        .arg("--no-tags")
        .arg(url)
        .arg(&dest)
        .output()
        .map_err(|e| Error::Ingest(format!("failed to run git: {}", e)))?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(&dest);
        return Err(Error::Ingest(format!(
            "git clone failed for {}: {}",
            url,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let commit = Command::new("git")
        .arg("-C")
        .arg(&dest)
        .arg("rev-parse")
        .arg("HEAD")
        .output()
        .map_err(|e| Error::Ingest(format!("failed to run git: {}", e)))?;
    if !commit.status.success() {
        return Err(Error::Ingest(format!(
            "git rev-parse failed: {}",
            String::from_utf8_lossy(&commit.stderr).trim()
        )));
    }
    Ok(RepoInfo {
        url: url.to_string(),
        commit: String::from_utf8_lossy(&commit.stdout).trim().to_string(),
        dest,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_path_is_deterministic() {
        let root = Path::new("/tmp/cache");
        assert_eq!(cache_dir_for(root, "https://x/y"), cache_dir_for(root, "https://x/y"));
        assert_ne!(cache_dir_for(root, "https://x/y"), cache_dir_for(root, "https://x/z"));
    }

    #[test]
    fn clone_failure_is_reported() {
        let dir = std::env::temp_dir().join(format!("cortex-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let err = clone_repo("https://example.invalid/nope.git", &dir).unwrap_err();
        assert!(err.to_string().contains("git clone failed"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
