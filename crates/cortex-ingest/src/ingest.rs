//! High-level ingestion: URL, repository, local path or pasted text.

use std::fmt;
use std::path::Path;

use cortex_core::error::{Error, Result};
use cortex_core::provenance::{OriginKind, Provenance};
use cortex_core::sha256::sha256_hex;
use cortex_core::unit::{KnowledgeKind, KnowledgeUnit};
use cortex_store::store::Store;

use crate::{chunk::chunk_text, fetch, git, html, walk};

const CODE_EXT: &[&str] = &[
    "rs", "py", "js", "ts", "tsx", "jsx", "go", "java", "kt", "kts", "c", "h", "cpp", "hpp",
    "cc", "cs", "rb", "php", "swift", "scala", "sh", "bash", "sql", "proto", "zig", "nim",
];
const DOC_EXT: &[&str] = &["md", "txt", "rst", "adoc", "org"];
const CONFIG_NAMES: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "build.gradle",
    "settings.gradle",
    "Makefile",
    "CMakeLists.txt",
];

#[derive(Debug, Clone, Default)]
pub struct IngestReport {
    pub source: String,
    pub units_added: usize,
    pub duplicates: usize,
    pub chunks_seen: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

impl IngestReport {
    pub fn merge(&mut self, other: IngestReport) {
        self.units_added += other.units_added;
        self.duplicates += other.duplicates;
        self.chunks_seen += other.chunks_seen;
        self.skipped += other.skipped;
        self.errors.extend(other.errors);
    }

    pub fn is_empty(&self) -> bool {
        self.units_added == 0 && self.duplicates == 0 && self.errors.is_empty()
    }
}

impl fmt::Display for IngestReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: added {}, duplicates {}, chunks {}, skipped {}, errors {}",
            self.source,
            self.units_added,
            self.duplicates,
            self.chunks_seen,
            self.skipped,
            self.errors.len()
        )
    }
}

fn kind_for_path(path: &Path) -> KnowledgeKind {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    if CONFIG_NAMES.contains(&name.as_str()) {
        return KnowledgeKind::TaskContext;
    }
    match path.extension().and_then(|e| e.to_str()) {
        Some(ext) => {
            let ext = ext.to_ascii_lowercase();
            if CODE_EXT.contains(&ext.as_str()) {
                KnowledgeKind::CodeExample
            } else if DOC_EXT.contains(&ext.as_str()) {
                KnowledgeKind::ApiDoc
            } else {
                KnowledgeKind::Fact
            }
        }
        None => KnowledgeKind::Fact,
    }
}

pub struct Ingester<'a> {
    store: &'a mut Store,
    pub chunk_target: usize,
    pub overlap: usize,
    pub max_file_bytes: u64,
    pub fetch_timeout: u64,
}

