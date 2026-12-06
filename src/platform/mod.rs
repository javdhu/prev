use std::path::Path;

pub struct DecodedImage {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub frame_count: u32,
    pub delay_ms: u32,
    pub meta: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct PdfOutlineEntry {
    pub depth: usize,
    pub page_1based: usize,
    pub title: String,
}

#[derive(Clone, Debug)]
pub struct PdfInfo {
    pub page_count: usize,
    pub meta: Vec<(String, String)>,
    pub outline: Vec<PdfOutlineEntry>,
}

#[derive(Clone, Debug)]
pub struct PdfSearchHit {
    pub page_idx: usize,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub snippet: String,
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use std::ptr;

    unsafe extern "C" {
        fn prev_macos_free(ptr: *mut u8);
        fn prev_macos_decode_image(
            path_ptr: *const u8,
            path_len: usize,
            frame_idx: usize,
            max_dim: usize,
            out_rgba: *mut *mut u8,
            out_w: *mut u32,
            out_h: *mut u32,
            out_frames: *mut u32,
            out_delay_ms: *mut u32,
            out_meta: *mut *mut u8,
            out_meta_len: *mut usize,
        ) -> i32;
        fn prev_macos_pdf_info(
            path_ptr: *const u8,
            path_len: usize,
            out_pages: *mut u32,
            out_meta: *mut *mut u8,
            out_meta_len: *mut usize,
            out_outline: *mut *mut u8,
            out_outline_len: *mut usize,
        ) -> i32;
        fn prev_macos_pdf_render_page(
            path_ptr: *const u8,
            path_len: usize,
            page_idx: usize,
            max_w: usize,
            max_h: usize,
            out_rgba: *mut *mut u8,
            out_w: *mut u32,
            out_h: *mut u32,
        ) -> i32;
        fn prev_macos_pdf_search(
            path_ptr: *const u8,
            path_len: usize,
            query_ptr: *const u8,
            query_len: usize,
            out_hits: *mut *mut u8,
            out_hits_len: *mut usize,
        ) -> i32;
        fn prev_macos_pdf_page_text(
            path_ptr: *const u8,
            path_len: usize,
            page_idx: usize,
            out_text: *mut *mut u8,
            out_text_len: *mut usize,
        ) -> i32;
        fn prev_macos_render_text(
            text_ptr: *const u8,
            text_len: usize,
            pt_size: f64,
            bold: i32,
            fg_rgba: u32,
            max_w: usize,
            out_rgba: *mut *mut u8,
            out_w: *mut u32,
            out_h: *mut u32,
        ) -> i32;
    }

    unsafe fn take_bytes(ptr: *mut u8, len: usize) -> Vec<u8> {
        if ptr.is_null() || len == 0 {
            if !ptr.is_null() {
                unsafe { prev_macos_free(ptr) };
            }
            return Vec::new();
        }
        let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
        let v = slice.to_vec();
        unsafe { prev_macos_free(ptr) };
        v
    }

    fn parse_kv_lines(s: &str) -> Vec<(String, String)> {
        s.lines()
            .filter_map(|line| {
                let (k, v) = line.split_once('\t')?;
                Some((k.to_string(), v.to_string()))
            })
            .collect()
    }

    pub fn decode_image(
        path: &Path,
        frame_idx: usize,
        max_dim: usize,
    ) -> Result<DecodedImage, String> {
        let p = path.to_string_lossy();
        let mut rgba_ptr: *mut u8 = ptr::null_mut();
        let mut w: u32 = 0;
        let mut h: u32 = 0;
        let mut frames: u32 = 1;
        let mut delay_ms: u32 = 100;
        let mut meta_ptr: *mut u8 = ptr::null_mut();
        let mut meta_len: usize = 0;

        let rc = unsafe {
            prev_macos_decode_image(
                p.as_ptr(),
                p.len(),
                frame_idx,
                max_dim,
                &mut rgba_ptr,
                &mut w,
                &mut h,
                &mut frames,
                &mut delay_ms,
                &mut meta_ptr,
                &mut meta_len,
            )
        };
        if rc != 0 {
            return Err(format!("ImageIO decode failed (code {rc})"));
        }
        let byte_len = (w as usize) * (h as usize) * 4;
        let rgba = unsafe { take_bytes(rgba_ptr, byte_len) };
        let meta_bytes = unsafe { take_bytes(meta_ptr, meta_len) };
        let meta = parse_kv_lines(&String::from_utf8_lossy(&meta_bytes));
        Ok(DecodedImage {
            rgba,
            width: w,
            height: h,
            frame_count: frames.max(1),
            delay_ms,
            meta,
        })
    }

