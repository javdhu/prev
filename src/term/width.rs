/// Control-byte sanitization + display-width measurement for terminal text.
/// Strips C0/C1/ESC control bytes so untrusted files/filenames/PDF text can never
/// inject escape sequences into Rex.
pub fn sanitize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\t' => out.push_str("    "),
            '\n' | '\r' => out.push(' '),
            c if (c as u32) < 0x20 || c as u32 == 0x7F || (0x80..=0x9F).contains(&(c as u32)) => {}
            c => out.push(c),
        }
    }
    out
}

/// Terminal column width of a single Unicode scalar value (fast table covering
/// combining marks, East Asian Wide/Fullwidth, and common emoji).
pub fn char_width(c: char) -> usize {
    let cp = c as u32;
    if cp < 0x20 || cp == 0x7F || (0x80..=0x9F).contains(&cp) {
        return 0;
    }
    if cp < 0x0300 {
        return 1;
    }
    // Zero-width combining marks, variation selectors, ZWJ
    if matches!(
        cp,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0711
            | 0x0730..=0x074A
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x206F
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xFEFF
            | 0xE0100..=0xE01EF
    ) {
        return 0;
    }
    // Wide (East Asian Wide, CJK, Fullwidth, Emoji blocks)
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2329..=0x232A
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1FAFF
            | 0x20000..=0x3FFFD
    ) {
        return 2;
    }
    1
}

pub fn str_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

/// Truncate a string to fit within `max_cols`, appending `…` if truncated.
pub fn truncate_cols(s: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    let clean = sanitize(s);
    if str_width(&clean) <= max_cols {
        return clean;
    }
    let mut out = String::new();
    let mut used = 0usize;
    let limit = max_cols.saturating_sub(1);
    for ch in clean.chars() {
        let w = char_width(ch);
        if used + w > limit {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_escape_injection() {
        let evil = "ok\x1b]52;c;ZXZpbA==\x07\x1b_Ga=d\x1b\\end";
        let s = sanitize(evil);
        assert!(!s.contains('\x1b'));
        assert!(!s.contains('\x07'));
        assert!(s.starts_with("ok"));
        assert!(s.ends_with("end"));
    }

    #[test]
    fn width_handles_cjk_and_combining() {
        assert_eq!(str_width("abc"), 3);
        assert_eq!(str_width("a\u{0301}b"), 2);
        assert_eq!(str_width("日本"), 4);
    }
}
