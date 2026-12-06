use crate::sys::zlib;
use std::collections::HashMap;
use std::fmt::Write as _;

/// Ghostty/Rex belowBackground z-index (< i32::MIN / 2 = -1_073_741_824), so canvas cells
/// with default background reveal the image while modals with explicit RGB backgrounds occlude it.
pub const BELOW_BG_Z: i32 = -2_000_000_000;

pub const PLACEHOLDER: char = '\u{10EEEE}';

/// Canonical 297 Kitty Graphics Protocol row/column diacritics (rowcolumn-diacritics.txt).
pub const DIACRITICS: [u32; 297] = [
    0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D, 0x033E, 0x033F, 0x0346, 0x034A, 0x034B,
    0x034C, 0x0350, 0x0351, 0x0352, 0x0357, 0x035B, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367,
    0x0368, 0x0369, 0x036A, 0x036B, 0x036C, 0x036D, 0x036E, 0x036F, 0x0483, 0x0484, 0x0485,
    0x0486, 0x0487, 0x0592, 0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599, 0x059C, 0x059D,
    0x059E, 0x059F, 0x05A0, 0x05A1, 0x05A8, 0x05A9, 0x05AB, 0x05AC, 0x05AF, 0x05C4, 0x0610,
    0x0611, 0x0612, 0x0613, 0x0614, 0x0615, 0x0616, 0x0617, 0x0657, 0x0658, 0x0659, 0x065A,
    0x065B, 0x065D, 0x065E, 0x06D6, 0x06D7, 0x06D8, 0x06D9, 0x06DA, 0x06DB, 0x06DC, 0x06DF,
    0x06E0, 0x06E1, 0x06E2, 0x06E4, 0x06E7, 0x06E8, 0x06EB, 0x06EC, 0x0730, 0x0732, 0x0733,
    0x0735, 0x0736, 0x073A, 0x073D, 0x073F, 0x0740, 0x0741, 0x0743, 0x0745, 0x0747, 0x0749,
    0x074A, 0x07EB, 0x07EC, 0x07ED, 0x07EE, 0x07EF, 0x07F0, 0x07F1, 0x07F3, 0x0816, 0x0817,
    0x0818, 0x0819, 0x081B, 0x081C, 0x081D, 0x081E, 0x081F, 0x0820, 0x0821, 0x0822, 0x0823,
    0x0825, 0x0826, 0x0827, 0x0829, 0x082A, 0x082B, 0x082C, 0x082D, 0x0951, 0x0953, 0x0954,
    0x0F82, 0x0F83, 0x0F86, 0x0F87, 0x135D, 0x135E, 0x135F, 0x17DD, 0x193A, 0x1A17, 0x1A75,
    0x1A76, 0x1A77, 0x1A78, 0x1A79, 0x1A7A, 0x1A7B, 0x1A7C, 0x1B6B, 0x1B6D, 0x1B6E, 0x1B6F,
    0x1B70, 0x1B71, 0x1B72, 0x1B73, 0x1CD0, 0x1CD1, 0x1CD2, 0x1CDA, 0x1CDB, 0x1CE0, 0x1DC0,
    0x1DC1, 0x1DC3, 0x1DC4, 0x1DC5, 0x1DC6, 0x1DC7, 0x1DC8, 0x1DC9, 0x1DCB, 0x1DCC, 0x1DD1,
    0x1DD2, 0x1DD3, 0x1DD4, 0x1DD5, 0x1DD6, 0x1DD7, 0x1DD8, 0x1DD9, 0x1DDA, 0x1DDB, 0x1DDC,
    0x1DDD, 0x1DDE, 0x1DDF, 0x1DE0, 0x1DE1, 0x1DE2, 0x1DE3, 0x1DE4, 0x1DE5, 0x1DE6, 0x1DFE,
    0x20D0, 0x20D1, 0x20D4, 0x20D5, 0x20D6, 0x20D7, 0x20DB, 0x20DC, 0x20E1, 0x20E7, 0x20E9,
    0x20F0, 0x2CEF, 0x2CF0, 0x2CF1, 0x2DE0, 0x2DE1, 0x2DE2, 0x2DE3, 0x2DE4, 0x2DE5, 0x2DE6,
    0x2DE7, 0x2DE8, 0x2DE9, 0x2DEA, 0x2DEB, 0x2DEC, 0x2DED, 0x2DEE, 0x2DEF, 0x2DF0, 0x2DF1,
    0x2DF2, 0x2DF3, 0x2DF4, 0x2DF5, 0x2DF6, 0x2DF7, 0x2DF8, 0x2DF9, 0x2DFA, 0x2DFB, 0x2DFC,
    0x2DFD, 0x2DFE, 0x2DFF, 0xA66F, 0xA67C, 0xA67D, 0xA6F0, 0xA6F1, 0xA8E0, 0xA8E1, 0xA8E2,
    0xA8E3, 0xA8E4, 0xA8E5, 0xA8E6, 0xA8E7, 0xA8E8, 0xA8E9, 0xA8EA, 0xA8EB, 0xA8EC, 0xA8ED,
    0xA8EE, 0xA8EF, 0xA8F0, 0xA8F1, 0xAAB0, 0xAAB2, 0xAAB3, 0xAAB7, 0xAAB8, 0xAABE, 0xAABF,
    0xAAC1, 0xFE20, 0xFE21, 0xFE22, 0xFE23, 0xFE24, 0xFE25, 0xFE26, 0x10A0F, 0x10A38,
    0x1D185, 0x1D186, 0x1D187, 0x1D188, 0x1D189, 0x1D1AA, 0x1D1AB, 0x1D1AC, 0x1D1AD, 0x1D242,
    0x1D243, 0x1D244,
];

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push('=');
    }
    out
}