    pub fn pdf_info(path: &Path) -> Result<PdfInfo, String> {
        let p = path.to_string_lossy();
        let mut pages: u32 = 0;
        let mut meta_ptr: *mut u8 = ptr::null_mut();
        let mut meta_len: usize = 0;
        let mut out_ptr: *mut u8 = ptr::null_mut();
        let mut out_len: usize = 0;
        let rc = unsafe {
            prev_macos_pdf_info(
                p.as_ptr(),
                p.len(),
                &mut pages,
                &mut meta_ptr,
                &mut meta_len,
                &mut out_ptr,
                &mut out_len,
            )
        };
        if rc != 0 {
            return Err(format!("PDFKit open failed (code {rc})"));
        }
        let meta_s = String::from_utf8_lossy(&unsafe { take_bytes(meta_ptr, meta_len) }).into_owned();
        let out_s = String::from_utf8_lossy(&unsafe { take_bytes(out_ptr, out_len) }).into_owned();
        let outline = out_s
            .lines()
            .filter_map(|l| {
                let mut parts = l.splitn(3, '\t');
                let depth = parts.next()?.parse().ok()?;
                let page_1based = parts.next()?.parse().ok()?;
                let title = parts.next()?.to_string();
                Some(PdfOutlineEntry {
                    depth,
                    page_1based,
                    title,
                })
            })
            .collect();
        Ok(PdfInfo {
            page_count: pages as usize,
            meta: parse_kv_lines(&meta_s),
            outline,
        })
    }

    pub fn pdf_render_page(
        path: &Path,
        page_idx: usize,
        max_w: usize,
        max_h: usize,
    ) -> Result<(Vec<u8>, u32, u32), String> {
        let p = path.to_string_lossy();
        let mut rgba_ptr: *mut u8 = ptr::null_mut();
        let mut w: u32 = 0;
        let mut h: u32 = 0;
        let rc = unsafe {
            prev_macos_pdf_render_page(
                p.as_ptr(),
                p.len(),
                page_idx,
                max_w,
                max_h,
                &mut rgba_ptr,
                &mut w,
                &mut h,
            )
        };
        if rc != 0 {
            return Err(format!("PDFKit render page {page_idx} failed (code {rc})"));
        }
        let rgba = unsafe { take_bytes(rgba_ptr, (w as usize) * (h as usize) * 4) };
        Ok((rgba, w, h))
    }

    pub fn pdf_search(path: &Path, query: &str) -> Result<Vec<PdfSearchHit>, String> {
        let p = path.to_string_lossy();
        let mut ptr: *mut u8 = ptr::null_mut();
        let mut len: usize = 0;
        let rc = unsafe {
            prev_macos_pdf_search(p.as_ptr(), p.len(), query.as_ptr(), query.len(), &mut ptr, &mut len)
        };
        if rc != 0 {
            return Err(format!("PDFKit search failed (code {rc})"));
        }
        let text = String::from_utf8_lossy(&unsafe { take_bytes(ptr, len) }).into_owned();
        let hits = text
            .lines()
            .filter_map(|line| {
                let mut it = line.splitn(6, '\t');
                let page_idx = it.next()?.parse().ok()?;
                let x0 = it.next()?.parse().ok()?;
                let y0 = it.next()?.parse().ok()?;
                let x1 = it.next()?.parse().ok()?;
                let y1 = it.next()?.parse().ok()?;
                let snippet = it.next()?.to_string();
                Some(PdfSearchHit {
                    page_idx,
                    x0,
                    y0,
                    x1,
                    y1,
                    snippet,
                })
            })
            .collect();
        Ok(hits)
    }

