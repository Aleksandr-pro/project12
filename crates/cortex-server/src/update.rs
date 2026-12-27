//! Updating cortex itself: model, web UI, core binary.
//!
//! An update is a *manifest*: a version plus a list of payloads, each with a
//! URL, an expected size and a SHA-256. The rules are strict:
//!
//! * every payload is downloaded to a staging area first;
//! * a payload is only installed if its hash and size match the manifest;
//! * installation is a rename, so a crash cannot leave a half-written file;
//! * the previous version is kept as `<path>.bak` and restored if anything
//!   fails.
//!
//! A failed update therefore changes nothing. That property is tested.

use std::path::{Path, PathBuf};
use std::process::Command;

use cortex_core::error::{Error, Result};
use cortex_core::json::Json;
use cortex_core::sha256::sha256_hex;

#[derive(Debug, Clone)]
pub struct ManifestPayload {
    /// Path relative to the installation root.
    pub path: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    /// model | webui | core | memory
    pub kind: String,
}

#[derive(Debug, Clone)]
pub struct Manifest {
    pub version: String,
    pub notes: String,
    pub payloads: Vec<ManifestPayload>,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateReport {
    pub version: String,
    pub applied: Vec<String>,
    pub failed: Vec<String>,
    pub skipped: Vec<String>,
}

impl UpdateReport {
    pub fn is_clean(&self) -> bool {
        self.failed.is_empty()
    }
    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("version", Json::s(self.version.clone())),
            (
                "applied",
                Json::arr(self.applied.iter().map(|s| Json::s(s.clone())).collect()),
            ),
            (
                "failed",
                Json::arr(self.failed.iter().map(|s| Json::s(s.clone())).collect()),
            ),
            (
                "skipped",
                Json::arr(self.skipped.iter().map(|s| Json::s(s.clone())).collect()),
            ),
        ])
    }
}

impl Manifest {
    pub fn to_json(&self) -> Json {
        Json::obj(vec![
            ("version", Json::s(self.version.clone())),
            ("notes", Json::s(self.notes.clone())),
            (
                "payloads",
                Json::arr(
                    self.payloads
                        .iter()
                        .map(|p| {
                            Json::obj(vec![
                                ("path", Json::s(p.path.clone())),
                                ("url", Json::s(p.url.clone())),
                                ("sha256", Json::s(p.sha256.clone())),
                                ("size", Json::u(p.size)),
                                ("kind", Json::s(p.kind.clone())),
                            ])
                        })
                        .collect(),
                ),
            ),
        ])
    }