pub fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

fn write_chunked_apc(out: &mut Vec<u8>, header_prefix: &str, payload: &[u8]) {
    let b64 = base64_encode(payload);
    let bytes = b64.as_bytes();
    if bytes.is_empty() {
        let _ = write!(
            StringSink(out),
            "\x1b_G{header_prefix},m=0;\x1b\\"
        );
        return;
    }
    let mut chunks = bytes.chunks(4096).peekable();
    let mut first = true;
    while let Some(chunk) = chunks.next() {
        let more = if chunks.peek().is_some() { 1 } else { 0 };
        out.extend_from_slice(b"\x1b_G");
        if first {
            out.extend_from_slice(header_prefix.as_bytes());
            out.extend_from_slice(format!(",m={more};").as_bytes());
            first = false;
        } else {
            out.extend_from_slice(format!("m={more};").as_bytes());
        }
        out.extend_from_slice(chunk);
        out.extend_from_slice(b"\x1b\\");
    }
}

struct StringSink<'a>(&'a mut Vec<u8>);
impl std::fmt::Write for StringSink<'_> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
}

/// Specification for a direct pixel-cropped KGP placement (canvas zoom/pan/wipe).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectPlacement {
    pub image_id: u32,
    pub placement_id: u32,
    pub row: u16,
    pub col: u16,
    pub cols: u16,
    pub rows: u16,
    pub src_x: u32,
    pub src_y: u32,
    pub src_w: u32,
    pub src_h: u32,
    pub z: i32,
}

#[derive(Clone, Debug)]
struct CachedImage {
    id: u32,
    decoded_bytes: usize,
    last_used: u64,
    width: u32,
    height: u32,
    virtual_grid: Option<(u16, u16)>,
}

/// Manages uploaded KGP images with a 48 MiB decoded-byte LRU cap, monotonic IDs
/// (anti-flash replacement), and active direct placement tracking.
pub struct KgpCache {
    next_id: u32,
    tick: u64,
    max_bytes: usize,
    total_bytes: usize,
    by_key: HashMap<u64, CachedImage>,
    active_direct: Vec<DirectPlacement>,
    pending_deletes: Vec<u32>,
}

