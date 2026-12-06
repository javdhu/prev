use crate::term::input::Rgb;
use crate::term::kgp::{self, PLACEHOLDER};
use crate::term::width::{char_width, sanitize};
use std::fmt::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[derive(Default)]
pub enum Color {
    #[default]
    Default,
    Rgb(Rgb),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
}


impl Style {
    pub const fn plain() -> Self {
        Self {
            fg: Color::Default,
            bg: Color::Default,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
        }
    }

    pub const fn fg(mut self, c: Rgb) -> Self {
        self.fg = Color::Rgb(c);
        self
    }

    pub const fn bg(mut self, c: Rgb) -> Self {
        self.bg = Color::Rgb(c);
        self
    }

    pub const fn bold(mut self) -> Self {
        self.bold = true;
        self
    }

    pub const fn dim(mut self) -> Self {
        self.dim = true;
        self
    }

    pub const fn italic(mut self) -> Self {
        self.italic = true;
        self
    }

    pub const fn underline(mut self) -> Self {
        self.underline = true;
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cell {
    pub sym: String,
    pub style: Style,
    /// True for the trailing half of a 2-column CJK/emoji glyph
    pub wide_cont: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            sym: " ".into(),
            style: Style::plain(),
            wide_cont: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Rect {
    pub const fn new(x: u16, y: u16, w: u16, h: u16) -> Self {
        Self { x, y, w, h }
    }

    pub const fn contains(self, col: u16, row: u16) -> bool {
        col >= self.x && col < self.x + self.w && row >= self.y && row < self.y + self.h
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HitAction {
    PrevItem,
    NextItem,
    ZoomOut,
    ZoomIn,
    ZoomFit,
    ToggleRail,
    ToggleInspector,
    ToggleCompare,
    Close,
    SelectDoc(usize),
    SelectRail(usize),
    CanvasTap,
}

#[derive(Clone, Debug)]
pub struct HitRect {
    pub rect: Rect,
    pub action: HitAction,
}

/// Owned 2D cell grid + incremental ANSI diff emitter with first-class DEC 2026 sync
/// framing, Kitty Unicode placeholder row helper, and clickable/tappable hit-regions.
pub struct Screen {
    pub cols: u16,
    pub rows: u16,
    cells: Vec<Cell>,
    prev: Vec<Cell>,
    force_full: bool,
    pub hits: Vec<HitRect>,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Self {
        let n = (cols as usize) * (rows as usize);
        Self {
            cols,
            rows,
            cells: vec![Cell::default(); n],
            prev: vec![Cell::default(); n],
            force_full: true,
            hits: Vec::new(),
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(1);
        let rows = rows.max(1);
        if self.cols == cols && self.rows == rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        let n = (cols as usize) * (rows as usize);
        self.cells = vec![Cell::default(); n];
        self.prev = vec![Cell::default(); n];
        self.force_full = true;
    }

    pub fn invalidate(&mut self) {
        self.force_full = true;
    }

    pub fn clear(&mut self, style: Style) {
        self.hits.clear();
        for c in &mut self.cells {
            c.sym.clear();
            c.sym.push(' ');
            c.style = style;
            c.wide_cont = false;
        }
    }

    pub fn fill_rect(&mut self, r: Rect, ch: char, style: Style) {
        let y_end = (r.y + r.h).min(self.rows);
        let x_end = (r.x + r.w).min(self.cols);
        for y in r.y..y_end {
            for x in r.x..x_end {
                let idx = (y as usize) * (self.cols as usize) + (x as usize);
                let cell = &mut self.cells[idx];
                cell.sym.clear();
                cell.sym.push(ch);
                cell.style = style;
                cell.wide_cont = false;
            }
        }
    }

    pub fn put_str(&mut self, x: u16, y: u16, max_w: u16, text: &str, style: Style) -> u16 {
        if y >= self.rows || x >= self.cols || max_w == 0 {
            return 0;
        }
        let clean = sanitize(text);
        let limit = (x + max_w).min(self.cols);
        let mut cx = x;
        for ch in clean.chars() {
            let w = char_width(ch) as u16;
            if w == 0 {
                // Attach combining mark to preceding cell if possible
                if cx > x {
                    let idx = (y as usize) * (self.cols as usize) + ((cx - 1) as usize);
                    self.cells[idx].sym.push(ch);
                }
                continue;
            }
            if cx + w > limit {
                break;
            }
            let idx = (y as usize) * (self.cols as usize) + (cx as usize);
            let cell = &mut self.cells[idx];
            cell.sym.clear();
            cell.sym.push(ch);
            cell.style = style;
            cell.wide_cont = false;
            if w == 2 && cx + 1 < limit {
                let idx2 = idx + 1;
                let c2 = &mut self.cells[idx2];
                c2.sym.clear();
                c2.style = style;
                c2.wide_cont = true;
            }
            cx += w;
        }
        cx - x
    }

    /// Draw a single row of Kitty Unicode placeholder cells (`U+10EEEE`) for `image_id`
    /// at `(x, y)` spanning `width` columns representing virtual image row `img_row`.
    pub fn put_kgp_placeholder_row(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        image_id: u32,
        img_row: u16,
    ) {
        if y >= self.rows || x >= self.cols || width == 0 {
            return;
        }
        let fg = Rgb::new(
            ((image_id >> 16) & 0xff) as u8,
            ((image_id >> 8) & 0xff) as u8,
            (image_id & 0xff) as u8,
        );
        // Explicitly isolate placeholder cells: no modifiers, default bg, 24-bit ID in fg.
        let style = Style::plain().fg(fg);
        let end = (x + width).min(self.cols);
        for (i, cx) in (x..end).enumerate() {
            let idx = (y as usize) * (self.cols as usize) + (cx as usize);
            let cell = &mut self.cells[idx];
            cell.sym.clear();
            if i == 0 {
                cell.sym.push_str(&kgp::placeholder_first_cell(img_row));
            } else {
                cell.sym.push(PLACEHOLDER);
            }
            cell.style = style;
            cell.wide_cont = false;
        }
    }

    /// Render an RGBA8 image into the cell grid via Unicode half-blocks (`▀`) as a graceful
    /// fallback when Kitty Graphics Protocol is unavailable.
    pub fn put_halfblock_image(&mut self, r: Rect, rgba: &[u8], img_w: u32, img_h: u32) {
        if r.w == 0 || r.h == 0 || img_w == 0 || img_h == 0 {
            return;
        }
        let px_w = r.w as usize;
        let px_h = (r.h as usize) * 2;
        let sample = |sx: usize, sy: usize| -> Rgb {
            let ix = ((sx as u64 * img_w as u64) / px_w as u64).min(img_w as u64 - 1) as usize;
            let iy = ((sy as u64 * img_h as u64) / px_h as u64).min(img_h as u64 - 1) as usize;
            let off = (iy * img_w as usize + ix) * 4;
            if off + 3 < rgba.len() {
                Rgb::new(rgba[off], rgba[off + 1], rgba[off + 2])
            } else {
                Rgb::new(0, 0, 0)
            }
        };
        let y_end = (r.y + r.h).min(self.rows);
        let x_end = (r.x + r.w).min(self.cols);
        for (dy, y) in (r.y..y_end).enumerate() {
            for (dx, x) in (r.x..x_end).enumerate() {
                let top = sample(dx, dy * 2);
                let bot = sample(dx, dy * 2 + 1);
                let idx = (y as usize) * (self.cols as usize) + (x as usize);
                let cell = &mut self.cells[idx];
                cell.sym.clear();
                cell.sym.push('▀');
                cell.style = Style::plain().fg(top).bg(bot);
                cell.wide_cont = false;
            }
        }
    }

    pub fn draw_box(&mut self, r: Rect, title: &str, border_style: Style, fill_style: Style) {
        if r.w < 2 || r.h < 2 {
            return;
        }
        self.fill_rect(r, ' ', fill_style);
        let x2 = r.x + r.w - 1;
        let y2 = r.y + r.h - 1;
        self.put_str(r.x, r.y, 1, "╭", border_style);
        self.put_str(x2, r.y, 1, "╮", border_style);
        self.put_str(r.x, y2, 1, "╰", border_style);
        self.put_str(x2, y2, 1, "╯", border_style);
        for x in (r.x + 1)..x2 {
            self.put_str(x, r.y, 1, "─", border_style);
            self.put_str(x, y2, 1, "─", border_style);
        }
        for y in (r.y + 1)..y2 {
            self.put_str(r.x, y, 1, "│", border_style);
            self.put_str(x2, y, 1, "│", border_style);
        }
        if !title.is_empty() && r.w > 6 {
            let label = format!(" {} ", title);
            self.put_str(r.x + 2, r.y, r.w - 4, &label, fill_style.bold());
        }
    }

    pub fn add_hit(&mut self, rect: Rect, action: HitAction) {
        self.hits.push(HitRect { rect, action });
    }

    pub fn hit_test(&self, col: u16, row: u16) -> Option<HitAction> {
        for h in self.hits.iter().rev() {
            if h.rect.contains(col, row) {
                return Some(h.action.clone());
            }
        }
        None
    }

    /// Emit minimal ANSI diff into `out` (caller wraps with DEC 2026 sync output).
    pub fn flush_diff(&mut self, out: &mut Vec<u8>) {
        let mut s = String::with_capacity(4096);
        let mut last_style: Option<Style> = None;
        let mut cur_x: u16 = u16::MAX;
        let mut cur_y: u16 = u16::MAX;

        for y in 0..self.rows {
            for x in 0..self.cols {
                let idx = (y as usize) * (self.cols as usize) + (x as usize);
                if !self.force_full && self.cells[idx] == self.prev[idx] {
                    continue;
                }
                let cell = &self.cells[idx];
                if cell.wide_cont {
                    continue;
                }
                if cur_y != y || cur_x != x {
                    let _ = write!(s, "\x1b[{};{}H", y + 1, x + 1);
                    cur_y = y;
                    cur_x = x;
                }
                if last_style != Some(cell.style) {
                    write_sgr(&mut s, cell.style);
                    last_style = Some(cell.style);
                }
                s.push_str(&cell.sym);
                cur_x = cur_x.saturating_add(1);
            }
        }
        if !s.is_empty() {
            s.push_str("\x1b[0m");
            out.extend_from_slice(s.as_bytes());
        }
        self.prev.clone_from(&self.cells);
        self.force_full = false;
    }
}

fn write_sgr(out: &mut String, st: Style) {
    out.push_str("\x1b[0");
    if st.bold {
        out.push_str(";1");
    }
    if st.dim {
        out.push_str(";2");
    }
    if st.italic {
        out.push_str(";3");
    }
    if st.underline {
        out.push_str(";4");
    }
    match st.fg {
        Color::Default => out.push_str(";39"),
        Color::Rgb(c) => {
            let _ = write!(out, ";38;2;{};{};{}", c.r, c.g, c.b);
        }
    }
    match st.bg {
        Color::Default => out.push_str(";49"),
        Color::Rgb(c) => {
            let _ = write!(out, ";48;2;{};{};{}", c.r, c.g, c.b);
        }
    }
    out.push('m');
}

/// Copy UTF-8 text to clipboard via OSC 52 (works across local, remote Rex, and iOS).
pub fn osc52_copy(out: &mut Vec<u8>, text: &str) {
    let b64 = kgp::base64_encode(text.as_bytes());
    out.extend_from_slice(b"\x1b]52;c;");
    out.extend_from_slice(b64.as_bytes());
    out.extend_from_slice(b"\x1b\\");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_emits_only_changed_cells_and_default_bg() {
        let mut sc = Screen::new(10, 3);
        sc.clear(Style::plain());
        let mut out1 = Vec::new();
        sc.flush_diff(&mut out1);
        assert!(!out1.is_empty());

        let mut out2 = Vec::new();
        sc.flush_diff(&mut out2);
        assert!(out2.is_empty());

        sc.put_str(2, 1, 5, "hi", Style::plain().fg(Rgb::new(10, 20, 30)));
        let mut out3 = Vec::new();
        sc.flush_diff(&mut out3);
        let s = String::from_utf8(out3).unwrap();
        assert!(s.contains("\x1b[2;3H"));
        assert!(s.contains(";49m"));
        assert!(s.contains("hi"));
    }
}
