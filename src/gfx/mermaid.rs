use crate::gfx::canvas::RgbaImage;
use crate::term::input::Theme;
use std::collections::{HashMap, VecDeque};

/// Owned pure-Rust Mermaid parser, Sugiyama/sequence/pie layout engine, and Retina RGBA rasterizer.
/// Zero JS runtime, zero browser, zero external crates.
pub fn render_mermaid(src: &str, theme: &Theme, max_px_w: u32) -> Option<RgbaImage> {
    let first = src
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("%%"))?;
    let lower = first.to_ascii_lowercase();
    if lower.starts_with("sequencediagram") {
        render_sequence(src, theme, max_px_w)
    } else if lower.starts_with("pie") {
        render_pie(src, theme, max_px_w)
    } else if lower.starts_with("graph")
        || lower.starts_with("flowchart")
        || lower.starts_with("statediagram")
        || lower.starts_with("classdiagram")
        || lower.starts_with("erdiagram")
    {
        render_flowchart(src, theme, max_px_w)
    } else {
        None
    }
}

/// Text fallback when Kitty Graphics Protocol is unavailable.
pub fn render_mermaid_ascii(src: &str) -> Vec<String> {
    let mut out = vec!["┌─ mermaid ─────────────────────────────────┐".to_string()];
    for line in src.lines() {
        let t = line.trim();
        if !t.is_empty() && !t.starts_with("%%") {
            out.push(format!("│ {t}"));
        }
    }
    out.push("└───────────────────────────────────────────┘".to_string());
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeShape {
    Rect,
    Rounded,
    Diamond,
    Circle,
}

struct Node {
    id: String,
    label: String,
    shape: NodeShape,
}

struct Edge {
    from: usize,
    to: usize,
    label: String,
    dashed: bool,
}

fn render_flowchart(src: &str, theme: &Theme, max_px_w: u32) -> Option<RgbaImage> {
    let mut horizontal = false;
    let mut nodes: Vec<Node> = Vec::new();
    let mut idx_by_id: HashMap<String, usize> = HashMap::new();
    let mut edges: Vec<Edge> = Vec::new();

    let get_or_add = |raw: &str, nodes: &mut Vec<Node>, map: &mut HashMap<String, usize>| -> Option<usize> {
        let (id, label, shape) = parse_node_token(raw)?;
        if let Some(&idx) = map.get(&id) {
            if label != id && nodes[idx].label == nodes[idx].id {
                nodes[idx].label = label;
                nodes[idx].shape = shape;
            }
            return Some(idx);
        }
        let idx = nodes.len();
        nodes.push(Node {
            id: id.clone(),
            label,
            shape,
        });
        map.insert(id, idx);
        Some(idx)
    };

    for line in src.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("%%") {
            continue;
        }
        let low = t.to_ascii_lowercase();
        if low.starts_with("graph ") || low.starts_with("flowchart ") {
            if low.contains(" lr") || low.contains(" rl") {
                horizontal = true;
            }
            continue;
        }
        if low.starts_with("statediagram")
            || low.starts_with("subgraph")
            || low == "end"
            || low.starts_with("classdef ")
            || low.starts_with("style ")
            || low.starts_with("linkstyle ")
            || low.starts_with("direction ")
        {
            if low == "direction lr" {
                horizontal = true;
            }
            continue;
        }

        if let Some((lhs, rhs, label, dashed)) = split_edge_line(t) {
            if let (Some(u), Some(v)) = (
                get_or_add(lhs, &mut nodes, &mut idx_by_id),
                get_or_add(rhs, &mut nodes, &mut idx_by_id),
            ) {
                edges.push(Edge {
                    from: u,
                    to: v,
                    label,
                    dashed,
                });
            }
        } else {
            let _ = get_or_add(t, &mut nodes, &mut idx_by_id);
        }
    }

    if nodes.is_empty() {
        return None;
    }

    // Layered topological ranking (Sugiyama phase 1)
    let n = nodes.len();
    let mut indeg = vec![0usize; n];
    let mut adj = vec![Vec::<usize>::new(); n];
    for e in &edges {
        if e.from != e.to {
            adj[e.from].push(e.to);
            indeg[e.to] += 1;
        }
    }
    let mut rank = vec![0usize; n];
    let mut q: VecDeque<usize> = (0..n).filter(|&i| indeg[i] == 0).collect();
    if q.is_empty() {
        q.push_back(0);
    }
    let mut visited = 0;
    while let Some(u) = q.pop_front() {
        visited += 1;
        for &v in &adj[u] {
            if rank[v] < rank[u] + 1 {
                rank[v] = (rank[u] + 1).min(n);
            }
            if indeg[v] > 0 {
                indeg[v] -= 1;
                if indeg[v] == 0 {
                    q.push_back(v);
                }
            }
        }
        if visited > n * 3 {
            break;
        }
    }

    let max_rank = rank.iter().copied().max().unwrap_or(0);
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); max_rank + 1];
    for (i, &r) in rank.iter().enumerate() {
        layers[r].push(i);
    }

    // Auto-flip horizontal -> vertical if too wide for narrow split/iPhone!
    let max_lbl_chars = edges
        .iter()
        .map(|e| e.label.chars().count())
        .max()
        .unwrap_or(0) as i32;
    let box_w = 188i32;
    let box_h = 56i32;
    let horiz_gap_x = if max_lbl_chars > 0 {
        (max_lbl_chars * 9 + 34).clamp(104, 176)
    } else {
        64
    };
    let pad = 34i32;

    if horizontal
        && ((layers.len() as i32) * (box_w + horiz_gap_x) - horiz_gap_x + pad * 2) as u32
            > max_px_w + 220
    {
        horizontal = false;
    }

    let gap_x = if horizontal { horiz_gap_x } else { 64i32 };
    let gap_y = if !horizontal && max_lbl_chars > 0 {
        76i32
    } else {
        64i32
    };

    let max_layer_len = layers.iter().map(Vec::len).max().unwrap_or(1) as i32;
    let (img_w, img_h) = if horizontal {
        (
            (layers.len() as i32) * (box_w + gap_x) - gap_x + pad * 2,
            max_layer_len * (box_h + gap_y) - gap_y + pad * 2,
        )
    } else {
        (
            max_layer_len * (box_w + gap_x) - gap_x + pad * 2,
            (layers.len() as i32) * (box_h + gap_y) - gap_y + pad * 2,
        )
    };

    let mut pos = vec![(0i32, 0i32); n];
    for (li, layer) in layers.iter().enumerate() {
        let count = layer.len() as i32;
        for (pi, &ni) in layer.iter().enumerate() {
            if horizontal {
                let x = pad + (li as i32) * (box_w + gap_x);
                let span = count * box_h + (count - 1) * gap_y;
                let y = (img_h - span) / 2 + (pi as i32) * (box_h + gap_y);
                pos[ni] = (x, y);
            } else {
                let span = count * box_w + (count - 1) * gap_x;
                let x = (img_w - span) / 2 + (pi as i32) * (box_w + gap_x);
                let y = pad + (li as i32) * (box_h + gap_y);
                pos[ni] = (x, y);
            }
        }
    }

    let bg = [theme.bg.r, theme.bg.g, theme.bg.b, 255];
    let fill = [theme.surface.r, theme.surface.g, theme.surface.b, 255];
    let border = [theme.accent.r, theme.accent.g, theme.accent.b, 255];
    let edge_c = [theme.muted.r, theme.muted.g, theme.muted.b, 255];
    let mut img = RgbaImage::new(img_w.max(200) as u32, img_h.max(120) as u32, bg);

    // Pass 1: draw edge arrows
    let mut edge_labels: Vec<(i32, i32, String)> = Vec::new();
    for e in &edges {
        let (x0, y0) = pos[e.from];
        let (x1, y1) = pos[e.to];
        let (sx, sy, ex, ey) = if horizontal {
            (
                (x0 + box_w) as f32,
                (y0 + box_h / 2) as f32,
                x1 as f32,
                (y1 + box_h / 2) as f32,
            )
        } else {
            (
                (x0 + box_w / 2) as f32,
                (y0 + box_h) as f32,
                (x1 + box_w / 2) as f32,
                y1 as f32,
            )
        };
        img.draw_arrow(sx, sy, ex, ey, 2.2, e.dashed, edge_c);
        if !e.label.is_empty() {
            let mx = ((sx + ex) * 0.5) as i32;
            let mut my = ((sy + ey) * 0.5) as i32;
            if horizontal && (sy - ey).abs() < 4.0 {
                my -= 17;
            }
            edge_labels.push((mx, my, e.label.clone()));
        }
    }

    // Pass 2: draw nodes
    for (i, node) in nodes.iter().enumerate() {
        let (x, y) = pos[i];
        let r = match node.shape {
            NodeShape::Rounded | NodeShape::Circle => 18,
            NodeShape::Diamond => 24,
            NodeShape::Rect => 8,
        };
        let nb = if node.shape == NodeShape::Diamond {
            [theme.yellow.r, theme.yellow.g, theme.yellow.b, 255]
        } else {
            border
        };
        img.fill_rounded_rect(x, y, box_w, box_h, r, fill);
        img.stroke_rounded_rect(x, y, box_w, box_h, r, 2.0, nb);
        img.draw_text_centered(
            x + box_w / 2,
            y + box_h / 2,
            &node.label,
            14.0,
            true,
            theme.fg,
            (box_w - 16) as usize,
        );
    }

    // Pass 3: draw edge label pills on top of arrows without colliding with nodes
    for (mx, my, label) in edge_labels {
        let lw = (label.chars().count() as i32 * 8 + 16).clamp(44, 168);
        img.fill_rounded_rect(mx - lw / 2, my - 11, lw, 22, 6, bg);
        img.draw_text_centered(mx, my, &label, 12.0, false, theme.yellow, lw as usize);
    }

    if img.width > max_px_w && max_px_w > 120 {
        let nh = ((img.height as f64) * (max_px_w as f64 / img.width as f64)).round() as u32;
        return Some(img.resize_bilinear(max_px_w, nh.max(40)));
    }
    Some(img)
}

