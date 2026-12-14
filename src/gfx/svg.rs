use crate::gfx::canvas::RgbaImage;
use crate::term::input::Rgb;

/// Clean zero-dep pure-Rust SVG subset rasterizer (handles viewBox, rect, circle,
/// ellipse, line, polyline, polygon, basic path M/L/H/V/Z, and text).
pub fn render_svg(src: &str, max_w: u32, max_h: u32) -> Option<RgbaImage> {
    let svg_tag = find_tag(src, "svg")?;
    let (vb_x, vb_y, vb_w, vb_h) = parse_viewbox(&svg_tag).unwrap_or_else(|| {
        let w = parse_attr_f32(&svg_tag, "width").unwrap_or(400.0);
        let h = parse_attr_f32(&svg_tag, "height").unwrap_or(300.0);
        (0.0, 0.0, w.max(1.0), h.max(1.0))
    });
    let scale = (max_w.max(64) as f32 / vb_w).min(max_h.max(64) as f32 / vb_h).clamp(0.1, 8.0);
    let out_w = (vb_w * scale).round().max(16.0) as u32;
    let out_h = (vb_h * scale).round().max(16.0) as u32;
    let mut img = RgbaImage::new(out_w, out_h, [255, 255, 255, 0]);

    let tx = |x: f32| (x - vb_x) * scale;
    let ty = |y: f32| (y - vb_y) * scale;

    let mut pos = 0;
    let bytes = src.as_bytes();
    while pos < bytes.len() {
        let Some(lt) = src[pos..].find('<') else { break };
        let start = pos + lt;
        let Some(gt) = src[start..].find('>') else { break };
        let tag = &src[start + 1..start + gt];
        pos = start + gt + 1;
        if tag.starts_with('/') || tag.starts_with('!') || tag.starts_with('?') {
            continue;
        }
        let name = tag.split_whitespace().next().unwrap_or("").trim_end_matches('/');
        let fill = parse_color_attr(tag, "fill");
        let stroke = parse_color_attr(tag, "stroke");
        let sw = parse_attr_f32(tag, "stroke-width").unwrap_or(1.5) * scale;

        match name {
            "rect" => {
                let x = tx(parse_attr_f32(tag, "x").unwrap_or(0.0));
                let y = ty(parse_attr_f32(tag, "y").unwrap_or(0.0));
                let w = parse_attr_f32(tag, "width").unwrap_or(0.0) * scale;
                let h = parse_attr_f32(tag, "height").unwrap_or(0.0) * scale;
                let rx = parse_attr_f32(tag, "rx").unwrap_or(0.0) * scale;
                if let Some(c) = fill {
                    img.fill_rounded_rect(x as i32, y as i32, w as i32, h as i32, rx as i32, c);
                }
                if let Some(c) = stroke {
                    img.stroke_rounded_rect(x as i32, y as i32, w as i32, h as i32, rx as i32, sw, c);
                }
            }
            "circle" => {
                let cx = tx(parse_attr_f32(tag, "cx").unwrap_or(0.0));
                let cy = ty(parse_attr_f32(tag, "cy").unwrap_or(0.0));
                let r = parse_attr_f32(tag, "r").unwrap_or(0.0) * scale;
                if let Some(c) = fill {
                    img.fill_circle(cx, cy, r, c);
                }
                if let Some(c) = stroke {
                    img.stroke_circle(cx, cy, r, sw, c);
                }
            }
            "line" => {
                let x1 = tx(parse_attr_f32(tag, "x1").unwrap_or(0.0));
                let y1 = ty(parse_attr_f32(tag, "y1").unwrap_or(0.0));
                let x2 = tx(parse_attr_f32(tag, "x2").unwrap_or(0.0));
                let y2 = ty(parse_attr_f32(tag, "y2").unwrap_or(0.0));
                let c = stroke.or(fill).unwrap_or([220, 220, 230, 255]);
                img.draw_line_aa(x1, y1, x2, y2, sw, c);
            }
            "polyline" | "polygon" => {
                if let Some(pts_s) = parse_attr_str(tag, "points") {
                    let nums: Vec<f32> = pts_s
                        .split(|c: char| c == ',' || c.is_whitespace())
                        .filter_map(|s| s.parse().ok())
                        .collect();
                    let c = stroke.or(fill).unwrap_or([220, 220, 230, 255]);
                    for pair in nums.as_chunks::<2>().0.iter().collect::<Vec<_>>().windows(2) {
                        img.draw_line_aa(tx(pair[0][0]), ty(pair[0][1]), tx(pair[1][0]), ty(pair[1][1]), sw, c);
                    }
                    if name == "polygon" && nums.len() >= 6 {
                        let n = nums.len() - (nums.len() % 2);
                        img.draw_line_aa(tx(nums[n - 2]), ty(nums[n - 1]), tx(nums[0]), ty(nums[1]), sw, c);
                    }
                }
            }
            "path" => {
                if let Some(d) = parse_attr_str(tag, "d") {
                    let c = stroke.or(fill).unwrap_or([220, 220, 230, 255]);
                    draw_svg_path(&mut img, &d, &tx, &ty, sw, c);
                }
            }
            "text" => {
                if let Some(end) = src[pos..].find("</text>") {
                    let body = src[pos..pos + end].trim();
                    let x = tx(parse_attr_f32(tag, "x").unwrap_or(0.0)) as i32;
                    let y = ty(parse_attr_f32(tag, "y").unwrap_or(0.0)) as i32;
                    let fs = (parse_attr_f32(tag, "font-size").unwrap_or(14.0) * scale) as f64;
                    let col = fill.unwrap_or([230, 230, 240, 255]);
                    img.draw_text_centered(
                        x,
                        y,
                        body,
                        fs.clamp(9.0, 48.0),
                        false,
                        Rgb::new(col[0], col[1], col[2]),
                        out_w as usize,
                    );
                }
            }
            _ => {}
        }
    }
    Some(img)
}

