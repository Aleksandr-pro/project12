//! Tokenization for the retrieval index.

const STOPWORDS: &[&str] = &[
    "the", "a", "an", "of", "to", "in", "is", "and", "or", "for", "on", "with", "that", "this",
    "it", "as", "be", "are", "was", "were", "by", "at", "from", "not", "no", "we", "you", "i",
    "its", "their", "there", "then", "than", "into", "about", "over", "under", "again", "can",
    "will", "just", "but", "if", "so", "do", "does", "did", "has", "have", "had",
];

pub fn tokenize(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut cur = String::new();
    let flush = |cur: &mut String, out: &mut Vec<String>| {
        if cur.len() >= 2 {
            let t = cur.to_lowercase();
            if !STOPWORDS.contains(&t.as_str()) {
                out.push(t);
            }
        }
        cur.clear();
    };
    for c in s.chars() {
        if c.is_alphanumeric() {
            for lc in c.to_lowercase() {
                cur.push(lc);
            }
        } else {
            flush(&mut cur, &mut out);
        }
    }
    flush(&mut cur, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_lowercases() {
        let t = tokenize("Hello, World! Rust-lang_2021");
        assert!(t.contains(&"hello".to_string()));
        assert!(t.contains(&"rust".to_string()));
        assert!(t.contains(&"lang".to_string()));
        assert!(t.contains(&"2021".to_string()));
    }

    #[test]
    fn drops_stopwords_and_short_tokens() {
        let t = tokenize("the a of to in is and or x");
        assert!(t.is_empty());
    }
}