impl KgpCache {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            next_id: 100,
            tick: 0,
            max_bytes,
            total_bytes: 0,
            by_key: HashMap::new(),
            active_direct: Vec::new(),
            pending_deletes: Vec::new(),
        }
    }

    fn alloc_id(&mut self) -> u32 {
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id < 100 || self.next_id > 0x00FF_FFE0 {
            self.next_id = 100;
        }
        self.next_id
    }

    /// Ensure an RGBA8 buffer is uploaded for direct `a=p` placements.
    /// Transmits via fast `f=32,o=z` (zlib level 1) only on cache miss.
    pub fn ensure_rgba_direct(
        &mut self,
        out: &mut Vec<u8>,
        content_key: u64,
        rgba: &[u8],
        w: u32,
        h: u32,
    ) -> u32 {
        self.tick += 1;
        if let Some(entry) = self.by_key.get_mut(&content_key) {
            entry.last_used = self.tick;
            return entry.id;
        }
        let decoded_bytes = (w as usize) * (h as usize) * 4;
        self.evict_for(decoded_bytes, &[]);

        let id = self.alloc_id();
        if let Ok(compressed) = zlib::compress_zlib(rgba, 1) {
            let hdr = format!("a=t,t=d,f=32,o=z,s={w},v={h},i={id},q=2");
            write_chunked_apc(out, &hdr, &compressed);
        } else {
            let hdr = format!("a=t,t=d,f=32,s={w},v={h},i={id},q=2");
            write_chunked_apc(out, &hdr, rgba);
        }

        self.total_bytes += decoded_bytes;
        self.by_key.insert(
            content_key,
            CachedImage {
                id,
                decoded_bytes,
                last_used: self.tick,
                width: w,
                height: h,
                virtual_grid: None,
            },
        );
        id
    }

    /// Zero-decode passthrough upload for raw `.png` bytes on disk.
    pub fn ensure_png_direct(
        &mut self,
        out: &mut Vec<u8>,
        content_key: u64,
        png_bytes: &[u8],
        w: u32,
        h: u32,
    ) -> u32 {
        self.tick += 1;
        if let Some(entry) = self.by_key.get_mut(&content_key) {
            entry.last_used = self.tick;
            return entry.id;
        }
        let decoded_bytes = (w as usize) * (h as usize) * 4;
        self.evict_for(decoded_bytes, &[]);

        let id = self.alloc_id();
        let hdr = format!("a=t,t=d,f=100,i={id},q=2");
        write_chunked_apc(out, &hdr, png_bytes);

        self.total_bytes += decoded_bytes;
        self.by_key.insert(
            content_key,
            CachedImage {
                id,
                decoded_bytes,
                last_used: self.tick,
                width: w,
                height: h,
                virtual_grid: None,
            },
        );
        id
    }

    /// Ensure an RGBA8 buffer is uploaded as a virtual Unicode placeholder (`U=1`) image
    /// sized to `(cols, rows)` for scrollable Markdown / thumbnail rail rendering.
    #[allow(clippy::too_many_arguments)]
    pub fn ensure_rgba_virtual(
        &mut self,
        out: &mut Vec<u8>,
        content_key: u64,
        rgba: &[u8],
        w: u32,
        h: u32,
        cols: u16,
        rows: u16,
    ) -> u32 {
        self.tick += 1;
        let rows = rows.clamp(1, DIACRITICS.len() as u16);
        let cols = cols.max(1);
        if let Some(entry) = self.by_key.get_mut(&content_key) {
            entry.last_used = self.tick;
            if entry.virtual_grid != Some((cols, rows)) {
                entry.virtual_grid = Some((cols, rows));
                let id = entry.id;
                let _ = write!(
                    StringSink(out),
                    "\x1b_Ga=p,U=1,i={id},p=1,c={cols},r={rows},q=2;\x1b\\"
                );
            }
            return entry.id;
        }
        let decoded_bytes = (w as usize) * (h as usize) * 4;
        self.evict_for(decoded_bytes, &[]);

        let id = self.alloc_id();
        if let Ok(compressed) = zlib::compress_zlib(rgba, 1) {
            let hdr = format!("a=T,U=1,t=d,f=32,o=z,s={w},v={h},i={id},p=1,c={cols},r={rows},q=2");
            write_chunked_apc(out, &hdr, &compressed);
        } else {
            let hdr = format!("a=T,U=1,t=d,f=32,s={w},v={h},i={id},p=1,c={cols},r={rows},q=2");
            write_chunked_apc(out, &hdr, rgba);
        }

        self.total_bytes += decoded_bytes;
        self.by_key.insert(
            content_key,
            CachedImage {
                id,
                decoded_bytes,
                last_used: self.tick,
                width: w,
                height: h,
                virtual_grid: Some((cols, rows)),
            },
        );
        id
    }

    /// Reconcile direct placements for the current frame. Removes stale placements and
    /// emits `a=p` only for changed/new placements.
    pub fn sync_direct_placements(&mut self, out: &mut Vec<u8>, desired: &[DirectPlacement]) {
        // Delete any previously active placement that is no longer in `desired`
        for old in &self.active_direct {
            let still_present = desired
                .iter()
                .any(|d| d.image_id == old.image_id && d.placement_id == old.placement_id);
            if !still_present {
                let _ = write!(
                    StringSink(out),
                    "\x1b_Ga=d,d=i,i={},p={},q=2;\x1b\\",
                    old.image_id, old.placement_id
                );
            }
        }
        // Emit new or changed placements
        for d in desired {
            let unchanged = self.active_direct.iter().any(|old| old == d);
            if !unchanged {
                let _ = write!(
                    StringSink(out),
                    "\x1b[{};{}H\x1b_Ga=p,i={},p={},x={},y={},w={},h={},c={},r={},C=1,z={},q=2;\x1b\\",
                    d.row + 1,
                    d.col + 1,
                    d.image_id,
                    d.placement_id,
                    d.src_x,
                    d.src_y,
                    d.src_w,
                    d.src_h,
                    d.cols,
                    d.rows,
                    d.z
                );
            }
        }
        self.active_direct = desired.to_vec();
    }

    pub fn flush_deferred_deletes(&mut self, out: &mut Vec<u8>) {
        for id in self.pending_deletes.drain(..) {
            let _ = write!(StringSink(out), "\x1b_Ga=d,d=I,i={id},q=2;\x1b\\");
        }
    }

    pub fn clear_all(&mut self, out: &mut Vec<u8>) {
        out.extend_from_slice(b"\x1b_Ga=d,d=A,q=2;\x1b\\");
        self.by_key.clear();
        self.active_direct.clear();
        self.pending_deletes.clear();
        self.total_bytes = 0;
    }

    pub fn used_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn cached_count(&self) -> usize {
        self.by_key.len()
    }

    fn evict_for(&mut self, needed: usize, keep_ids: &[u32]) {
        while self.total_bytes + needed > self.max_bytes && !self.by_key.is_empty() {
            let oldest_key = self
                .by_key
                .iter()
                .filter(|(_, v)| {
                    !keep_ids.contains(&v.id)
                        && !self.active_direct.iter().any(|p| p.image_id == v.id)
                })
                .min_by_key(|(_, v)| v.last_used)
                .map(|(k, _)| *k);
            let Some(k) = oldest_key else { break };
            if let Some(removed) = self.by_key.remove(&k) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.decoded_bytes);
                self.pending_deletes.push(removed.id);
            }
        }
    }
}