    pub fn pdf_page_text(path: &Path, page_idx: usize) -> Result<String, String> {
        let p = path.to_string_lossy();
        let mut ptr: *mut u8 = ptr::null_mut();
        let mut len: usize = 0;
        let rc = unsafe { prev_macos_pdf_page_text(p.as_ptr(), p.len(), page_idx, &mut ptr, &mut len) };
        if rc != 0 {
            return Err(format!("PDFKit page text failed (code {rc})"));
        }
        Ok(String::from_utf8_lossy(&unsafe { take_bytes(ptr, len) }).into_owned())
    }

    pub fn render_text(
        text: &str,
        pt_size: f64,
        bold: bool,
        fg_rgba: u32,
        max_w: usize,
    ) -> Result<(Vec<u8>, u32, u32), String> {
        let mut ptr: *mut u8 = ptr::null_mut();
        let mut w: u32 = 0;
        let mut h: u32 = 0;
        let rc = unsafe {
            prev_macos_render_text(
                text.as_ptr(),
                text.len(),
                pt_size,
                if bold { 1 } else { 0 },
                fg_rgba,
                max_w,
                &mut ptr,
                &mut w,
                &mut h,
            )
        };
        if rc != 0 {
            return Err(format!("CoreText render failed (code {rc})"));
        }
        let rgba = unsafe { take_bytes(ptr, (w as usize) * (h as usize) * 4) };
        Ok((rgba, w, h))
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::*;
    use std::process::Command;

    pub fn decode_image(
        path: &Path,
        _frame_idx: usize,
        max_dim: usize,
    ) -> Result<DecodedImage, String> {
        // Linux fallback via ffmpeg raw RGBA pipe
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-v", "error", "-i"]).arg(path);
        if max_dim > 0 {
            cmd.args([
                "-vf",
                &format!("scale='min({max_dim},iw)':'min({max_dim},ih)':force_original_aspect_ratio=decrease"),
            ]);
        }
        cmd.args(["-frames:v", "1", "-f", "image2pipe", "-vcodec", "ppm", "-"]);
        let out = cmd.output().map_err(|e| {
            format!("ffmpeg not found (install ffmpeg for Linux image decoding): {e}")
        })?;
        if !out.status.success() {
            return Err("ffmpeg image decode failed".into());
        }
        let (rgba, w, h) = crate::parsers::pnm::decode_pnm(&out.stdout)?;
        Ok(DecodedImage {
            rgba,
            width: w,
            height: h,
            frame_count: 1,
            delay_ms: 100,
            meta: vec![("Dimensions".into(), format!("{w} x {h} px"))],
        })
    }

    pub fn pdf_info(path: &Path) -> Result<PdfInfo, String> {
        let out = Command::new("pdfinfo")
            .arg(path)
            .output()
            .map_err(|e| format!("pdfinfo not found (install poppler-utils for Linux PDF support): {e}"))?;
        if !out.status.success() {
            return Err("pdfinfo failed".into());
        }
        let txt = String::from_utf8_lossy(&out.stdout);
        let mut pages = 1usize;
        let mut meta = Vec::new();
        for line in txt.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let k = k.trim();
                let v = v.trim();
                if k == "Pages" {
                    pages = v.parse().unwrap_or(1);
                }
                if !v.is_empty() {
                    meta.push((k.to_string(), v.to_string()));
                }
            }
        }
        Ok(PdfInfo {
            page_count: pages,
            meta,
            outline: Vec::new(),
        })
    }

    pub fn pdf_render_page(
        path: &Path,
        page_idx: usize,
        max_w: usize,
        max_h: usize,
    ) -> Result<(Vec<u8>, u32, u32), String> {
        let p = (page_idx + 1).to_string();
        let scale = max_w.max(max_h).clamp(200, 2400).to_string();
        let out = Command::new("pdftoppm")
            .args(["-f", &p, "-l", &p, "-scale-to", &scale])
            .arg(path)
            .output()
            .map_err(|e| format!("pdftoppm not found (install poppler-utils for Linux PDF support): {e}"))?;
        if !out.status.success() {
            return Err("pdftoppm render failed".into());
        }
        crate::parsers::pnm::decode_pnm(&out.stdout)
    }

