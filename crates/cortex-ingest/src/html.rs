//! HTML to readable text.
//!
//! Not a browser: enough to feed a model. Scripts, styles and comments are
//! dropped, tags become whitespace, and the common entities are decoded.

pub fn html_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let bytes = html.as_bytes();
    let mut i = 0usize;
    let mut in_tag = false;
    let mut in_script = false;
    let mut in_style = false;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if in_script {
            if html[i..].starts_with("</script") {
                in_script = false;
                i += 1;
                in_tag = true;
                continue;
            }
            i += 1;
            continue;
        }
        if in_style {
            if html[i..].starts_with("</style") {
                in_style = false;
                i += 1;
                in_tag = true;
                continue;
            }
            i += 1;
            continue;
        }
        if in_tag {
            if c == '>' {
                in_tag = false;
                out.push(' ');
            }
            i += 1;
            continue;
        }
        if c == '<' {
            let rest = &html[i..];
            if rest.starts_with("<!--") {
                if let Some(end) = rest.find("-->") {
                    i += end + 3;
                    out.push(' ');
                    continue;
                }
            }
            let lower = rest.to_ascii_lowercase();
            if lower.starts_with("<script") {
                in_script = true;
                i += 1;
                in_tag = true;
                continue;
            }
            if lower.starts_with("<style") {
                in_style = true;
                i += 1;
                in_tag = true;
                continue;
            }
            in_tag = true;
            i += 1;
            continue;
        }
        if c == '&' {
            if let Some((decoded, len)) = decode_entity(&html[i..]) {
                out.push_str(&decoded);
                i += len;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    collapse_ws(&out)
}

fn decode_entity(s: &str) -> Option<(String, usize)> {
    let rest = s.strip_prefix('&')?;
    let end = rest.find(';')?;
    if end > 10 {
        return None;
    }
    let ent = &rest[..end];
    let decoded = match ent {
        "amp" => "&".to_string(),
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "quot" => "\"".to_string(),
        "apos" => "'".to_string(),
        "nbsp" => " ".to_string(),
        "hellip" => "…".to_string(),
        "mdash" => "—".to_string(),
        "ndash" => "–".to_string(),
        other => {
            if let Some(num) = other.strip_prefix('#') {
                let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                    u32::from_str_radix(hex, 16).ok()?
                } else {
                    num.parse::<u32>().ok()?
                };
                char::from_u32(code)?.to_string()
            } else {
                return None;
            }
        }
    };
    Some((decoded, end + 2))
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_ws = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !last_ws {
                out.push(' ');
                last_ws = true;
            }
        } else {
            out.push(c);
            last_ws = false;
        }
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_tags() {
        let t = html_to_text("<html><body><h1>Title</h1><p>Hello <b>world</b>.</p></body></html>");
        assert_eq!(t, "Title Hello world .");
    }

    #[test]
    fn drops_script_and_style() {
        let t = html_to_text("<p>before</p><script>var x = 1;</script><style>.a{}</style><p>after</p>");
        assert!(t.contains("before"));
        assert!(t.contains("after"));
        assert!(!t.contains("var x"));
        assert!(!t.contains(".a{}"));
    }

    #[test]
    fn decodes_entities() {
        assert_eq!(html_to_text("<p>a &amp; b &lt;c&gt; &#65; &#x42;</p>"), "a & b <c> A B");
    }

    #[test]
    fn drops_comments() {
        assert_eq!(html_to_text("<p>a<!-- hidden -->b</p>"), "a b");
    }

    #[test]
    fn collapses_whitespace() {
        assert_eq!(html_to_text("<p>a\n\n\n   b</p>"), "a b");
    }
}