/// Build the first cell symbol for a Kitty Unicode placeholder row (`U+10EEEE + row_diacritic + col0_diacritic`).
pub fn placeholder_first_cell(row: u16) -> String {
    let mut s = String::with_capacity(12);
    s.push(PLACEHOLDER);
    let r_cp = DIACRITICS[(row as usize) % DIACRITICS.len()];
    let c_cp = DIACRITICS[0];
    if let Some(ch) = char::from_u32(r_cp) {
        s.push(ch);
    }
    if let Some(ch) = char::from_u32(c_cp) {
        s.push(ch);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn diacritics_table_has_297_entries() {
        assert_eq!(DIACRITICS.len(), 297);
        assert_eq!(DIACRITICS[0], 0x0305);
        assert_eq!(DIACRITICS[296], 0x1D244);
    }

    #[test]
    fn lru_evicts_over_cap() {
        let mut cache = KgpCache::new(1024);
        let mut out = Vec::new();
        let img = vec![255u8; 16 * 10 * 4]; // 640B
        let id1 = cache.ensure_rgba_direct(&mut out, 1, &img, 16, 10);
        let id2 = cache.ensure_rgba_direct(&mut out, 2, &img, 16, 10);
        assert_ne!(id1, id2);
        assert_eq!(cache.cached_count(), 1);
        cache.flush_deferred_deletes(&mut out);
        let s = String::from_utf8_lossy(&out);
        assert!(s.contains(&format!("a=d,d=I,i={id1},q=2")));
    }
}
