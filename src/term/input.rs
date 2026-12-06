use crate::sys::posix;
use std::io::Write;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub fn is_light(self) -> bool {
        (self.r as u32 * 299 + self.g as u32 * 587 + self.b as u32 * 114) > 128_000
    }

    pub fn parse_xcolor(s: &str) -> Option<Self> {
        let s = s.trim();
        let rest = s.strip_prefix("rgb:")?;
        let mut parts = rest.split('/');
        let parse_chan = |h: &str| -> Option<u8> {
            let v = u32::from_str_radix(h.trim(), 16).ok()?;
            match h.trim().len() {
                1 => Some((v * 17) as u8),
                2 => Some(v as u8),
                3 => Some((v >> 4) as u8),
                4 => Some((v >> 8) as u8),
                _ => None,
            }
        };
        Some(Self::new(
            parse_chan(parts.next()?)?,
            parse_chan(parts.next()?)?,
            parse_chan(parts.next()?)?,
        ))
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub dark: bool,
    pub fg: Rgb,
    pub bg: Rgb,
    pub surface: Rgb,
    pub surface_alt: Rgb,
    pub border: Rgb,
    pub muted: Rgb,
    pub accent: Rgb,
    pub accent_bg: Rgb,
    pub green: Rgb,
    pub red: Rgb,
    pub yellow: Rgb,
    pub cyan: Rgb,
    pub magenta: Rgb,
    pub palette: [Rgb; 16],
}

impl Theme {
    pub fn dark_default() -> Self {
        let palette = [
            Rgb::new(30, 32, 40),
            Rgb::new(235, 111, 146),
            Rgb::new(156, 207, 216),
            Rgb::new(246, 193, 119),
            Rgb::new(110, 168, 254),
            Rgb::new(196, 167, 231),
            Rgb::new(137, 220, 235),
            Rgb::new(224, 222, 244),
            Rgb::new(110, 106, 134),
            Rgb::new(243, 139, 168),
            Rgb::new(166, 227, 161),
            Rgb::new(249, 226, 175),
            Rgb::new(137, 180, 250),
            Rgb::new(203, 166, 247),
            Rgb::new(148, 226, 213),
            Rgb::new(245, 245, 250),
        ];
        Self {
            dark: true,
            fg: Rgb::new(228, 231, 239),
            bg: Rgb::new(18, 20, 26),
            surface: Rgb::new(24, 27, 34),
            surface_alt: Rgb::new(32, 36, 46),
            border: Rgb::new(48, 53, 66),
            muted: Rgb::new(124, 132, 152),
            accent: Rgb::new(126, 178, 255),
            accent_bg: Rgb::new(34, 46, 68),
            green: Rgb::new(138, 208, 150),
            red: Rgb::new(234, 122, 138),
            yellow: Rgb::new(242, 198, 122),
            cyan: Rgb::new(124, 202, 218),
            magenta: Rgb::new(194, 158, 242),
            palette,
        }
    }

    pub fn light_default() -> Self {
        let mut t = Self::dark_default();
        t.dark = false;
        t.fg = Rgb::new(28, 30, 38);
        t.bg = Rgb::new(250, 250, 252);
        t.surface = Rgb::new(242, 243, 247);
        t.surface_alt = Rgb::new(233, 235, 242);
        t.border = Rgb::new(212, 216, 226);
        t.muted = Rgb::new(114, 120, 136);
        t.accent = Rgb::new(28, 102, 214);
        t.accent_bg = Rgb::new(222, 234, 252);
        t.green = Rgb::new(26, 128, 62);
        t.red = Rgb::new(196, 44, 64);
        t.yellow = Rgb::new(168, 110, 10);
        t.cyan = Rgb::new(18, 122, 144);
        t.magenta = Rgb::new(132, 62, 192);
        t
    }