fn render_sequence(src: &str, theme: &Theme, max_px_w: u32) -> Option<RgbaImage> {
    let mut actors: Vec<String> = Vec::new();
    let mut msgs: Vec<(usize, usize, String, bool)> = Vec::new();
    let ensure_actor = |name: &str, list: &mut Vec<String>| -> usize {
        let clean = name.trim().to_string();
        if let Some(i) = list.iter().position(|a| a == &clean) {
            i
        } else {
            list.push(clean);
            list.len() - 1
        }
    };

    for line in src.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with("%%") || t.to_ascii_lowercase().starts_with("sequencediagram") {
            continue;
        }
        if let Some(rest) = t.strip_prefix("participant ").or_else(|| t.strip_prefix("actor ")) {
            let name = rest.split(" as ").next().unwrap_or(rest).trim();
            let _ = ensure_actor(name, &mut actors);
            continue;
        }
        for sep in ["-->>", "->>", "-->", "->"] {
            if let Some((lhs, rest)) = t.split_once(sep) {
                let (rhs, msg) = rest.split_once(':').unwrap_or((rest, ""));
                let u = ensure_actor(lhs, &mut actors);
                let v = ensure_actor(rhs, &mut actors);
                msgs.push((u, v, msg.trim().to_string(), sep.starts_with("--")));
                break;
            }
        }
    }
    if actors.is_empty() {
        return None;
    }

    let col_w = 190i32;
    let pad = 32i32;
    let head_h = 44i32;
    let step_h = 48i32;
    let img_w = (actors.len() as i32 * col_w + pad * 2).max(320);
    let img_h = head_h + (msgs.len().max(1) as i32) * step_h + pad * 2 + 24;

    let bg = [theme.bg.r, theme.bg.g, theme.bg.b, 255];
    let fill = [theme.surface.r, theme.surface.g, theme.surface.b, 255];
    let border = [theme.accent.r, theme.accent.g, theme.accent.b, 255];
    let line_c = [theme.border.r, theme.border.g, theme.border.b, 255];
    let msg_c = [theme.cyan.r, theme.cyan.g, theme.cyan.b, 255];
    let mut img = RgbaImage::new(img_w as u32, img_h as u32, bg);

    let center_x = |idx: usize| -> i32 { pad + (idx as i32) * col_w + col_w / 2 };

    // Lifelines + participant headers
    for (i, name) in actors.iter().enumerate() {
        let cx = center_x(i);
        img.draw_dashed_line(
            cx as f32,
            (pad + head_h) as f32,
            cx as f32,
            (img_h - pad) as f32,
            1.6,
            6.0,
            5.0,
            line_c,
        );
        let bw = (col_w - 28).max(90);
        img.fill_rounded_rect(cx - bw / 2, pad, bw, head_h, 8, fill);
        img.stroke_rounded_rect(cx - bw / 2, pad, bw, head_h, 8, 2.0, border);
        img.draw_text_centered(cx, pad + head_h / 2, name, 14.0, true, theme.fg, (bw - 12) as usize);
    }

    for (mi, (u, v, label, dashed)) in msgs.iter().enumerate() {
        let y = pad + head_h + 26 + (mi as i32) * step_h;
        let x0 = center_x(*u) as f32;
        let x1 = center_x(*v) as f32;
        if u == v {
            img.stroke_rounded_rect(x0 as i32, y - 8, 44, 24, 6, 2.0, msg_c);
        } else {
            img.draw_arrow(x0, y as f32, x1, y as f32, 2.2, *dashed, msg_c);
        }
        if !label.is_empty() {
            let mx = ((x0 + x1) * 0.5) as i32;
            img.draw_text_centered(mx, y - 14, label, 12.5, false, theme.fg, 240);
        }
    }

    if img.width > max_px_w && max_px_w > 120 {
        let nh = ((img.height as f64) * (max_px_w as f64 / img.width as f64)).round() as u32;
        return Some(img.resize_bilinear(max_px_w, nh.max(40)));
    }
    Some(img)
}

