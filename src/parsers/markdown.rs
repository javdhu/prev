use crate::term::kgp::fnv1a_64;

#[derive(Clone, Debug)]
pub enum MdBlock {
    Heading { level: u8, text: String, hash: u64 },
    Paragraph { text: String, hash: u64 },
    Bullet { indent: usize, marker: String, text: String, hash: u64 },
    Quote { alert: Option<String>, lines: Vec<String>, hash: u64 },
    Code { lang: String, lines: Vec<String>, hash: u64 },
    Mermaid { src: String, hash: u64 },
    Table { headers: Vec<String>, rows: Vec<Vec<String>>, hash: u64 },
    Image { alt: String, target: String, hash: u64 },
    Rule,
}

#[derive(Clone, Debug)]
pub struct MdHeadingRef {
    pub level: u8,
    pub title: String,
    pub block_idx: usize,
}

pub fn parse_markdown(src: &str) -> (Vec<MdBlock>, Vec<MdHeadingRef>) {
    let mut blocks = Vec::new();
    let mut headings = Vec::new();
    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();
        if trimmed.is_empty() {
            i += 1;
            continue;
        }
        // Horizontal rule
        if trimmed.len() >= 3
            && (trimmed.chars().all(|c| c == '-' || c == ' ') && trimmed.matches('-').count() >= 3
                || trimmed.chars().all(|c| c == '*' || c == ' ') && trimmed.matches('*').count() >= 3)
        {
            blocks.push(MdBlock::Rule);
            i += 1;
            continue;
        }
        // ATX Heading
        if trimmed.starts_with('#') {
            let level = trimmed.chars().take_while(|&c| c == '#').count().min(6) as u8;
            let rest = trimmed[level as usize..].trim();
            if !rest.is_empty() && trimmed.as_bytes().get(level as usize) == Some(&b' ') {
                let text = rest.trim_end_matches('#').trim().to_string();
                let block_idx = blocks.len();
                headings.push(MdHeadingRef {
                    level,
                    title: text.clone(),
                    block_idx,
                });
                let hash = fnv1a_64(trimmed.as_bytes());
                blocks.push(MdBlock::Heading { level, text, hash });
                i += 1;
                continue;
            }
        }
        // Fenced code or Mermaid
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let fence = &trimmed[..3];
            let lang = trimmed[3..].trim().to_string();
            i += 1;
            let mut body = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with(fence) {
                body.push(lines[i].to_string());
                i += 1;
            }
            if i < lines.len() {
                i += 1;
            }
            let joined = body.join("\n");
            let hash = fnv1a_64(joined.as_bytes());
            if lang.eq_ignore_ascii_case("mermaid") {
                blocks.push(MdBlock::Mermaid { src: joined, hash });
            } else {
                blocks.push(MdBlock::Code {
                    lang,
                    lines: body,
                    hash,
                });
            }
            continue;
        }
        // Standalone image `![alt](path)`
        if trimmed.starts_with("![")
            && let Some(close_br) = trimmed.find("](")
                && trimmed.ends_with(')') {
                    let alt = trimmed[2..close_br].to_string();
                    let target = trimmed[close_br + 2..trimmed.len() - 1].trim().to_string();
                    let hash = fnv1a_64(trimmed.as_bytes());
                    blocks.push(MdBlock::Image { alt, target, hash });
                    i += 1;
                    continue;
                }
        // Blockquote / GitHub Alert
        if trimmed.starts_with('>') {
            let mut qlines = Vec::new();
            let mut alert = None;
            while i < lines.len() && lines[i].trim().starts_with('>') {
                let body = lines[i].trim().trim_start_matches('>').trim();
                if qlines.is_empty() && alert.is_none() && body.starts_with("[!") && body.ends_with(']') {
                    alert = Some(body[2..body.len() - 1].to_string());
                } else {
                    qlines.push(body.to_string());
                }
                i += 1;
            }
            let hash = fnv1a_64(qlines.join("\n").as_bytes());
            blocks.push(MdBlock::Quote {
                alert,
                lines: qlines,
                hash,
            });
            continue;
        }
        // GFM Table
        if trimmed.contains('|') && i + 1 < lines.len() && is_table_sep(lines[i + 1]) {
            let headers = split_table_row(trimmed);
            i += 2;
            let mut rows = Vec::new();
            while i < lines.len() && lines[i].trim().contains('|') && !lines[i].trim().is_empty() {
                rows.push(split_table_row(lines[i].trim()));
                i += 1;
            }
            let hash = fnv1a_64(format!("{headers:?}{rows:?}").as_bytes());
            blocks.push(MdBlock::Table { headers, rows, hash });
            continue;
        }
        // Bullet / task / numbered list item
        if let Some((indent, marker, rest)) = parse_list_item(line) {
            let hash = fnv1a_64(line.as_bytes());
            blocks.push(MdBlock::Bullet {
                indent,
                marker,
                text: rest,
                hash,
            });
            i += 1;
            continue;
        }
        // Paragraph (coalesce contiguous plain lines)
        let mut para = vec![trimmed.to_string()];
        i += 1;
        while i < lines.len() {
            let nt = lines[i].trim();
            if nt.is_empty()
                || nt.starts_with('#')
                || nt.starts_with("```")
                || nt.starts_with('>')
                || parse_list_item(lines[i]).is_some()
            {
                break;
            }
            para.push(nt.to_string());
            i += 1;
        }
        let text = para.join(" ");
        let hash = fnv1a_64(text.as_bytes());
        blocks.push(MdBlock::Paragraph { text, hash });
    }
    (blocks, headings)
}

