//! Text chunking with overlap.
//!
//! Chunks are the unit of memory: small enough to fit a prompt, large enough to
//! keep a thought intact. Overlap stops a sentence from being sliced in half.

use cortex_core::sha256::sha256_hex;

#[derive(Debug, Clone)]
pub struct Chunk {
    pub index: usize,
    pub text: String,
    pub hash: String,
}

impl Chunk {
    pub fn new(index: usize, text: String) -> Chunk {
        let hash = sha256_hex(text.as_bytes());
        Chunk { index, text, hash }
    }
}

pub fn chunk_text(text: &str, target_chars: usize, overlap: usize) -> Vec<Chunk> {
    let target = target_chars.max(200);
    let overlap = overlap.min(target / 4);
    let mut chunks: Vec<Chunk> = Vec::new();
    let mut idx = 0usize;

    let push = |chunks: &mut Vec<Chunk>, idx: &mut usize, body: &str| {
        let body = body.trim();
        if body.is_empty() {
            return;
        }
        chunks.push(Chunk::new(*idx, body.to_string()));
        *idx += 1;
    };

    let mut buf = String::new();
    for para in text.split("\n\n") {
        let para = para.trim();
        if para.is_empty() {
            continue;
        }
        let plen = para.chars().count();
        let blen = buf.chars().count();
        if blen + plen + 2 <= target {
            if !buf.is_empty() {
                buf.push_str("\n\n");
            }
            buf.push_str(para);
            continue;
        }
        if !buf.is_empty() {
            push(&mut chunks, &mut idx, &buf);
            buf.clear();
        }
        if plen <= target {
            buf.push_str(para);
            continue;
        }
        let chars: Vec<char> = para.chars().collect();
        let mut start = 0usize;
        while start < chars.len() {
            let end = (start + target).min(chars.len());
            let piece: String = chars[start..end].iter().collect();
            push(&mut chunks, &mut idx, &piece);
            if end >= chars.len() {
                break;
            }
            start = end.saturating_sub(overlap);
        }
    }
    if !buf.is_empty() {
        push(&mut chunks, &mut idx, &buf);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_long_text_into_ordered_chunks() {
        let text = (0..200).map(|i| format!("paragraph number {} with some words\n\n", i)).collect::<String>();
        let chunks = chunk_text(&text, 400, 40);
        assert!(chunks.len() > 5);
        for (i, c) in chunks.iter().enumerate() {
            assert_eq!(c.index, i);
            assert!(!c.text.is_empty());
        }
    }

    #[test]
    fn short_text_is_one_chunk() {
        let chunks = chunk_text("hello world", 400, 40);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, "hello world");
    }

    #[test]
    fn identical_text_hashes_identically() {
        let a = chunk_text("same input", 400, 40);
        let b = chunk_text("same input", 400, 40);
        assert_eq!(a[0].hash, b[0].hash);
    }

    #[test]
    fn blank_paragraphs_are_skipped() {
        let chunks = chunk_text("\n\n\n   \n\n", 400, 40);
        assert!(chunks.is_empty());
    }

    #[test]
    fn huge_paragraph_does_not_hang() {
        let text = "x".repeat(100_000);
        let chunks = chunk_text(&text, 1000, 100);
        // step is target - overlap = 900 chars, so 100k chars need ~112 chunks
        assert!(chunks.len() >= 100);
        assert_eq!(chunks.last().unwrap().text.chars().last(), Some('x'));
    }
}