    pub fn adapt_from_bg_fg(&mut self, bg: Option<Rgb>, fg: Option<Rgb>) {
        if let Some(bg) = bg {
            let light = bg.is_light();
            if light != !self.dark {
                *self = if light {
                    Self::light_default()
                } else {
                    Self::dark_default()
                };
            }
            self.bg = bg;
            // Subtle, quiet elevation ramp (OpenCode / Ghostty / macOS Preview feel):
            // avoid heavy gray slabs; separate chrome with whisper-quiet surface shifts.
            if light {
                self.surface = Rgb::new(
                    bg.r.saturating_sub(7),
                    bg.g.saturating_sub(7),
                    bg.b.saturating_sub(6),
                );
                self.surface_alt = Rgb::new(
                    bg.r.saturating_sub(15),
                    bg.g.saturating_sub(15),
                    bg.b.saturating_sub(13),
                );
                self.border = Rgb::new(
                    bg.r.saturating_sub(34),
                    bg.g.saturating_sub(33),
                    bg.b.saturating_sub(28),
                );
            } else {
                self.surface = Rgb::new(
                    bg.r.saturating_add(7),
                    bg.g.saturating_add(8),
                    bg.b.saturating_add(10),
                );
                self.surface_alt = Rgb::new(
                    bg.r.saturating_add(15),
                    bg.g.saturating_add(17),
                    bg.b.saturating_add(21),
                );
                self.border = Rgb::new(
                    bg.r.saturating_add(30),
                    bg.g.saturating_add(33),
                    bg.b.saturating_add(40),
                );
                self.accent_bg = Rgb::new(
                    bg.r.saturating_add(16),
                    bg.g.saturating_add(26),
                    bg.b.saturating_add(44),
                );
            }
        }
        if let Some(fg) = fg {
            self.fg = fg;
        }
    }
}

#[derive(Clone, Debug)]
pub struct TermCaps {
    pub kitty_graphics: bool,
    pub cell_w_px: u16,
    pub cell_h_px: u16,
    pub has_osc_bg: bool,
    pub theme: Theme,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(char),
    Alt(char),
    Enter,
    Esc,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseKind {
    Down(u8),
    Up(u8),
    Drag(u8),
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MouseEvent {
    pub kind: MouseKind,
    /// 0-based terminal column (or derived from pixel x when SGR 1016 is active)
    pub col: u16,
    /// 0-based terminal row
    pub row: u16,
    /// Exact pixel coordinate if SGR 1016 reported it
    pub px_x: Option<u16>,
    pub px_y: Option<u16>,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TermEvent {
    Key(Key),
    Mouse(MouseEvent),
    Resize {
        cols: u16,
        rows: u16,
        xpx: u16,
        ypx: u16,
    },
    ThemeChanged {
        dark: bool,
    },
    OscColor {
        is_bg: bool,
        rgb: Rgb,
    },
}

/// Single-shot DA1-terminated startup capability probe (~2ms on Rex, 180ms hard cap).
pub fn probe_caps(fd: i32) -> TermCaps {
    let mut out = std::io::stdout();
    // Query theme (OSC 10/11 + DEC 2031), cell pixels (CSI 16 t), Kitty Graphics (a=q), and DA1 sentinel.
    let _ = out.write_all(
        b"\x1b]10;?\x1b\\\x1b]11;?\x1b\\\x1b[?996n\x1b[16t\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\\x1b[c",
    );
    let _ = out.flush();

    let deadline = Instant::now() + Duration::from_millis(180);
    let mut buf = Vec::with_capacity(512);
    let mut tmp = [0u8; 2048];
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        let ms = left.as_millis().clamp(1, 50) as i32;
        if let Ok(true) = posix::poll_fd(fd, ms)
            && let Ok(n) = posix::read_fd(fd, &mut tmp) {
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&tmp[..n]);
                if has_da1(&buf) {
                    break;
                }
            }
    }
    parse_probe_reply(&buf, fd)
}

fn has_da1(buf: &[u8]) -> bool {
    let s = String::from_utf8_lossy(buf);
    s.match_indices("\x1b[?").any(|(i, _)| {
        let rest = &s[i + 3..];
        let end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == ';'))
            .unwrap_or(rest.len());
        end > 0 && rest[end..].starts_with('c')
    })
}