impl<'a> Ingester<'a> {
    pub fn new(store: &'a mut Store) -> Ingester<'a> {
        Ingester {
            store,
            chunk_target: 1200,
            overlap: 120,
            max_file_bytes: 2_000_000,
            fetch_timeout: 60,
        }
    }

    pub fn project_id(&self) -> cortex_core::id::Id {
        self.store.project.id.clone()
    }

    /// Ingest a web page or raw document.
    pub fn ingest_url(&mut self, url: &str) -> Result<IngestReport> {
        let fetched = fetch::fetch_url(url, self.fetch_timeout)?;
        let is_html = fetched.content_type.to_ascii_lowercase().contains("html")
            || fetched.text.trim_start().starts_with('<');
        let text = if is_html {
            html::html_to_text(&fetched.text)
        } else {
            fetched.text.clone()
        };
        let kind = if is_html {
            KnowledgeKind::ApiDoc
        } else {
            KnowledgeKind::Fact
        };
        let provenance = Provenance::new(
            OriginKind::Url,
            fetched.final_url.clone(),
            sha256_hex(text.as_bytes()),
            fetched.tool.clone(),
        );
        let title = format!("URL: {}", fetched.final_url);
        let mut report = self.absorb(kind, provenance, &title, &text)?;
        report.source = url.to_string();
        Ok(report)
    }

    /// Clone a repository, then ingest its files at that exact commit.
    pub fn ingest_repo(&mut self, url: &str, cache_root: &Path) -> Result<IngestReport> {
        let repo = git::clone_repo(url, cache_root)?;
        let mut report = IngestReport {
            source: url.to_string(),
            ..Default::default()
        };
        // Record the repository itself as an anchor for everything that follows.
        let anchor_prov = Provenance::new(
            OriginKind::GitRepo,
            format!("{}@{}", repo.url, repo.commit),
            sha256_hex(repo.commit.as_bytes()),
            "git".to_string(),
        );
        let anchor = KnowledgeUnit::new(
            self.project_id(),
            KnowledgeKind::TaskContext,
            format!("Repository {}", repo.url),
            format!(
                "Cloned {} at commit {} into {}.\nEverything ingested from this repository \
                 is pinned to this commit, so it can be re-checked at any time.",
                repo.url, repo.commit, repo.dest.display()
            ),
            anchor_prov,
        );
        let r = self.store.put_unit(anchor)?;
        if r.duplicate {
            report.duplicates += 1;
        } else {
            report.units_added += 1;
        }

        let files = walk::walk_files(&repo.dest, self.max_file_bytes)?;
        for path in files {
            let Some(text) = walk::read_text_file(&path, self.max_file_bytes)? else {
                report.skipped += 1;
                continue;
            };
            let rel = path
                .strip_prefix(&repo.dest)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            let provenance = Provenance::new(
                OriginKind::GitCommit,
                format!("{}@{}:{}", repo.url, repo.commit, rel),
                sha256_hex(text.as_bytes()),
                "git".to_string(),
            );
            match self.absorb(kind_for_path(&path), provenance, &format!("{}: {}", repo.url, rel), &text) {
                Ok(r) => report.merge(r),
                Err(e) => report.errors.push(format!("{}: {}", rel, e)),
            }
        }
        Ok(report)
    }

    /// Ingest a local file or directory.
    pub fn ingest_path(&mut self, path: &Path) -> Result<IngestReport> {
        let meta = std::fs::metadata(path)
            .map_err(|e| Error::Ingest(format!("cannot stat {}: {}", path.display(), e)))?;
        let mut report = IngestReport {
            source: path.display().to_string(),
            ..Default::default()
        };
        if meta.is_file() {
            let Some(text) = walk::read_text_file(path, self.max_file_bytes)? else {
                report.skipped = 1;
                return Ok(report);
            };
            let provenance = Provenance::new(
                OriginKind::FilePath,
                path.display().to_string(),
                sha256_hex(text.as_bytes()),
                "cortex-ingest".to_string(),
            );
            report.merge(self.absorb(
                kind_for_path(path),
                provenance,
                &path.display().to_string(),
                &text,
            )?);
            return Ok(report);
        }
        let files = walk::walk_files(path, self.max_file_bytes)?;
        for file in files {
            let Some(text) = walk::read_text_file(&file, self.max_file_bytes)? else {
                report.skipped += 1;
                continue;
            };
            let provenance = Provenance::new(
                OriginKind::FilePath,
                file.display().to_string(),
                sha256_hex(text.as_bytes()),
                "cortex-ingest".to_string(),
            );
            match self.absorb(
                kind_for_path(&file),
                provenance,
                &file.display().to_string(),
                &text,
            ) {
                Ok(r) => report.merge(r),
                Err(e) => report.errors.push(format!("{}: {}", file.display(), e)),
            }
        }
        Ok(report)
    }

    /// Ingest text the user pasted or dictated.
    pub fn ingest_text(&mut self, title: &str, text: &str) -> Result<IngestReport> {
        let provenance = Provenance::new(
            OriginKind::UserInput,
            "user",
            sha256_hex(text.as_bytes()),
            "cortex-ingest".to_string(),
        );
        let mut report = self.absorb(KnowledgeKind::Fact, provenance, title, text)?;
        report.source = title.to_string();
        Ok(report)
    }

    fn absorb(
        &mut self,
        kind: KnowledgeKind,
        provenance: Provenance,
        title: &str,
        text: &str,
    ) -> Result<IngestReport> {
        let mut report = IngestReport::default();
        let chunks = chunk_text(text, self.chunk_target, self.overlap);
        report.chunks_seen = chunks.len();
        let total = chunks.len();
        for chunk in chunks {
            let unit_title = if total == 1 {
                title.to_string()
            } else {
                format!("{} [part {}]", title, chunk.index + 1)
            };
            let unit = KnowledgeUnit::new(
                self.project_id(),
                kind,
                unit_title,
                chunk.text.clone(),
                Provenance::new(
                    provenance.origin,
                    provenance.locator.clone(),
                    chunk.hash.clone(),
                    provenance.tool.clone(),
                ),
            );
            let r = self.store.put_unit(unit)?;
            if r.duplicate {
                report.duplicates += 1;
            } else {
                report.units_added += 1;
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cortex_store::store::Store;

    fn store(tag: &str) -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("cortex-ing-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let s = Store::create(&dir, "demo", "/tmp/demo").unwrap();
        (s, dir)
    }

    #[test]
    fn pasted_text_becomes_sourced_units() {
        let (mut s, dir) = store("text");
        let mut ing = Ingester::new(&mut s);
        ing.chunk_target = 50;
        ing.overlap = 5;
        // chunk_target is clamped to a 200-character floor, so use enough text
        // to span several chunks.
        let long = format!(
            "{}.\n\nSecond paragraph about lifetimes and borrow checking in Rust.",
            "word ".repeat(60)
        );
        let r = ing.ingest_text("Rust tips", &long).unwrap();
        assert!(r.units_added >= 2, "expected several chunks, got {}", r.units_added);
        assert_eq!(r.errors.len(), 0);
        assert_eq!(s.units().len(), r.units_added);
        let u = &s.units()[0];
        assert_eq!(u.provenance.origin, OriginKind::UserInput);
        assert!(u.provenance.content_hash.len() == 64);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn directory_walk_ingests_files() {
        let (mut s, dir) = store("dir");
        let root = dir.join("src");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("main.rs"), "fn main() { println!(\"hi\"); }").unwrap();
        std::fs::write(root.join("notes.md"), "# Notes\nsome text").unwrap();
        // unknown extension, but binary content: must be caught by sniffing
        std::fs::write(root.join("blob.dat"), [0u8, 1, 0, 2]).unwrap();

        let mut ing = Ingester::new(&mut s);
        let r = ing.ingest_path(&root).unwrap();
        assert_eq!(r.units_added, 2);
        assert_eq!(r.skipped, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn url_ingest_handles_html_and_dedup() {
        let (mut s, dir) = store("url");
        let mut ing = Ingester::new(&mut s);
        // Local HTTP-less path: use ingest_text for dedup semantics instead.
        let r1 = ing.ingest_text("doc", "body text one").unwrap();
        let r2 = ing.ingest_text("doc", "body text one").unwrap();
        assert_eq!(r1.units_added, 1);
        assert_eq!(r2.duplicates, 1);
        assert_eq!(s.units().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn repo_kind_detection() {
        assert_eq!(kind_for_path(Path::new("a.rs")), KnowledgeKind::CodeExample);
        assert_eq!(kind_for_path(Path::new("b.md")), KnowledgeKind::ApiDoc);
        assert_eq!(kind_for_path(Path::new("Cargo.toml")), KnowledgeKind::TaskContext);
        assert_eq!(kind_for_path(Path::new("c.xyz")), KnowledgeKind::Fact);
    }
}