fn render_pie(src: &str, theme: &Theme, max_px_w: u32) -> Option<RgbaImage> {
    let mut slices: Vec<(String, f64)> = Vec::new();
    for line in src.lines() {
        let t = line.trim();
        if let Some((k, v)) = t.split_once(':') {
            let label = k.trim().trim_matches('"').to_string();
            if let Ok(val) = v.trim().parse::<f64>()
                && val > 0.0 && !label.is_empty() {
                    slices.push((label, val));
                }
        }
    }
    if slices.is_empty() {
        return None;
    }
    let total: f64 = slices.iter().map(|s| s.1).sum();
    let colors = [
        theme.accent,
        theme.green,
        theme.yellow,
        theme.magenta,
        theme.cyan,
        theme.red,
    ];
    let img_w = max_px_w.clamp(360, 620);
    let img_h = 260u32;
    let mut img = RgbaImage::new(img_w, img_h, [theme.bg.r, theme.bg.g, theme.bg.b, 255]);
    let cx = 130.0f32;
    let cy = 130.0f32;
    let rad = 96.0f32;

    for py in 0..img_h as i32 {
        for px in 0..img_w as i32 {
            let dx = px as f32 + 0.5 - cx;
            let dy = py as f32 + 0.5 - cy;
            let dist = dx.hypot(dy);
            if dist <= rad + 0.5 {
                let cov = (rad + 0.5 - dist).clamp(0.0, 1.0);
                let mut ang = dy.atan2(dx) as f64 + std::f64::consts::FRAC_PI_2;
                if ang < 0.0 {
                    ang += std::f64::consts::TAU;
                }
                let frac = ang / std::f64::consts::TAU;
                let mut acc = 0.0;
                let mut col = colors[0];
                for (si, (_, v)) in slices.iter().enumerate() {
                    acc += v / total;
                    if frac <= acc {
                        col = colors[si % colors.len()];
                        break;
                    }
                }
                img.blend_pixel(px, py, [col.r, col.g, col.b, (255.0 * cov) as u8]);
            }
        }
    }

    for (si, (label, val)) in slices.iter().take(8).enumerate() {
        let col = colors[si % colors.len()];
        let ly = 36 + (si as i32) * 26;
        img.fill_rounded_rect(260, ly - 7, 14, 14, 3, [col.r, col.g, col.b, 255]);
        let txt = format!("{label} ({:.1}%)", (*val / total) * 100.0);
        img.draw_text_centered(390, ly, &txt, 13.0, false, theme.fg, 220);
    }
    Some(img)
}

