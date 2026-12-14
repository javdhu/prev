use crate::term::input::{Rgb, Theme};
use crate::term::screen::Style;

#[derive(Clone, Debug)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

/// Fast zero-dep lexical syntax highlighter covering 20+ languages with Rex's live theme.
pub fn highlight_line(line: &str, lang: &str, theme: &Theme) -> Vec<Span> {
    if lang == "Diff / Patch" {
        return highlight_diff_line(line, theme);
    }
    if lang == "Text" || lang == "Log" {
        return highlight_log_line(line, theme);
    }

    let comment_prefix = match lang {
        "Python" | "Shell" | "YAML" | "TOML" | "Ruby" => "#",
        "SQL" | "Lua" | "Lean" => "--",
        _ => "//",
    };

    let kw = keywords_for(lang);
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;

    let push = |spans: &mut Vec<Span>, txt: &str, style: Style| {
        if !txt.is_empty() {
            spans.push(Span {
                text: txt.to_string(),
                style,
            });
        }
    };

    while i < bytes.len() {
        let rest = &line[i..];
        // Line comment
        if !comment_prefix.is_empty() && rest.starts_with(comment_prefix) {
            push(&mut spans, rest, Style::plain().fg(theme.muted).italic());
            break;
        }
        let b = bytes[i];
        // String literal
        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b;
            let start = i;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            push(&mut spans, &line[start..i], Style::plain().fg(theme.green));
            continue;
        }
        // Numbers
        if b.is_ascii_digit() && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric()) {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_hexdigit()
                    || matches!(bytes[i], b'.' | b'_' | b'x' | b'X' | b'b' | b'o'))
            {
                i += 1;
            }
            push(&mut spans, &line[start..i], Style::plain().fg(theme.yellow));
            continue;
        }
        // Identifier / keyword / type
        if b.is_ascii_alphabetic() || b == b'_' || b == b'@' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let tok = &line[start..i];
            let style = if kw.contains(&tok) {
                Style::plain().fg(theme.magenta).bold()
            } else if tok.starts_with('@') || tok.ends_with('!') {
                Style::plain().fg(theme.cyan)
            } else if tok.chars().next().is_some_and(|c| c.is_ascii_uppercase()) {
                Style::plain().fg(theme.yellow)
            } else if bytes.get(i) == Some(&b'(') {
                Style::plain().fg(theme.accent)
            } else {
                Style::plain().fg(theme.fg)
            };
            push(&mut spans, tok, style);
            continue;
        }
        // Punctuation / whitespace run
        let start = i;
        let ch_len = line[i..].chars().next().map(char::len_utf8).unwrap_or(1);
        i += ch_len;
        push(&mut spans, &line[start..i], Style::plain().fg(theme.fg));
    }
    spans
}

fn highlight_diff_line(line: &str, theme: &Theme) -> Vec<Span> {
    let style = if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") {
        Style::plain().fg(theme.accent).bold()
    } else if line.starts_with("@@") {
        Style::plain().fg(theme.cyan).bold()
    } else if line.starts_with('+') {
        Style::plain()
            .fg(theme.green)
            .bg(if theme.dark { Rgb::new(22, 42, 30) } else { Rgb::new(226, 246, 232) })
    } else if line.starts_with('-') {
        Style::plain()
            .fg(theme.red)
            .bg(if theme.dark { Rgb::new(48, 22, 28) } else { Rgb::new(252, 230, 234) })
    } else {
        Style::plain().fg(theme.fg)
    };
    vec![Span {
        text: line.to_string(),
        style,
    }]
}

fn highlight_log_line(line: &str, theme: &Theme) -> Vec<Span> {
    let upper = line.to_ascii_uppercase();
    let style = if upper.contains("ERROR") || upper.contains("FATAL") || upper.contains("PANIC") {
        Style::plain().fg(theme.red).bold()
    } else if upper.contains("WARN") {
        Style::plain().fg(theme.yellow)
    } else if upper.contains("DEBUG") || upper.contains("TRACE") {
        Style::plain().fg(theme.muted)
    } else {
        Style::plain().fg(theme.fg)
    };
    vec![Span {
        text: line.to_string(),
        style,
    }]
}