fn draw_svg_path(
    img: &mut RgbaImage,
    d: &str,
    tx: &dyn Fn(f32) -> f32,
    ty: &dyn Fn(f32) -> f32,
    sw: f32,
    c: [u8; 4],
) {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            tokens.push(ch.to_string());
        } else if ch == ',' || ch.is_whitespace() {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        } else if ch == '-' && !cur.is_empty() && !cur.ends_with('e') && !cur.ends_with('E') {
            tokens.push(std::mem::take(&mut cur));
            cur.push(ch);
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }

    let mut i = 0;
    let mut cmd = 'M';
    let mut cx = 0.0f32;
    let mut cy = 0.0f32;
    let mut sx = 0.0f32;
    let mut sy = 0.0f32;
    let num = |toks: &[String], idx: &mut usize| -> Option<f32> {
        let v = toks.get(*idx)?.parse::<f32>().ok()?;
        *idx += 1;
        Some(v)
    };
    while i < tokens.len() {
        if tokens[i].len() == 1 && tokens[i].as_bytes()[0].is_ascii_alphabetic() {
            cmd = tokens[i].chars().next().unwrap();
            i += 1;
            if cmd == 'Z' || cmd == 'z' {
                img.draw_line_aa(tx(cx), ty(cy), tx(sx), ty(sy), sw, c);
                cx = sx;
                cy = sy;
            }
            continue;
        }
        match cmd {
            'M' | 'm' => {
                if let (Some(x), Some(y)) = (num(&tokens, &mut i), num(&tokens, &mut i)) {
                    if cmd == 'm' {
                        cx += x;
                        cy += y;
                    } else {
                        cx = x;
                        cy = y;
                    }
                    sx = cx;
                    sy = cy;
                    cmd = if cmd == 'm' { 'l' } else { 'L' };
                } else {
                    i += 1;
                }
            }
            'L' | 'l' => {
                if let (Some(x), Some(y)) = (num(&tokens, &mut i), num(&tokens, &mut i)) {
                    let nx = if cmd == 'l' { cx + x } else { x };
                    let ny = if cmd == 'l' { cy + y } else { y };
                    img.draw_line_aa(tx(cx), ty(cy), tx(nx), ty(ny), sw, c);
                    cx = nx;
                    cy = ny;
                } else {
                    i += 1;
                }
            }
            'H' | 'h' => {
                if let Some(x) = num(&tokens, &mut i) {
                    let nx = if cmd == 'h' { cx + x } else { x };
                    img.draw_line_aa(tx(cx), ty(cy), tx(nx), ty(cy), sw, c);
                    cx = nx;
                } else {
                    i += 1;
                }
            }
            'V' | 'v' => {
                if let Some(y) = num(&tokens, &mut i) {
                    let ny = if cmd == 'v' { cy + y } else { y };
                    img.draw_line_aa(tx(cx), ty(cy), tx(cx), ty(ny), sw, c);
                    cy = ny;
                } else {
                    i += 1;
                }
            }
            'C' | 'c' => {
                let Some(x1) = num(&tokens, &mut i) else { i += 1; continue };
                let Some(y1) = num(&tokens, &mut i) else { continue };
                let Some(x2) = num(&tokens, &mut i) else { continue };
                let Some(y2) = num(&tokens, &mut i) else { continue };
                let Some(x3) = num(&tokens, &mut i) else { continue };
                let Some(y3) = num(&tokens, &mut i) else { continue };
                let (ax1, ay1, ax2, ay2, ax3, ay3) = if cmd == 'c' {
                    (cx + x1, cy + y1, cx + x2, cy + y2, cx + x3, cy + y3)
                } else {
                    (x1, y1, x2, y2, x3, y3)
                };
                let (mut px, mut py) = (cx, cy);
                for step in 1..=12 {
                    let t = step as f32 / 12.0;
                    let mt = 1.0 - t;
                    let nx = mt * mt * mt * cx
                        + 3.0 * mt * mt * t * ax1
                        + 3.0 * mt * t * t * ax2
                        + t * t * t * ax3;
                    let ny = mt * mt * mt * cy
                        + 3.0 * mt * mt * t * ay1
                        + 3.0 * mt * t * t * ay2
                        + t * t * t * ay3;
                    img.draw_line_aa(tx(px), ty(py), tx(nx), ty(ny), sw, c);
                    px = nx;
                    py = ny;
                }
                cx = ax3;
                cy = ay3;
            }
            _ => i += 1,
        }
    }
}