fn split_edge_line(line: &str) -> Option<(&str, &str, String, bool)> {
    // Handle `A -->|label| B`, `A -.->|label| B`, `A -- label --> B`, `A --> B`
    for (op, dashed) in [
        ("-.->", true),
        ("==>", false),
        ("-->", false),
        ("---", false),
        ("->", false),
    ] {
        if let Some((lhs, rest)) = line.split_once(op) {
            let mut rhs = rest.trim();
            let mut label = String::new();
            if let Some(after_pipe) = rhs.strip_prefix('|')
                && let Some((lbl, tail)) = after_pipe.split_once('|') {
                    label = lbl.trim().to_string();
                    rhs = tail.trim();
                }
            if !lhs.trim().is_empty() && !rhs.is_empty() {
                return Some((lhs.trim(), rhs, label, dashed));
            }
        }
    }
    None
}

fn parse_node_token(raw: &str) -> Option<(String, String, NodeShape)> {
    let s = raw.trim().trim_end_matches(';');
    if s.is_empty() {
        return None;
    }
    for (open, close, shape) in [
        ("((", "))", NodeShape::Circle),
        ("[(", ")]", NodeShape::Rounded),
        ("[", "]", NodeShape::Rect),
        ("(", ")", NodeShape::Rounded),
        ("{", "}", NodeShape::Diamond),
    ] {
        if let Some(i) = s.find(open) {
            let id = s[..i].trim();
            let rest = &s[i + open.len()..];
            let label = rest
                .rfind(close)
                .map(|j| &rest[..j])
                .unwrap_or(rest)
                .trim()
                .trim_matches('"')
                .replace("\\n", " ");
            let final_id = if id.is_empty() { label.clone() } else { id.to_string() };
            let final_lbl = if label.is_empty() { final_id.clone() } else { label };
            return Some((final_id, final_lbl, shape));
        }
    }
    let id = s.split_whitespace().next()?.to_string();
    Some((id.clone(), id, NodeShape::Rect))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_flowchart_and_sequence_to_rgba() {
        let theme = Theme::dark_default();
        let flow = "flowchart TD\n  A[Agent] -->|open| B(Preview)\n  B --> C{Render}";
        let img = render_mermaid(flow, &theme, 800).unwrap();
        assert!(img.width >= 200 && img.height >= 120);

        let seq = "sequenceDiagram\n  Agent->>Prev: open file.pdf\n  Prev-->>Agent: ok";
        let img2 = render_mermaid(seq, &theme, 800).unwrap();
        assert!(img2.width >= 320 && img2.height >= 120);
    }
}