pub fn parse_probe_reply(buf: &[u8], fd: i32) -> TermCaps {
    let s = String::from_utf8_lossy(buf);
    let no_gfx = std::env::var("PREV_NO_GRAPHICS").ok().as_deref() == Some("1");
    let kitty_graphics = !no_gfx && s.contains("\x1b_Gi=31;OK");

    let mut theme = Theme::dark_default();
    if s.contains("\x1b[?997;2n") {
        theme = Theme::light_default();
    }
    let mut fg = None;
    let mut bg = None;
    for part in s.split('\x07').flat_map(|p| p.split("\x1b\\")) {
        if let Some(idx) = part.rfind("\x1b]") {
            let osc = &part[idx + 2..];
            if let Some(v) = osc.strip_prefix("10;") {
                fg = Rgb::parse_xcolor(v);
            } else if let Some(v) = osc.strip_prefix("11;") {
                bg = Rgb::parse_xcolor(v);
            }
        }
    }
    theme.adapt_from_bg_fg(bg, fg);

    let mut cell_w_px = 10u16;
    let mut cell_h_px = 20u16;
    if let Some(idx) = s.find("\x1b[6;") {
        let rest = &s[idx + 4..];
        if let Some(end) = rest.find('t')
            && let Some((h_s, w_s)) = rest[..end].split_once(';')
                && let (Ok(h), Ok(w)) = (h_s.parse::<u16>(), w_s.parse::<u16>())
                    && w > 0 && h > 0 {
                        cell_w_px = w;
                        cell_h_px = h;
                    }
    } else if let Ok(ws) = posix::winsize(fd)
        && ws.cols > 0 && ws.rows > 0 && ws.xpixel > 0 && ws.ypixel > 0 {
            cell_w_px = (ws.xpixel / ws.cols).max(4);
            cell_h_px = (ws.ypixel / ws.rows).max(8);
        }

    TermCaps {
        kitty_graphics,
        cell_w_px,
        cell_h_px,
        has_osc_bg: bg.is_some(),
        theme,
    }
}

/// Incremental VT input parser handling UTF-8, CSI arrows, Kitty keyboard (`CSI code;mods u`),
/// SGR 1006 / 1016 pixel mouse, DEC 2048 in-band resize, and DEC 2031 theme notifications.
pub struct VtParser {
    buf: Vec<u8>,
    pub cell_w_px: u16,
    pub cell_h_px: u16,
    pub pixel_mouse: bool,
}

