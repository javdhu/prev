use crate::platform;
use crate::term::input::Rgb;

/// Owned RGBA8 framebuffer + anti-aliased 2D vector primitives, transforms,
/// Viridis colormaps, and visual diff helpers (zero external crates).
#[derive(Clone, Debug)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbaImage {
    pub fn new(width: u32, height: u32, fill: [u8; 4]) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
        for chunk in pixels.as_chunks_mut::<4>().0 {
            chunk.copy_from_slice(&fill);
        }
        Self {
            width: w,
            height: h,
            pixels,
        }
    }

    pub fn from_raw(width: u32, height: u32, pixels: Vec<u8>) -> Self {
        Self {
            width: width.max(1),
            height: height.max(1),
            pixels,
        }
    }

    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, c: [u8; 4]) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }
        let a = c[3] as u32;
        if a == 0 {
            return;
        }
        let off = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        if a == 255 {
            self.pixels[off..off + 4].copy_from_slice(&c);
            return;
        }
        let inv = 255 - a;
        let dst = &mut self.pixels[off..off + 4];
        dst[0] = ((c[0] as u32 * a + dst[0] as u32 * inv + 127) / 255) as u8;
        dst[1] = ((c[1] as u32 * a + dst[1] as u32 * inv + 127) / 255) as u8;
        dst[2] = ((c[2] as u32 * a + dst[2] as u32 * inv + 127) / 255) as u8;
        dst[3] = (a + (dst[3] as u32 * inv + 127) / 255).min(255) as u8;
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: [u8; 4]) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width as i32);
        let y1 = (y + h).min(self.height as i32);
        for py in y0..y1 {
            for px in x0..x1 {
                self.blend_pixel(px, py, c);
            }
        }
    }

    pub fn fill_rounded_rect(&mut self, x: i32, y: i32, w: i32, h: i32, r: i32, c: [u8; 4]) {
        let r = r.max(0).min(w / 2).min(h / 2);
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(self.width as i32);
        let y1 = (y + h).min(self.height as i32);
        let rf = r as f32;
        for py in y0..y1 {
            for px in x0..x1 {
                let lx = px - x;
                let ly = py - y;
                let dx = if lx < r {
                    (r - lx) as f32 - 0.5
                } else if lx >= w - r {
                    (lx - (w - r)) as f32 + 0.5
                } else {
                    0.0
                };
                let dy = if ly < r {
                    (r - ly) as f32 - 0.5
                } else if ly >= h - r {
                    (ly - (h - r)) as f32 + 0.5
                } else {
                    0.0
                };
                if dx > 0.0 && dy > 0.0 {
                    let dist = (dx * dx + dy * dy).sqrt();
                    let cov = (rf + 0.5 - dist).clamp(0.0, 1.0);
                    if cov > 0.0 {
                        self.blend_pixel(px, py, [c[0], c[1], c[2], (c[3] as f32 * cov) as u8]);
                    }
                } else {
                    self.blend_pixel(px, py, c);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn stroke_rounded_rect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        r: i32,
        thickness: f32,
        c: [u8; 4],
    ) {
        let r = r.max(0).min(w / 2).min(h / 2);
        let rf = r as f32;
        let t = thickness.max(1.0);
        let pad = t.ceil() as i32 + 1;
        let x0 = (x - pad).max(0);
        let y0 = (y - pad).max(0);
        let x1 = (x + w + pad).min(self.width as i32);
        let y1 = (y + h + pad).min(self.height as i32);
        let cx = x as f32 + w as f32 * 0.5;
        let cy = y as f32 + h as f32 * 0.5;
        let bx = (w as f32 * 0.5 - rf).max(0.0);
        let by = (h as f32 * 0.5 - rf).max(0.0);

        for py in y0..y1 {
            for px in x0..x1 {
                let qx = (px as f32 + 0.5 - cx).abs() - bx;
                let qy = (py as f32 + 0.5 - cy).abs() - by;
                let outside = (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - rf;
                let d = outside.abs() - t * 0.5;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, [c[0], c[1], c[2], (c[3] as f32 * cov) as u8]);
                }
            }
        }
    }

    pub fn draw_line_aa(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: [u8; 4]) {
        let half = (width.max(1.0)) * 0.5;
        let pad = (half + 1.5).ceil() as i32;
        let min_x = (x0.min(x1).floor() as i32 - pad).max(0);
        let max_x = (x0.max(x1).ceil() as i32 + pad).min(self.width as i32 - 1);
        let min_y = (y0.min(y1).floor() as i32 - pad).max(0);
        let max_y = (y0.max(y1).ceil() as i32 + pad).min(self.height as i32 - 1);
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len2 = dx * dx + dy * dy;

        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let fx = px as f32 + 0.5;
                let fy = py as f32 + 0.5;
                let t = if len2 < 1e-6 {
                    0.0
                } else {
                    (((fx - x0) * dx + (fy - y0) * dy) / len2).clamp(0.0, 1.0)
                };
                let cx = x0 + t * dx;
                let cy = y0 + t * dy;
                let dist = (fx - cx).hypot(fy - cy);
                let cov = (half + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, [c[0], c[1], c[2], (c[3] as f32 * cov) as u8]);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_dashed_line(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        dash: f32,
        gap: f32,
        c: [u8; 4],
    ) {
        let total = (x1 - x0).hypot(y1 - y0);
        if total < 1.0 {
            return;
        }
        let ux = (x1 - x0) / total;
        let uy = (y1 - y0) / total;
        let mut d = 0.0;
        while d < total {
            let end = (d + dash).min(total);
            self.draw_line_aa(
                x0 + ux * d,
                y0 + uy * d,
                x0 + ux * end,
                y0 + uy * end,
                width,
                c,
            );
            d += dash + gap;
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_arrow(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        dashed: bool,
        c: [u8; 4],
    ) {
        let len = (x1 - x0).hypot(y1 - y0);
        if len < 1.0 {
            return;
        }
        let ux = (x1 - x0) / len;
        let uy = (y1 - y0) / len;
        let head = (width * 4.5).clamp(7.0, 13.0);
        let bx = x1 - ux * (head * 0.75);
        let by = y1 - uy * (head * 0.75);
        if dashed {
            self.draw_dashed_line(x0, y0, bx, by, width, 6.0, 4.0, c);
        } else {
            self.draw_line_aa(x0, y0, bx, by, width, c);
        }
        let px = -uy;
        let py = ux;
        let p1 = (x1, y1);
        let p2 = (x1 - ux * head + px * (head * 0.45), y1 - uy * head + py * (head * 0.45));
        let p3 = (x1 - ux * head - px * (head * 0.45), y1 - uy * head - py * (head * 0.45));
        self.fill_triangle(p1, p2, p3, c);
    }

    pub fn fill_triangle(&mut self, p0: (f32, f32), p1: (f32, f32), p2: (f32, f32), c: [u8; 4]) {
        let min_x = (p0.0.min(p1.0).min(p2.0).floor() as i32).max(0);
        let max_x = (p0.0.max(p1.0).max(p2.0).ceil() as i32).min(self.width as i32 - 1);
        let min_y = (p0.1.min(p1.1).min(p2.1).floor() as i32).max(0);
        let max_y = (p0.1.max(p1.1).max(p2.1).ceil() as i32).min(self.height as i32 - 1);
        let edge = |a: (f32, f32), b: (f32, f32), p: (f32, f32)| -> f32 {
            (p.0 - a.0) * (b.1 - a.1) - (p.1 - a.1) * (b.0 - a.0)
        };
        let area = edge(p0, p1, p2);
        if area.abs() < 1e-4 {
            return;
        }
        let sign = if area > 0.0 { 1.0 } else { -1.0 };
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let p = (px as f32 + 0.5, py as f32 + 0.5);
                if edge(p0, p1, p) * sign >= 0.0
                    && edge(p1, p2, p) * sign >= 0.0
                    && edge(p2, p0, p) * sign >= 0.0
                {
                    self.blend_pixel(px, py, c);
                }
            }
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, c: [u8; 4]) {
        let min_x = ((cx - r - 1.0).floor() as i32).max(0);
        let max_x = ((cx + r + 1.0).ceil() as i32).min(self.width as i32 - 1);
        let min_y = ((cy - r - 1.0).floor() as i32).max(0);
        let max_y = ((cy + r + 1.0).ceil() as i32).min(self.height as i32 - 1);
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let dist = (px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy);
                let cov = (r + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, [c[0], c[1], c[2], (c[3] as f32 * cov) as u8]);
                }
            }
        }
    }

    pub fn stroke_circle(&mut self, cx: f32, cy: f32, r: f32, width: f32, c: [u8; 4]) {
        let half = width.max(1.0) * 0.5;
        let outer = r + half + 1.0;
        let min_x = ((cx - outer).floor() as i32).max(0);
        let max_x = ((cx + outer).ceil() as i32).min(self.width as i32 - 1);
        let min_y = ((cy - outer).floor() as i32).max(0);
        let max_y = ((cy + outer).ceil() as i32).min(self.height as i32 - 1);
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let dist = (px as f32 + 0.5 - cx).hypot(py as f32 + 0.5 - cy);
                let d = (dist - r).abs() - half;
                let cov = (0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, [c[0], c[1], c[2], (c[3] as f32 * cov) as u8]);
                }
            }
        }
    }

    pub fn blit(&mut self, dst_x: i32, dst_y: i32, src: &RgbaImage) {
        for sy in 0..src.height as i32 {
            let dy = dst_y + sy;
            if dy < 0 || dy >= self.height as i32 {
                continue;
            }
            for sx in 0..src.width as i32 {
                let dx = dst_x + sx;
                if dx < 0 || dx >= self.width as i32 {
                    continue;
                }
                let off = ((sy as usize) * (src.width as usize) + (sx as usize)) * 4;
                let c = [
                    src.pixels[off],
                    src.pixels[off + 1],
                    src.pixels[off + 2],
                    src.pixels[off + 3],
                ];
                self.blend_pixel(dx, dy, c);
            }
        }
    }

    /// Render text onto canvas using CoreText on macOS, falling back cleanly to crisp
    /// embedded 5x7 bitmap glyphs on Linux or headless environments.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_centered(
        &mut self,
        cx: i32,
        cy: i32,
        text: &str,
        pt_size: f64,
        bold: bool,
        color: Rgb,
        max_w: usize,
    ) {
        let rgba_u32 = ((color.r as u32) << 24)
            | ((color.g as u32) << 16)
            | ((color.b as u32) << 8)
            | 0xFF;
        if let Ok((px, tw, th)) = platform::render_text(text, pt_size, bold, rgba_u32, max_w) {
            let img = RgbaImage::from_raw(tw, th, px);
            self.blit(cx - (tw as i32) / 2, cy - (th as i32) / 2, &img);
            return;
        }
        let scale = ((pt_size / 8.0).round() as i32).clamp(1, 3);
        let tw = (text.chars().count() as i32) * 6 * scale;
        let th = 7 * scale;
        self.draw_bitmap_text(
            cx - tw / 2,
            cy - th / 2,
            text,
            scale,
            [color.r, color.g, color.b, 255],
        );
    }

    pub fn draw_bitmap_text(&mut self, x: i32, y: i32, text: &str, scale: i32, c: [u8; 4]) {
        let s = scale.max(1);
        let mut cx = x;
        for ch in text.chars() {
            let glyph = bitmap_5x7(ch);
            for (row, bits) in glyph.iter().enumerate() {
                for col in 0..5 {
                    if (bits >> (4 - col)) & 1 != 0 {
                        self.fill_rect(cx + col * s, y + (row as i32) * s, s, s, c);
                    }
                }
            }
            cx += 6 * s;
        }
    }

    pub fn rotate_90_cw(&self) -> Self {
        let nw = self.height;
        let nh = self.width;
        let mut out = vec![0u8; self.pixels.len()];
        for y in 0..self.height as usize {
            for x in 0..self.width as usize {
                let nx = (self.height as usize - 1) - y;
                let ny = x;
                let src_off = (y * self.width as usize + x) * 4;
                let dst_off = (ny * nw as usize + nx) * 4;
                out[dst_off..dst_off + 4].copy_from_slice(&self.pixels[src_off..src_off + 4]);
            }
        }
        Self {
            width: nw,
            height: nh,
            pixels: out,
        }
    }

    pub fn resize_bilinear(&self, new_w: u32, new_h: u32) -> Self {
        let nw = new_w.max(1);
        let nh = new_h.max(1);
        if nw == self.width && nh == self.height {
            return self.clone();
        }
        let mut out = vec![0u8; (nw as usize) * (nh as usize) * 4];
        let sx_ratio = self.width as f32 / nw as f32;
        let sy_ratio = self.height as f32 / nh as f32;
        for y in 0..nh {
            let fy = ((y as f32 + 0.5) * sy_ratio - 0.5).clamp(0.0, (self.height - 1) as f32);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(self.height as usize - 1);
            let wy = fy - y0 as f32;
            for x in 0..nw {
                let fx = ((x as f32 + 0.5) * sx_ratio - 0.5).clamp(0.0, (self.width - 1) as f32);
                let x0 = fx.floor() as usize;
                let x1 = (x0 + 1).min(self.width as usize - 1);
                let wx = fx - x0 as f32;
                let o00 = (y0 * self.width as usize + x0) * 4;
                let o10 = (y0 * self.width as usize + x1) * 4;
                let o01 = (y1 * self.width as usize + x0) * 4;
                let o11 = (y1 * self.width as usize + x1) * 4;
                let dst = ((y as usize) * (nw as usize) + (x as usize)) * 4;
                for ch in 0..4 {
                    let top = self.pixels[o00 + ch] as f32 * (1.0 - wx)
                        + self.pixels[o10 + ch] as f32 * wx;
                    let bot = self.pixels[o01 + ch] as f32 * (1.0 - wx)
                        + self.pixels[o11 + ch] as f32 * wx;
                    out[dst + ch] = (top * (1.0 - wy) + bot * wy).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        Self {
            width: nw,
            height: nh,
            pixels: out,
        }
    }
}

/// Amplified pixel-delta heatmap between two images (for visual QA / `prev --compare`).
pub fn pixel_diff(a: &RgbaImage, b: &RgbaImage) -> (RgbaImage, f32, u8) {
    let w = a.width.max(b.width);
    let h = a.height.max(b.height);
    let a_fit = if a.width == w && a.height == h {
        a.clone()
    } else {
        a.resize_bilinear(w, h)
    };
    let b_fit = if b.width == w && b.height == h {
        b.clone()
    } else {
        b.resize_bilinear(w, h)
    };
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut changed = 0u64;
    let mut max_d = 0u8;
    let total = (w as u64) * (h as u64);

    for i in 0..(total as usize) {
        let o = i * 4;
        let dr = a_fit.pixels[o].abs_diff(b_fit.pixels[o]);
        let dg = a_fit.pixels[o + 1].abs_diff(b_fit.pixels[o + 1]);
        let db = a_fit.pixels[o + 2].abs_diff(b_fit.pixels[o + 2]);
        let d = dr.max(dg).max(db);
        if d > 2 {
            changed += 1;
            max_d = max_d.max(d);
            // Hot magenta-yellow highlight for differences
            let amp = (d as u16 * 4).min(255) as u8;
            out[o] = 255;
            out[o + 1] = 255u8.saturating_sub(amp / 2);
            out[o + 2] = amp;
            out[o + 3] = 255;
        } else {
            // Dimmed grayscale context so differences jump out immediately
            let lum = ((a_fit.pixels[o] as u16 * 30
                + a_fit.pixels[o + 1] as u16 * 59
                + a_fit.pixels[o + 2] as u16 * 11)
                / 300) as u8;
            out[o] = lum;
            out[o + 1] = lum;
            out[o + 2] = lum;
            out[o + 3] = 255;
        }
    }
    let pct = if total > 0 {
        (changed as f32 * 100.0) / total as f32
    } else {
        0.0
    };
    (RgbaImage::from_raw(w, h, out), pct, max_d)
}

/// Perceptually uniform Viridis colormap (t in 0.0..=1.0) for `.npz` / `.pgm` scientific fields.
pub fn viridis(t: f32) -> [u8; 4] {
    const STOPS: [[u8; 3]; 5] = [
        [68, 1, 84],
        [59, 82, 139],
        [33, 145, 140],
        [94, 201, 98],
        [253, 231, 37],
    ];
    let u = t.clamp(0.0, 1.0) * 4.0;
    let i = (u.floor() as usize).min(3);
    let f = u - i as f32;
    let a = STOPS[i];
    let b = STOPS[i + 1];
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * f) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * f) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * f) as u8,
        255,
    ]
}

fn bitmap_5x7(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '?' => [0x0E, 0x11, 0x01, 0x06, 0x04, 0x00, 0x04],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        ' ' => [0; 7],
        _ => [0x00, 0x0E, 0x0A, 0x0A, 0x0E, 0x00, 0x00],
    }
}