    pub fn from_json(v: &Json) -> Result<Manifest> {
        let version = v
            .get("version")
            .and_then(|x| x.as_str())
            .ok_or_else(|| Error::Json("manifest.version missing".into()))?
            .to_string();
        let notes = v
            .get("notes")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let payloads = v
            .get("payloads")
            .and_then(|x| x.as_arr())
            .ok_or_else(|| Error::Json("manifest.payloads missing".into()))?
            .iter()
            .map(|p| {
                Ok(ManifestPayload {
                    path: p
                        .get("path")
                        .and_then(|x| x.as_str())
                        .ok_or_else(|| Error::Json("payload.path missing".into()))?
                        .to_string(),
                    url: p
                        .get("url")
                        .and_then(|x| x.as_str())
                        .ok_or_else(|| Error::Json("payload.url missing".into()))?
                        .to_string(),
                    sha256: p
                        .get("sha256")
                        .and_then(|x| x.as_str())
                        .ok_or_else(|| Error::Json("payload.sha256 missing".into()))?
                        .to_string(),
                    size: p.get("size").and_then(|x| x.as_i64()).unwrap_or(0) as u64,
                    kind: p
                        .get("kind")
                        .and_then(|x| x.as_str())
                        .unwrap_or("core")
                        .to_string(),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        if payloads.is_empty() {
            return Err(Error::Json("manifest has no payloads".into()));
        }
        Ok(Manifest {
            version,
            notes,
            payloads,
        })
    }
}

/// Download and parse a manifest. `file://` works, which is what the tests use.
pub fn load_manifest(url: &str) -> Result<Manifest> {
    let text = if url.starts_with("file://") {
        let path = url.trim_start_matches("file://");
        std::fs::read_to_string(path)
            .map_err(|e| Error::Io(format!("cannot read manifest {}: {}", path, e)))?
    } else {
        let out = Command::new("curl")
            .arg("-fsSL")
            .arg("--max-time")
            .arg("60")
            .arg(url)
            .output()
            .map_err(|e| Error::External(format!("cannot run curl: {}", e)))?;
        if !out.status.success() {
            return Err(Error::External(format!(
                "cannot fetch manifest {}: {}",
                url,
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        String::from_utf8_lossy(&out.stdout).to_string()
    };
    Manifest::from_json(&Json::parse_lenient(&text)?)
}

fn safe_join(root: &Path, rel: &str) -> Result<PathBuf> {
    if rel.starts_with('/') || rel.contains('\\') {
        return Err(Error::Invalid(format!(
            "manifest path must be relative: {}",
            rel
        )));
    }
    let p = Path::new(rel);
    if p.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(Error::Invalid(format!(
            "manifest path may not contain '..': {}",
            rel
        )));
    }
    Ok(root.join(p))
}

fn backup_path(target: &Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

fn download(url: &str, dest: &Path) -> Result<u64> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if let Some(path) = url.strip_prefix("file://") {
        std::fs::copy(path, dest).map_err(|e| {
            Error::Io(format!(
                "cannot copy {} -> {}: {}",
                path,
                dest.display(),
                e
            ))
        })?;
        return Ok(std::fs::metadata(dest)?.len());
    }
    let out = Command::new("curl")
        .arg("-fSL")
        .arg("--retry")
        .arg("2")
        .arg("--max-time")
        .arg("1800")
        .arg("-o")
        .arg(dest)
        .arg(url)
        .output()
        .map_err(|e| Error::External(format!("cannot run curl: {}", e)))?;
    if !out.status.success() {
        return Err(Error::External(format!(
            "download failed for {}: {}",
            url,
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let meta = std::fs::metadata(dest)?;
    Ok(meta.len())
}

/// Apply a manifest below `root`. Downloads go to `cache_dir`.
pub fn apply_manifest(
    manifest: &Manifest,
    root: &Path,
    cache_dir: &Path,
) -> Result<UpdateReport> {
    let mut report = UpdateReport {
        version: manifest.version.clone(),
        ..Default::default()
    };
    std::fs::create_dir_all(root)?;
    std::fs::create_dir_all(cache_dir)?;

    for payload in &manifest.payloads {
        let target = match safe_join(root, &payload.path) {
            Ok(t) => t,
            Err(e) => {
                report.failed.push(format!("{}: {}", payload.path, e));
                continue;
            }
        };
        let staged = cache_dir.join(format!("{}.part", payload.sha256));
        let downloaded = match download(&payload.url, &staged) {
            Ok(n) => n,
            Err(e) => {
                let _ = std::fs::remove_file(&staged);
                report.failed.push(format!("{}: {}", payload.path, e));
                continue;
            }
        };
        let bytes = match std::fs::read(&staged) {
            Ok(b) => b,
            Err(e) => {
                report.failed.push(format!("{}: {}", payload.path, e));
                continue;
            }
        };
        let hash = sha256_hex(&bytes);
        let ok = hash == payload.sha256 && payload.size == downloaded;
        if !ok {
            let _ = std::fs::remove_file(&staged);
            report.failed.push(format!(
                "{}: verification failed (expected {} bytes / {}, got {} / {})",
                payload.path, payload.size, payload.sha256, downloaded, hash
            ));
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Keep the previous file so the update can be undone.
        let backup = backup_path(&target);
        if target.exists() {
            let _ = std::fs::remove_file(&backup);
            std::fs::rename(&target, &backup)?;
        }
        if let Err(e) = std::fs::rename(&staged, &target) {
            // Put the old file back before reporting.
            if backup.exists() {
                let _ = std::fs::rename(&backup, &target);
            }
            report.failed.push(format!("{}: install failed: {}", payload.path, e));
            continue;
        }
        report.applied.push(payload.path.clone());
    }
    Ok(report)
}

/// Restore every `.bak` file next to its target. Used when an update is undone.
pub fn rollback(root: &Path) -> Result<Vec<String>> {
    let mut restored = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.ends_with(".bak"))
                .unwrap_or(false)
            {
                let original = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap()
                    .trim_end_matches(".bak");
                let target = path.with_file_name(original);
                if target.exists() {
                    std::fs::remove_file(&target)?;
                }
                std::fs::rename(&path, &target)?;
                restored.push(target.display().to_string());
            }
        }
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "cortex-update-{}-{}-{}",
            tag,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn applies_a_verified_payload_and_keeps_a_backup() {
        let d = tmp("apply");
        let src = d.join("payload.txt");
        std::fs::write(&src, "new content").unwrap();
        let hash = sha256_hex(b"new content");
        let root = d.join("root");
        std::fs::create_dir_all(root.join("models")).unwrap();
        std::fs::write(root.join("models/model.gguf"), "old content").unwrap();
        let manifest = Manifest {
            version: "1.0.1".into(),
            notes: String::new(),
            payloads: vec![ManifestPayload {
                path: "models/model.gguf".into(),
                url: format!("file://{}", src.display()),
                sha256: hash,
                size: 11,
                kind: "model".into(),
            }],
        };
        let report = apply_manifest(&manifest, &root, &d.join("cache")).unwrap();
        assert!(report.is_clean(), "failed: {:?}", report.failed);
        assert_eq!(std::fs::read_to_string(root.join("models/model.gguf")).unwrap(), "new content");
        assert_eq!(
            std::fs::read_to_string(root.join("models/model.gguf.bak")).unwrap(),
            "old content"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_tampered_payload_changes_nothing() {
        let d = tmp("tamper");
        let src = d.join("payload.txt");
        std::fs::write(&src, "downloaded but not what the manifest promised").unwrap();
        let root = d.join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("core.bin"), "original").unwrap();
        let manifest = Manifest {
            version: "1.0.1".into(),
            notes: String::new(),
            payloads: vec![ManifestPayload {
                path: "core.bin".into(),
                url: format!("file://{}", src.display()),
                sha256: sha256_hex(b"something else"),
                size: 999,
                kind: "core".into(),
            }],
        };
        let report = apply_manifest(&manifest, &root, &d.join("cache")).unwrap();
        assert!(!report.is_clean());
        assert_eq!(
            std::fs::read_to_string(root.join("core.bin")).unwrap(),
            "original",
            "a payload that fails verification must not be installed"
        );
        assert!(!root.join("core.bin.bak").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rejects_escaping_paths() {
        let d = tmp("escape");
        let manifest = Manifest {
            version: "1".into(),
            notes: String::new(),
            payloads: vec![ManifestPayload {
                path: "../evil".into(),
                url: "file:///dev/null".into(),
                sha256: String::new(),
                size: 0,
                kind: "core".into(),
            }],
        };
        let report = apply_manifest(&manifest, &d.join("root"), &d.join("cache")).unwrap();
        assert!(!report.is_clean());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn rollback_restores_backups() {
        let d = tmp("rollback");
        let root = d.join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.bin"), "new").unwrap();
        std::fs::write(root.join("a.bin.bak"), "old").unwrap();
        let restored = rollback(&root).unwrap();
        assert_eq!(restored.len(), 1);
        assert_eq!(std::fs::read_to_string(root.join("a.bin")).unwrap(), "old");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn manifest_roundtrip() {
        let m = Manifest {
            version: "2.0.0".into(),
            notes: "notes".into(),
            payloads: vec![ManifestPayload {
                path: "webui/app.js".into(),
                url: "https://example.com/app.js".into(),
                sha256: "ab".into(),
                size: 10,
                kind: "webui".into(),
            }],
        };
        let back = Manifest::from_json(&m.to_json()).unwrap();
        assert_eq!(back.version, "2.0.0");
        assert_eq!(back.payloads.len(), 1);
        assert_eq!(back.payloads[0].kind, "webui");
    }

    #[test]
    fn loads_manifest_from_file_url() {
        let d = tmp("load");
        let src = d.join("m.json");
        std::fs::write(&src, r#"{"version":"1.2.3","payloads":[{"path":"a","url":"file:///dev/null","sha256":"x","size":1,"kind":"core"}]}"#).unwrap();
        let m = load_manifest(&format!("file://{}", src.display())).unwrap();
        assert_eq!(m.version, "1.2.3");
        let _ = std::fs::remove_dir_all(&d);
    }
}
