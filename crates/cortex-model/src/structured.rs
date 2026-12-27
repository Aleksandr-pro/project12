//! Extracting and checking structured output from a model.
//!
//! Models wrap JSON in prose and code fences. We extract the first balanced
//! object or array and parse it; if that fails we hand the raw text back and let
//! the caller decide — but the caller must then treat the result as
//! `EpistemicStatus::Unknown`, never as data.

use cortex_core::error::{Error, Result};
use cortex_core::json::Json;

/// Find the first balanced `{...}` or `[...]` in `raw`, ignoring braces inside
/// strings. Returns the substring including the delimiters.
pub fn extract_json_block(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut start: Option<(usize, u8)> = None;
    for i in 0..bytes.len() {
        if bytes[i] == b'{' || bytes[i] == b'[' {
            start = Some((i, bytes[i]));
            break;
        }
    }
    let (start_i, open) = start?;
    let close = if open == b'{' { b'}' } else { b']' };
    let mut depth: i32 = 0;
    let mut in_str = false;
    let mut escape = false;
    for i in start_i..bytes.len() {
        let c = bytes[i];
        if in_str {
            if escape {
                escape = false;
            } else if c == b'\\' {
                escape = true;
            } else if c == b'"' {
                in_str = false;
            }
            continue;
        }
        match c {
            b'"' => in_str = true,
            x if x == open => depth += 1,
            x if x == close => {
                depth -= 1;
                if depth == 0 {
                    return Some(raw[start_i..=i].to_string());
                }
            }
            _ => {}
        }
    }
    None
}

pub fn parse_block(raw: &str) -> Option<Json> {
    let block = extract_json_block(raw)?;
    Json::parse(&block).ok()
}

/// Require an object with the given keys. Extra keys are allowed.
pub fn require_keys(v: &Json, keys: &[&str]) -> Result<()> {
    let obj = v
        .as_obj()
        .ok_or_else(|| Error::Invalid("expected a JSON object".into()))?;
    for k in keys {
        if !obj.iter().any(|(name, _)| name == k) {
            return Err(Error::Invalid(format!("missing required key: {}", k)));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_object_from_prose() {
        let raw = "Sure! Here is the plan:\n```json\n{\"a\": 1, \"b\": [2,3]}\n```\nHope that helps.";
        let v = parse_block(raw).unwrap();
        assert_eq!(v.get("a").unwrap().as_i64(), Some(1));
        assert_eq!(v.get("b").unwrap().as_arr().unwrap().len(), 2);
    }

    #[test]
    fn ignores_braces_inside_strings() {
        let raw = r#"{"text": "use } and { inside", "n": 2}"#;
        let v = parse_block(raw).unwrap();
        assert_eq!(v.get("text").unwrap().as_str(), Some("use } and { inside"));
        assert_eq!(v.get("n").unwrap().as_i64(), Some(2));
    }

    #[test]
    fn returns_none_for_garbage() {
        assert!(parse_block("no json at all").is_none());
    }

    #[test]
    fn requires_keys() {
        let v = Json::obj(vec![("a", Json::n(1))]);
        assert!(require_keys(&v, &["a"]).is_ok());
        assert!(require_keys(&v, &["a", "b"]).is_err());
        assert!(require_keys(&Json::n(1), &["a"]).is_err());
    }
}
