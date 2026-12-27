//! Walking a directory and picking the files worth reading.

use std::path::{Path, PathBuf};

use cortex_core::error::{Error, Result};

const SKIP_DIRS: &[&str] = &[
    ".git",
    ".cortex",
    ".hg",
    ".svn",
    "node_modules",
    "target",
    "dist",
    "build",
    "out",
    ".venv",
    "venv",
    "__pycache__",
    ".idea",
    ".vscode",
    ".gradle",
    ".mypy_cache",
    ".pytest_cache",
    ".ruff_cache",
    "coverage",
];

const SKIP_EXT: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "ico", "bmp", "webp", "svg", "pdf", "zip", "gz", "tar",
    "tgz", "bz2", "xz", "7z", "whl", "so", "dll", "dylib", "exe", "bin", "pyc", "o", "a",
    "rlib", "class", "jar", "mp4", "mp3", "wav", "woff", "woff2", "ttf", "eot", "lock",
    "min.js", "min.css", "gguf", "safetensors",
];

pub fn is_binary(path: &Path, head: &[u8]) -> bool {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        if SKIP_EXT.contains(&ext.to_ascii_lowercase().as_str()) {
            return true;
        }
    }
    head.iter().take(8192).any(|b| *b == 0)
}

pub fn walk_files(root: &Path, max_bytes: u64) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir)
            .map_err(|e| Error::Io(format!("cannot read {}: {}", dir.display(), e)))?;
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let file_type = match entry.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            if file_type.is_dir() {
                if name.starts_with('.') && name != "." {
                    continue;
                }
                if SKIP_DIRS.contains(&name.as_str()) {
                    continue;
                }
                stack.push(path);
            } else if file_type.is_file() {
                if name.starts_with('.') {
                    continue;
                }
                if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                    if SKIP_EXT.contains(&ext.to_ascii_lowercase().as_str()) {
                        continue;
                    }
                }
                if let Ok(meta) = entry.metadata() {
                    if meta.len() > max_bytes {
                        continue;
                    }
                }
                out.push(path);
            }
        }
    }
    out.sort();
    Ok(out)
}

/// Sniff whether a file looks like text before committing to read it.
pub fn read_text_file(path: &Path, max_bytes: u64) -> Result<Option<String>> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > max_bytes {
        return Ok(None);
    }
    let bytes = std::fs::read(path)?;
    if is_binary(path, &bytes) {
        return Ok(None);
    }
    Ok(Some(String::from_utf8_lossy(&bytes).to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("cortex-walk-{}-{}", tag, std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn finds_text_and_skips_junk() {
        let d = tmp("basic");
        std::fs::write(d.join("a.rs"), "fn main(){}").unwrap();
        std::fs::write(d.join("b.md"), "# hi").unwrap();
        std::fs::write(d.join("c.png"), [0u8, 1, 2, 0]).unwrap();
        std::fs::create_dir_all(d.join("target")).unwrap();
        std::fs::write(d.join("target").join("d.rs"), "x").unwrap();
        std::fs::create_dir_all(d.join("node_modules")).unwrap();
        std::fs::write(d.join("node_modules").join("e.js"), "x").unwrap();

        let files = walk_files(&d, 1_000_000).unwrap();
        let names: Vec<String> = files
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect();
        assert!(names.contains(&"a.rs".to_string()));
        assert!(names.contains(&"b.md".to_string()));
        assert!(!names.contains(&"c.png".to_string()));
        assert!(!names.contains(&"d.rs".to_string()));
        assert!(!names.contains(&"e.js".to_string()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn detects_binary_by_nul_byte() {
        assert!(is_binary(Path::new("x.bin"), &[1, 2, 0, 3]));
        assert!(!is_binary(Path::new("x.txt"), &[1, 2, 3, 4]));
    }

    #[test]
    fn read_text_returns_none_for_binary() {
        let d = tmp("bin");
        let p = d.join("x.dat");
        std::fs::write(&p, [1u8, 0, 2]).unwrap();
        assert!(read_text_file(&p, 1000).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&d);
    }
}