fn is_table_sep(line: &str) -> bool {
    let t = line.trim();
    t.contains('-') && t.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn split_table_row(line: &str) -> Vec<String> {
    let s = line.trim().trim_start_matches('|').trim_end_matches('|');
    s.split('|').map(|c| c.trim().to_string()).collect()
}

fn parse_list_item(line: &str) -> Option<(usize, String, String)> {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let t = line.trim_start();
    for p in ["- [x] ", "- [X] ", "- [ ] ", "- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(p) {
            let marker = match p {
                "- [x] " | "- [X] " => "☑",
                "- [ ] " => "☐",
                _ => "•",
            };
            return Some((indent / 2, marker.into(), rest.to_string()));
        }
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && t[digits..].starts_with(". ") {
        return Some((
            indent / 2,
            format!("{}.", &t[..digits]),
            t[digits + 2..].to_string(),
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_code_mermaid_tables_alerts_lists_and_images() {
        let md = "\
# Title

Intro line one
continued on line two.

---

> [!WARNING]
> Be careful here.

| ColA | ColB |
| --- | --- |
| 1 | 2 |

- [x] Done task
- [ ] Todo task
  1. Nested numbered

![diagram](./plot.png)

```rust
fn main() {}
```

```mermaid
graph TD
  A --> B
```
";
        let (blocks, headings) = parse_markdown(md);
        assert_eq!(headings.len(), 1);
        assert_eq!(headings[0].level, 1);
        assert_eq!(headings[0].title, "Title");

        assert!(matches!(&blocks[0], MdBlock::Heading { level: 1, text, .. } if text == "Title"));
        assert!(matches!(&blocks[1], MdBlock::Paragraph { text, .. } if text == "Intro line one continued on line two."));
        assert!(matches!(&blocks[2], MdBlock::Rule));
        assert!(matches!(&blocks[3], MdBlock::Quote { alert: Some(a), lines, .. } if a == "WARNING" && lines == &["Be careful here."]));
        assert!(matches!(&blocks[4], MdBlock::Table { headers, rows, .. } if headers == &["ColA", "ColB"] && rows == &[vec!["1", "2"]]));
        assert!(matches!(&blocks[5], MdBlock::Bullet { marker, text, .. } if marker == "☑" && text == "Done task"));
        assert!(matches!(&blocks[6], MdBlock::Bullet { marker, text, .. } if marker == "☐" && text == "Todo task"));
        assert!(matches!(&blocks[7], MdBlock::Bullet { indent: 1, marker, text, .. } if marker == "1." && text == "Nested numbered"));
        assert!(matches!(&blocks[8], MdBlock::Image { alt, target, .. } if alt == "diagram" && target == "./plot.png"));
        assert!(matches!(&blocks[9], MdBlock::Code { lang, lines, .. } if lang == "rust" && lines == &["fn main() {}"]));
        assert!(matches!(&blocks[10], MdBlock::Mermaid { src, .. } if src.contains("A --> B")));
    }
}