    pub fn pdf_search(path: &Path, query: &str) -> Result<Vec<PdfSearchHit>, String> {
        let info = pdf_info(path)?;
        let q = query.to_lowercase();
        let mut hits = Vec::new();
        for page_idx in 0..info.page_count {
            if let Ok(txt) = pdf_page_text(path, page_idx) {
                for line in txt.lines() {
                    if line.to_lowercase().contains(&q) {
                        hits.push(PdfSearchHit {
                            page_idx,
                            x0: 0.05,
                            y0: 0.05,
                            x1: 0.95,
                            y1: 0.12,
                            snippet: line.trim().chars().take(80).collect(),
                        });
                    }
                }
            }
        }
        Ok(hits)
    }

    pub fn pdf_page_text(path: &Path, page_idx: usize) -> Result<String, String> {
        let p = (page_idx + 1).to_string();
        let out = Command::new("pdftotext")
            .args(["-f", &p, "-l", &p])
            .arg(path)
            .arg("-")
            .output()
            .map_err(|e| format!("pdftotext not found (install poppler-utils for Linux PDF support): {e}"))?;
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn render_text(
        _text: &str,
        _pt_size: f64,
        _bold: bool,
        _fg_rgba: u32,
        _max_w: usize,
    ) -> Result<(Vec<u8>, u32, u32), String> {
        Err("CoreText unavailable on Linux; use bitmap font".into())
    }
}

pub use imp::*;

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::io::Write;

    /// Minimal valid 1-page PDF containing "Hello Terminal Preview" (zero external fixtures).
    fn minimal_pdf() -> Vec<u8> {
        let mut pdf = Vec::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let mut offs = Vec::new();
        let mut push_obj = |body: &[u8]| {
            offs.push(pdf.len());
            pdf.extend_from_slice(body);
        };
        push_obj(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
        push_obj(b"2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
        push_obj(b"3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n");
        push_obj(b"4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n");
        let stream = b"BT /F1 18 Tf 40 120 Td (Hello Terminal Preview) Tj ET";
        let obj5 = format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{}\nendstream\nendobj\n",
            stream.len(),
            String::from_utf8_lossy(stream)
        );
        push_obj(obj5.as_bytes());
        let xref = pdf.len();
        pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", offs.len() + 1).as_bytes());
        for o in offs {
            pdf.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
        );
        pdf
    }

    #[test]
    fn pdfkit_opens_renders_and_searches_with_bboxes() {
        let path = std::env::temp_dir().join(format!("prev-pdf-test-{}.pdf", std::process::id()));
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(&minimal_pdf()).unwrap();
        drop(f);

        let info = pdf_info(&path).unwrap();
        assert_eq!(info.page_count, 1);

        let (rgba, w, h) = pdf_render_page(&path, 0, 600, 400).unwrap();
        assert!(w >= 300 && h >= 200);
        assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);

        let text = pdf_page_text(&path, 0).unwrap();
        assert!(text.contains("Hello Terminal Preview"), "got: {text}");

        let hits = pdf_search(&path, "Preview").unwrap();
        assert!(!hits.is_empty(), "expected PDFKit search bbox hit");
        assert_eq!(hits[0].page_idx, 0);
        assert!(hits[0].x1 > hits[0].x0 && hits[0].y1 > hits[0].y0);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn imageio_decodes_png_with_metadata() {
        // Minimal 2x2 RGBA PNG via zlib
        let raw = [0u8, 255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 0, 255, 255, 255, 255, 0, 255];
        let idat = crate::sys::zlib::compress_zlib(&raw, 6).unwrap();
        let mut png = Vec::new();
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let push_chunk = |out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]| {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(data);
            let mut crc: u32 = 0xFFFF_FFFF;
            for &b in tag.iter().chain(data.iter()) {
                crc ^= b as u32;
                for _ in 0..8 {
                    crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
                }
            }
            out.extend_from_slice(&(!crc).to_be_bytes());
        };
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&2u32.to_be_bytes());
        ihdr.extend_from_slice(&2u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        push_chunk(&mut png, b"IHDR", &ihdr);
        push_chunk(&mut png, b"IDAT", &idat);
        push_chunk(&mut png, b"IEND", &[]);

        let path = std::env::temp_dir().join(format!("prev-img-test-{}.png", std::process::id()));
        std::fs::write(&path, &png).unwrap();
        let dec = decode_image(&path, 0, 0).unwrap();
        assert_eq!((dec.width, dec.height), (2, 2));
        assert_eq!(&dec.rgba[0..4], &[255, 0, 0, 255]);
        let _ = std::fs::remove_file(&path);
    }
}