impl VtParser {
    pub fn new(cell_w_px: u16, cell_h_px: u16, pixel_mouse: bool) -> Self {
        Self {
            buf: Vec::with_capacity(256),
            cell_w_px: cell_w_px.max(1),
            cell_h_px: cell_h_px.max(1),
            pixel_mouse,
        }
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<TermEvent> {
        self.buf.extend_from_slice(bytes);
        let mut events = Vec::new();
        loop {
            if self.buf.is_empty() {
                break;
            }
            match self.next_event() {
                ParseStep::Event(ev, consumed) => {
                    self.buf.drain(..consumed);
                    events.push(ev);
                }
                ParseStep::Drop(consumed) => {
                    self.buf.drain(..consumed);
                }
                ParseStep::NeedMore => break,
            }
        }
        events
    }

    /// Flush lone pending ESC after a short idle timeout.
    pub fn flush_pending_esc(&mut self) -> Option<TermEvent> {
        if self.buf == [0x1b] {
            self.buf.clear();
            return Some(TermEvent::Key(Key::Esc));
        }
        None
    }

    fn next_event(&mut self) -> ParseStep {
        let b0 = self.buf[0];
        if b0 == 0x1b {
            if self.buf.len() == 1 {
                return ParseStep::NeedMore;
            }
            let b1 = self.buf[1];
            match b1 {
                b'[' => return self.parse_csi(),
                b'O' => {
                    if self.buf.len() < 3 {
                        return ParseStep::NeedMore;
                    }
                    let ev = match self.buf[2] {
                        b'A' => Some(Key::Up),
                        b'B' => Some(Key::Down),
                        b'C' => Some(Key::Right),
                        b'D' => Some(Key::Left),
                        b'H' => Some(Key::Home),
                        b'F' => Some(Key::End),
                        _ => None,
                    };
                    return match ev {
                        Some(k) => ParseStep::Event(TermEvent::Key(k), 3),
                        None => ParseStep::Drop(3),
                    };
                }
                b'_' | b']' | b'P' => {
                    // Parse OSC 10/11 color replies; skip other APC / OSC / DCS replies until ST or BEL
                    for i in 2..self.buf.len() {
                        let (end, consumed) = if self.buf[i] == 0x07 {
                            (i, i + 1)
                        } else if self.buf[i] == 0x1b
                            && i + 1 < self.buf.len()
                            && self.buf[i + 1] == b'\\'
                        {
                            (i, i + 2)
                        } else {
                            continue;
                        };
                        if b1 == b']' {
                            let osc = String::from_utf8_lossy(&self.buf[2..end]);
                            if let Some(v) = osc.strip_prefix("10;")
                                && let Some(rgb) = Rgb::parse_xcolor(v)
                            {
                                return ParseStep::Event(
                                    TermEvent::OscColor { is_bg: false, rgb },
                                    consumed,
                                );
                            }
                            if let Some(v) = osc.strip_prefix("11;")
                                && let Some(rgb) = Rgb::parse_xcolor(v)
                            {
                                return ParseStep::Event(
                                    TermEvent::OscColor { is_bg: true, rgb },
                                    consumed,
                                );
                            }
                        }
                        return ParseStep::Drop(consumed);
                    }
                    if self.buf.len() > 8192 {
                        return ParseStep::Drop(self.buf.len());
                    }
                    return ParseStep::NeedMore;
                }
                0x1b => return ParseStep::Event(TermEvent::Key(Key::Esc), 1),
                c if (0x20..0x7f).contains(&c) => {
                    return ParseStep::Event(TermEvent::Key(Key::Alt(c as char)), 2);
                }
                _ => return ParseStep::Drop(2),
            }
        }

        match b0 {
            b'\r' | b'\n' => ParseStep::Event(TermEvent::Key(Key::Enter), 1),
            b'\t' => ParseStep::Event(TermEvent::Key(Key::Tab), 1),
            0x7f | 0x08 => ParseStep::Event(TermEvent::Key(Key::Backspace), 1),
            1..=26 => {
                let ch = (b'a' + (b0 - 1)) as char;
                ParseStep::Event(TermEvent::Key(Key::Ctrl(ch)), 1)
            }
            0x20..=0x7e => ParseStep::Event(TermEvent::Key(Key::Char(b0 as char)), 1),
            _ => {
                // Multi-byte UTF-8
                let need = if b0 & 0xE0 == 0xC0 {
                    2
                } else if b0 & 0xF0 == 0xE0 {
                    3
                } else if b0 & 0xF8 == 0xF0 {
                    4
                } else {
                    return ParseStep::Drop(1);
                };
                if self.buf.len() < need {
                    return ParseStep::NeedMore;
                }
                if let Ok(s) = std::str::from_utf8(&self.buf[..need])
                    && let Some(ch) = s.chars().next() {
                        return ParseStep::Event(TermEvent::Key(Key::Char(ch)), need);
                    }
                ParseStep::Drop(1)
            }
        }
    }

    fn parse_csi(&mut self) -> ParseStep {
        let end = self.buf[2..]
            .iter()
            .position(|&b| (0x40..=0x7e).contains(&b))
            .map(|rel| rel + 2);
        let Some(end_idx) = end else {
            if self.buf.len() > 256 {
                return ParseStep::Drop(self.buf.len());
            }
            return ParseStep::NeedMore;
        };
        let final_b = self.buf[end_idx];
        let params = String::from_utf8_lossy(&self.buf[2..end_idx]).into_owned();
        let consumed = end_idx + 1;

        // SGR mouse (1006 cell or 1016 pixel): CSI < btn ; x ; y M/m
        if let Some(rest) = params.strip_prefix('<') {
            if final_b == b'M' || final_b == b'm' {
                let parts: Vec<u16> = rest.split(';').filter_map(|p| p.parse().ok()).collect();
                if parts.len() == 3 {
                    let cb = parts[0];
                    let raw_x = parts[1];
                    let raw_y = parts[2];
                    let shift = (cb & 4) != 0;
                    let alt = (cb & 8) != 0;
                    let ctrl = (cb & 16) != 0;
                    let motion = (cb & 32) != 0;
                    let wheel = (cb & 64) != 0;
                    let btn = (cb & 3) as u8;
                    let kind = if wheel {
                        match btn {
                            0 => MouseKind::WheelUp,
                            1 => MouseKind::WheelDown,
                            2 => MouseKind::WheelLeft,
                            _ => MouseKind::WheelRight,
                        }
                    } else if final_b == b'm' {
                        MouseKind::Up(btn)
                    } else if motion {
                        MouseKind::Drag(btn)
                    } else {
                        MouseKind::Down(btn)
                    };
                    let (col, row, px_x, px_y) = if self.pixel_mouse {
                        let c = raw_x / self.cell_w_px.max(1);
                        let r = raw_y / self.cell_h_px.max(1);
                        (c, r, Some(raw_x), Some(raw_y))
                    } else {
                        (raw_x.saturating_sub(1), raw_y.saturating_sub(1), None, None)
                    };
                    return ParseStep::Event(
                        TermEvent::Mouse(MouseEvent {
                            kind,
                            col,
                            row,
                            px_x,
                            px_y,
                            shift,
                            ctrl,
                            alt,
                        }),
                        consumed,
                    );
                }
            }
            return ParseStep::Drop(consumed);
        }

        // DEC 2048 in-band resize: CSI 48 ; rows ; cols ; hpx ; wpx t
        if final_b == b't' && params.starts_with("48;") {
            let nums: Vec<u16> = params.split(';').filter_map(|p| p.parse().ok()).collect();
            if nums.len() >= 5 {
                let rows = nums[1].max(1);
                let cols = nums[2].max(1);
                let ypx = nums[3];
                let xpx = nums[4];
                if xpx > 0 && ypx > 0 {
                    self.cell_w_px = (xpx / cols).max(1);
                    self.cell_h_px = (ypx / rows).max(1);
                }
                return ParseStep::Event(
                    TermEvent::Resize {
                        cols,
                        rows,
                        xpx,
                        ypx,
                    },
                    consumed,
                );
            }
            return ParseStep::Drop(consumed);
        }

        // DEC 2031 color scheme notification: CSI ? 997 ; 1/2 n
        if final_b == b'n' && params.starts_with("?997;") {
            let dark = !params.ends_with(";2");
            return ParseStep::Event(TermEvent::ThemeChanged { dark }, consumed);
        }

        // Kitty keyboard protocol: CSI code[:shifted] [; mods] u
        if final_b == b'u' {
            let mut segs = params.split(';');
            let code_part = segs.next().unwrap_or("");
            let code_sub: Vec<u32> = code_part
                .split(':')
                .filter_map(|s| s.parse::<u32>().ok())
                .collect();
            let mods_raw = segs
                .next()
                .and_then(|m| m.split(':').next())
                .and_then(|m| m.parse::<u32>().ok())
                .unwrap_or(1);
            let mods = mods_raw.saturating_sub(1);
            let shift = (mods & 1) != 0;
            let alt = (mods & 2) != 0;
            let ctrl = (mods & 4) != 0;
            if let Some(&cp) = code_sub.first() {
                let key = match cp {
                    27 => Some(Key::Esc),
                    13 => Some(Key::Enter),
                    9 => Some(if shift { Key::BackTab } else { Key::Tab }),
                    127 | 8 => Some(Key::Backspace),
                    c => {
                        let effective = if shift && code_sub.len() >= 2 && code_sub[1] > 0 {
                            code_sub[1]
                        } else {
                            c
                        };
                        char::from_u32(effective).map(|ch| {
                            if ctrl {
                                Key::Ctrl(ch.to_ascii_lowercase())
                            } else if alt {
                                Key::Alt(ch)
                            } else {
                                Key::Char(ch)
                            }
                        })
                    }
                };
                if let Some(k) = key {
                    return ParseStep::Event(TermEvent::Key(k), consumed);
                }
            }
            return ParseStep::Drop(consumed);
        }

        // Standard CSI navigation keys
        let first_num = params
            .split(';')
            .next()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        let key = match final_b {
            b'A' => Some(Key::Up),
            b'B' => Some(Key::Down),
            b'C' => Some(Key::Right),
            b'D' => Some(Key::Left),
            b'H' => Some(Key::Home),
            b'F' => Some(Key::End),
            b'Z' => Some(Key::BackTab),
            b'~' => match first_num {
                1 | 7 => Some(Key::Home),
                3 => Some(Key::Delete),
                4 | 8 => Some(Key::End),
                5 => Some(Key::PageUp),
                6 => Some(Key::PageDown),
                _ => None,
            },
            _ => None,
        };
        match key {
            Some(k) => ParseStep::Event(TermEvent::Key(k), consumed),
            None => ParseStep::Drop(consumed),
        }
    }
}

enum ParseStep {
    Event(TermEvent, usize),
    Drop(usize),
    NeedMore,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dec_2048_resize_and_2031_theme() {
        let mut p = VtParser::new(10, 20, true);
        let evs = p.feed(b"\x1b[48;40;108;1800;2484t\x1b[?997;2n");
        assert_eq!(
            evs,
            vec![
                TermEvent::Resize {
                    cols: 108,
                    rows: 40,
                    xpx: 2484,
                    ypx: 1800
                },
                TermEvent::ThemeChanged { dark: false }
            ]
        );
        assert_eq!(p.cell_w_px, 23);
        assert_eq!(p.cell_h_px, 45);
    }

    #[test]
    fn parses_kitty_kbd_and_pixel_mouse() {
        let mut p = VtParser::new(10, 20, true);
        let evs = p.feed(b"\x1b[99;5u\x1b[<0;125;85M");
        assert_eq!(
            evs,
            vec![
                TermEvent::Key(Key::Ctrl('c')),
                TermEvent::Mouse(MouseEvent {
                    kind: MouseKind::Down(0),
                    col: 12,
                    row: 4,
                    px_x: Some(125),
                    px_y: Some(85),
                    shift: false,
                    ctrl: false,
                    alt: false,
                })
            ]
        );
    }
}