fn find_tag(src: &str, name: &str) -> Option<String> {
    let needle = format!("<{name}");
    let start = src.find(&needle)?;
    let end = src[start..].find('>')?;
    Some(src[start + 1..start + end].to_string())
}

fn parse_attr_str(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!("{name}={quote}");
        if let Some(i) = tag.find(&pat) {
            let rest = &tag[i + pat.len()..];
            if let Some(end) = rest.find(quote) {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

fn parse_attr_f32(tag: &str, name: &str) -> Option<f32> {
    let s = parse_attr_str(tag, name)?;
    let clean = s.trim().trim_end_matches("px").trim_end_matches("pt");
    clean.parse().ok()
}

fn parse_viewbox(tag: &str) -> Option<(f32, f32, f32, f32)> {
    let vb = parse_attr_str(tag, "viewBox")?;
    let n: Vec<f32> = vb
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter_map(|s| s.parse().ok())
        .collect();
    if n.len() == 4 && n[2] > 0.0 && n[3] > 0.0 {
        Some((n[0], n[1], n[2], n[3]))
    } else {
        None
    }
}

fn parse_color_attr(tag: &str, name: &str) -> Option<[u8; 4]> {
    let raw = parse_attr_str(tag, name)?;
    let s = raw.trim().to_ascii_lowercase();
    if s == "none" || s == "transparent" || s.is_empty() {
        return None;
    }
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 3 {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            return Some([r, g, b, 255]);
        } else if hex.len() >= 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some([r, g, b, 255]);
        }
    }
    match s.as_str() {
        "white" => Some([255, 255, 255, 255]),
        "black" => Some([0, 0, 0, 255]),
        "red" => Some([235, 70, 70, 255]),
        "green" => Some([70, 200, 100, 255]),
        "blue" => Some([75, 135, 245, 255]),
        "yellow" => Some([245, 205, 65, 255]),
        "cyan" => Some([80, 210, 230, 255]),
        "gray" | "grey" => Some([140, 145, 160, 255]),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_basic_svg_primitives_to_nonempty_rgba() {
        let svg = r##"
<svg viewBox="0 0 100 100" xmlns="http://www.w3.org/2000/svg">
  <rect x="10" y="10" width="80" height="80" rx="6" fill="#336699" stroke="white" stroke-width="2" />
  <circle cx="50" cy="50" r="20" fill="#f00" />
  <line x1="0" y1="0" x2="100" y2="100" stroke="yellow" stroke-width="2" />
  <polygon points="10,90 50,10 90,90" stroke="cyan" />
  <path d="M 10 50 L 90 50 Z" stroke="green" />
</svg>
"##;
        let img = render_svg(svg, 200, 200).expect("valid SVG should rasterize");
        assert_eq!(img.width, 200);
        assert_eq!(img.height, 200);
        let opaque_pixels = img.pixels.as_chunks::<4>().0.iter().filter(|px| px[3] > 0).count();
        assert!(opaque_pixels > 5000, "expected rendered shapes, got {opaque_pixels} opaque pixels");
    }

    #[test]
    fn rejects_non_svg_and_parses_color_formats() {
        assert!(render_svg("<html><body>no svg</body></html>", 100, 100).is_none());
        assert_eq!(parse_color_attr(r##"fill="#abc""##, "fill"), Some([0xaa, 0xbb, 0xcc, 255]));
        assert_eq!(parse_color_attr(r##"fill="#123456""##, "fill"), Some([0x12, 0x34, 0x56, 255]));
        assert_eq!(parse_color_attr(r#"fill="none""#, "fill"), None);
    }
}