fn keywords_for(lang: &str) -> &'static [&'static str] {
    match lang {
        "Rust" => &[
            "fn", "let", "mut", "pub", "struct", "enum", "impl", "trait", "for", "while", "loop",
            "if", "else", "match", "return", "use", "mod", "crate", "self", "Self", "const",
            "static", "type", "where", "unsafe", "extern", "async", "await", "move", "ref", "in",
            "as", "true", "false", "break", "continue",
        ],
        "Swift" => &[
            "func", "let", "var", "struct", "class", "enum", "protocol", "extension", "import",
            "public", "private", "internal", "fileprivate", "final", "static", "if", "else",
            "guard", "switch", "case", "default", "for", "while", "in", "return", "try", "catch",
            "throw", "throws", "async", "await", "nil", "true", "false", "self", "Self", "init",
        ],
        "Python" => &[
            "def", "class", "import", "from", "as", "if", "elif", "else", "for", "while", "in",
            "return", "yield", "try", "except", "finally", "with", "lambda", "pass", "break",
            "continue", "raise", "assert", "and", "or", "not", "is", "None", "True", "False",
            "async", "await",
        ],
        "TypeScript" | "JavaScript" => &[
            "function", "const", "let", "var", "class", "interface", "type", "enum", "import",
            "export", "from", "default", "if", "else", "for", "while", "switch", "case", "return",
            "async", "await", "try", "catch", "finally", "throw", "new", "this", "null",
            "undefined", "true", "false", "extends", "implements", "readonly",
        ],
        "Go" => &[
            "func", "package", "import", "type", "struct", "interface", "var", "const", "if",
            "else", "for", "range", "switch", "case", "default", "return", "defer", "go", "chan",
            "select", "map", "nil", "true", "false", "break", "continue",
        ],
        "SQL" => &[
            "SELECT", "FROM", "WHERE", "JOIN", "LEFT", "RIGHT", "INNER", "ON", "GROUP", "BY",
            "ORDER", "LIMIT", "OFFSET", "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE",
            "CREATE", "TABLE", "VIEW", "INDEX", "DROP", "ALTER", "AS", "AND", "OR", "NOT", "NULL",
            "DISTINCT", "HAVING", "UNION", "WITH", "select", "from", "where", "join", "order",
            "group", "by", "limit", "as", "and", "or", "not", "null",
        ],
        "Lua" => &[
            "local", "function", "end", "if", "then", "else", "elseif", "for", "in", "while", "do",
            "repeat", "until", "return", "and", "or", "not", "nil", "true", "false", "break",
        ],
        "Shell" => &[
            "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "case", "esac",
            "function", "local", "export", "return", "exit", "set", "unset", "true", "false",
        ],
        _ => &[
            "if", "else", "for", "while", "return", "class", "struct", "enum", "function", "def",
            "public", "private", "static", "const", "let", "var", "import", "true", "false", "null",
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_preserves_exact_line_text_and_classifies_tokens() {
        let theme = Theme::dark_default();
        let line = r#"pub fn count(n: usize) -> usize { let s = "hi \"there\""; n + 42 } // tail"#;
        let spans = highlight_line(line, "Rust", &theme);
        let rebuilt: String = spans.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(rebuilt, line);
        assert!(spans.iter().any(|s| s.text == "pub" && s.style.bold));
        assert!(spans.iter().any(|s| s.text == "42" && s.style.fg == Style::plain().fg(theme.yellow).fg));
        assert!(spans.iter().any(|s| s.text == "// tail" && s.style.italic));
    }

    #[test]
    fn highlight_handles_diff_and_log_lines() {
        let theme = Theme::dark_default();
        let added = highlight_line("+new line", "Diff / Patch", &theme);
        assert_eq!(added.len(), 1);
        assert_eq!(added[0].style.fg, Style::plain().fg(theme.green).fg);

        let removed = highlight_line("-old line", "Diff / Patch", &theme);
        assert_eq!(removed[0].style.fg, Style::plain().fg(theme.red).fg);

        let err_log = highlight_line("2026-12-14 ERROR connection reset", "Log", &theme);
        assert_eq!(err_log[0].style.fg, Style::plain().fg(theme.red).fg);
        assert!(err_log[0].style.bold);

        let py_comment = highlight_line("x = 1 # py comment", "Python", &theme);
        assert!(py_comment.iter().any(|s| s.text == "# py comment" && s.style.italic));
    }
}
