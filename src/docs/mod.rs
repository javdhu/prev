use crate::gfx::canvas::RgbaImage;
use crate::gfx::{mermaid, svg};
use crate::parsers::data::{self, NpyArray, XlsxSheet, ZipEntry};
use crate::parsers::json::{self, Json};
use crate::parsers::magic::{self, FileKind};
use crate::parsers::markdown::{self, MdBlock, MdHeadingRef};
use crate::parsers::pnm;
use crate::parsers::syntax::{self, Span};
use crate::platform::{self, PdfInfo, PdfSearchHit};
use crate::sys::posix::ReadOnlyMmap;
use crate::sys::sqlite::{ReadOnlySqlite, TableSummary};
use crate::term::input::Theme;
use crate::term::kgp::fnv1a_64;
use crate::term::screen::Style;
use crate::term::width::sanitize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub struct RailItem {
    pub label: String,
    pub detail: String,
    pub depth: usize,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareMode {
    Off,
    SideBySide,
    Wipe,
    PixelDiff,
}

/// A rendered line of Markdown — either styled text or a slice of a virtual `U=1` image!
#[derive(Clone, Debug)]
pub enum RichLine {
    Text {
        spans: Vec<Span>,
        changed: bool,
    },
    /// One terminal row slice of an inline KGP `U=1` image (Mermaid diagram / H1 / inline img).
    ImageRow {
        key: u64,
        image_idx: usize,
        img_row: u16,
        cols: u16,
        total_rows: u16,
        changed: bool,
    },
}

pub struct MdCachedImg {
    pub key: u64,
    pub img: RgbaImage,
    pub cols: u16,
    pub rows: u16,
}

pub enum DocBody {
    Image {
        img: RgbaImage,
        raw_png: Option<Vec<u8>>,
        content_key: u64,
        frame_idx: usize,
        frame_count: usize,
        rotation: u8,
        viridis_on: bool,
        orig_rgba: Option<Vec<u8>>,
        /// Optional second image for 2-up / wipe / pixel-diff compare
        compare_path: Option<PathBuf>,
        compare_img: Option<RgbaImage>,
        compare_key: u64,
        compare_mode: CompareMode,
        wipe_pct: f32,
        diff_cache: Option<(RgbaImage, u64, f32, u8)>,
        /// For `.npz` multi-array files
        npz_arrays: Vec<NpyArray>,
        npz_idx: usize,
    },
    Pdf {
        info: PdfInfo,
        page_idx: usize,
        rendered_page: Option<(usize, u32, u32, RgbaImage, u64)>,
        search_query: String,
        search_hits: Vec<PdfSearchHit>,
        hit_idx: usize,
        use_outline_rail: bool,
    },
    Markdown {
        source: String,
        blocks: Vec<MdBlock>,
        headings: Vec<MdHeadingRef>,
        prev_hashes: HashSet<u64>,
        changed_hashes: HashSet<u64>,
        /// Lazily laid-out lines + inline images for the last `(width, cell_w, cell_h, dark)`
        layout_sig: (u16, u16, u16, bool),
        lines: Vec<RichLine>,
        images: Vec<MdCachedImg>,
        heading_line_map: Vec<usize>,
    },
    Text {
        lang: String,
        lines: Vec<String>,
        /// Optional mmap backing for very large files (>16 MiB)
        _mmap: Option<ReadOnlyMmap>,
        diff_files: Vec<(String, usize)>,
        highlight_range: Option<(usize, usize)>,
        search_matches: Vec<usize>,
        search_idx: usize,
    },
    Tree {
        root: Json,
        raw_text: String,
        show_raw: bool,
        collapsed: HashSet<String>,
        flat: Vec<TreeRow>,
        cursor: usize,
    },
    Grid {
        sheets: Vec<GridSheet>,
        sheet_idx: usize,
        col_offset: usize,
        sort_col: Option<(usize, bool)>,
        sqlite_tables: Vec<TableSummary>,
        sqlite_path: Option<PathBuf>,
        custom_sql: Option<String>,
    },
    Archive {
        entries: Vec<(String, u64)>,
        selected: usize,
        preview_lines: Vec<String>,
        is_dir: bool,
    },
    Video {
        duration_s: f64,
        fps: f64,
        timestamps: Vec<f64>,
        frame_idx: usize,
        frame_img: Option<(RgbaImage, u64)>,
        contact_sheet: Option<(RgbaImage, u64)>,
        show_contact: bool,
    },
    Hex {
        bytes: Vec<u8>,
        total_len: u64,
    },
}

#[derive(Clone, Debug)]
pub struct TreeRow {
    pub path: String,
    pub depth: usize,
    pub key: String,
    pub preview: String,
    pub expandable: bool,
    pub is_collapsed: bool,
    pub val_kind: &'static str,
}

#[derive(Clone, Debug)]
pub struct GridSheet {
    pub name: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub truncated: bool,
}

pub struct Document {
    pub path: PathBuf,
    pub title: String,
    pub kind: FileKind,
    pub file_size: u64,
    pub origin_block: String,
    pub meta: Vec<(String, String)>,
    pub scroll_y: usize,
    pub scroll_x: usize,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub follow: bool,
    pub select_anchor: Option<usize>,
    pub select_cursor: usize,
    pub body: DocBody,
}

impl Document {
    pub fn open(
        path: &Path,
        origin_block: String,
        jump_line: Option<(usize, Option<usize>)>,
        theme: &Theme,
    ) -> Result<Self, String> {
        let abs = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let title = abs
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("untitled")
            .to_string();

        if abs.is_dir() {
            return Self::open_dir(abs, title, origin_block);
        }

        let file_meta = std::fs::metadata(&abs).map_err(|e| format!("{}: {e}", abs.display()))?;
        let file_size = file_meta.len();
        let head = read_head(&abs, 8192)?;
        let kind = magic::detect(&abs, &head);

        let mut base_meta = vec![
            ("File".into(), title.clone()),
            ("Path".into(), abs.display().to_string()),
            ("Type".into(), kind.label().to_string()),
            ("Size".into(), fmt_bytes(file_size)),
        ];

        let body = match &kind {
            FileKind::Image => {
                let dec = platform::decode_image(&abs, 0, 0)?;
                base_meta.extend(dec.meta);
                let raw_png = if head.starts_with(b"\x89PNG\r\n\x1a\n") && file_size <= (16 << 20) {
                    std::fs::read(&abs).ok()
                } else {
                    None
                };
                let key = fnv1a_64(&dec.rgba[..dec.rgba.len().min(65536)])
                    ^ ((dec.width as u64) << 32)
                    ^ (dec.height as u64);
                DocBody::Image {
                    img: RgbaImage::from_raw(dec.width, dec.height, dec.rgba),
                    raw_png,
                    content_key: key,
                    frame_idx: 0,
                    frame_count: dec.frame_count as usize,
                    rotation: 0,
                    viridis_on: false,
                    orig_rgba: None,
                    compare_path: None,
                    compare_img: None,
                    compare_key: 0,
                    compare_mode: CompareMode::Off,
                    wipe_pct: 0.5,
                    diff_cache: None,
                    npz_arrays: Vec::new(),
                    npz_idx: 0,
                }
            }
            FileKind::Pnm => {
                let bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
                let (rgba, w, h) = pnm::decode_pnm(&bytes)?;
                base_meta.push(("Dimensions".into(), format!("{w} x {h} px")));
                base_meta.push(("Hint".into(), "Press 'm' to toggle Viridis colormap".into()));
                let key = fnv1a_64(&rgba[..rgba.len().min(65536)]) ^ ((w as u64) << 32);
                DocBody::Image {
                    orig_rgba: Some(rgba.clone()),
                    img: RgbaImage::from_raw(w, h, rgba),
                    raw_png: None,
                    content_key: key,
                    frame_idx: 0,
                    frame_count: 1,
                    rotation: 0,
                    viridis_on: false,
                    compare_path: None,
                    compare_img: None,
                    compare_key: 0,
                    compare_mode: CompareMode::Off,
                    wipe_pct: 0.5,
                    diff_cache: None,
                    npz_arrays: Vec::new(),
                    npz_idx: 0,
                }
            }
            FileKind::Svg => {
                let txt = std::fs::read_to_string(&abs).map_err(|e| e.to_string())?;
                let img = svg::render_svg(&txt, 1400, 1000)
                    .unwrap_or_else(|| RgbaImage::new(400, 200, [30, 34, 42, 255]));
                base_meta.push(("Rasterized".into(), format!("{} x {} px", img.width, img.height)));
                let key = fnv1a_64(txt.as_bytes());
                DocBody::Image {
                    img,
                    raw_png: None,
                    content_key: key,
                    frame_idx: 0,
                    frame_count: 1,
                    rotation: 0,
                    viridis_on: false,
                    orig_rgba: None,
                    compare_path: None,
                    compare_img: None,
                    compare_key: 0,
                    compare_mode: CompareMode::Off,
                    wipe_pct: 0.5,
                    diff_cache: None,
                    npz_arrays: Vec::new(),
                    npz_idx: 0,
                }
            }
            FileKind::Npz => {
                let bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
                let arrays = data::parse_npz(&bytes)?;
                if arrays.is_empty() {
                    return Err("no .npy arrays found in archive".into());
                }
                let a0 = &arrays[0];
                base_meta.push(("Arrays".into(), arrays.len().to_string()));
                base_meta.push(("Active".into(), format!("{} {:?} ({})", a0.name, a0.shape, a0.dtype)));
                base_meta.push(("Range".into(), format!("min={:.4}  max={:.4}  mean={:.4}", a0.min, a0.max, a0.mean)));
                let img = a0
                    .heatmap
                    .clone()
                    .unwrap_or_else(|| RgbaImage::new(320, 180, [40, 44, 56, 255]));
                let key = fnv1a_64(&img.pixels[..img.pixels.len().min(65536)]) ^ 0x4E505A;
                DocBody::Image {
                    img,
                    raw_png: None,
                    content_key: key,
                    frame_idx: 0,
                    frame_count: 1,
                    rotation: 0,
                    viridis_on: true,
                    orig_rgba: None,
                    compare_path: None,
                    compare_img: None,
                    compare_key: 0,
                    compare_mode: CompareMode::Off,
                    wipe_pct: 0.5,
                    diff_cache: None,
                    npz_arrays: arrays,
                    npz_idx: 0,
                }
            }
            FileKind::Pdf => {
                let info = platform::pdf_info(&abs)?;
                base_meta.extend(info.meta.clone());
                let use_outline = !info.outline.is_empty();
                DocBody::Pdf {
                    info,
                    page_idx: 0,
                    rendered_page: None,
                    search_query: String::new(),
                    search_hits: Vec::new(),
                    hit_idx: 0,
                    use_outline_rail: use_outline,
                }
            }
            FileKind::Markdown => {
                let source = std::fs::read_to_string(&abs).map_err(|e| e.to_string())?;
                let (blocks, headings) = markdown::parse_markdown(&source);
                base_meta.push(("Blocks".into(), blocks.len().to_string()));
                base_meta.push(("Headings".into(), headings.len().to_string()));
                let hashes: HashSet<u64> = blocks.iter().filter_map(block_hash).collect();
                DocBody::Markdown {
                    source,
                    blocks,
                    headings,
                    prev_hashes: hashes,
                    changed_hashes: HashSet::new(),
                    layout_sig: (0, 0, 0, theme.dark),
                    lines: Vec::new(),
                    images: Vec::new(),
                    heading_line_map: Vec::new(),
                }
            }
            FileKind::Json => {
                let raw = std::fs::read_to_string(&abs).map_err(|e| e.to_string())?;
                match json::parse(&raw) {
                    Ok(root) => {
                        let collapsed = HashSet::new();
                        let flat = flatten_json(&root, &collapsed);
                        base_meta.push(("Nodes".into(), flat.len().to_string()));
                        DocBody::Tree {
                            root,
                            raw_text: raw,
                            show_raw: false,
                            collapsed,
                            flat,
                            cursor: 0,
                        }
                    }
                    Err(_) => open_text_body(&abs, "JSON", file_size, jump_line)?,
                }
            }
            FileKind::Jsonl => {
                let raw = read_text_capped(&abs, 8 << 20)?;
                let mut objs = Vec::new();
                let mut col_set = Vec::new();
                for line in raw.lines().take(2000) {
                    if let Ok(v) = json::parse(line.trim()) {
                        if let Json::Obj(ref m) = v {
                            for k in m.keys() {
                                if !col_set.contains(k) {
                                    col_set.push(k.clone());
                                }
                            }
                        }
                        objs.push(v);
                    }
                }
                if !col_set.is_empty() {
                    let mut rows = Vec::with_capacity(objs.len());
                    for v in &objs {
                        let mut row = Vec::with_capacity(col_set.len());
                        for c in &col_set {
                            let cell = v.get(c).map(json_inline_preview).unwrap_or_default();
                            row.push(cell);
                        }
                        rows.push(row);
                    }
                    base_meta.push(("Records".into(), rows.len().to_string()));
                    DocBody::Grid {
                        sheets: vec![GridSheet {
                            name: title.clone(),
                            headers: col_set,
                            rows,
                            truncated: raw.lines().count() > 2000,
                        }],
                        sheet_idx: 0,
                        col_offset: 0,
                        sort_col: None,
                        sqlite_tables: Vec::new(),
                        sqlite_path: None,
                        custom_sql: None,
                    }
                } else {
                    open_text_body(&abs, "JSON Lines", file_size, jump_line)?
                }
            }
            FileKind::Yaml => {
                let raw = read_text_capped(&abs, 4 << 20)?;
                let root = data::parse_yaml(&raw);
                let collapsed = HashSet::new();
                let flat = flatten_json(&root, &collapsed);
                DocBody::Tree {
                    root,
                    raw_text: raw,
                    show_raw: false,
                    collapsed,
                    flat,
                    cursor: 0,
                }
            }
            FileKind::Toml => {
                let raw = read_text_capped(&abs, 4 << 20)?;
                let root = data::parse_toml(&raw);
                let collapsed = HashSet::new();
                let flat = flatten_json(&root, &collapsed);
                DocBody::Tree {
                    root,
                    raw_text: raw,
                    show_raw: false,
                    collapsed,
                    flat,
                    cursor: 0,
                }
            }
            FileKind::Xml => {
                let raw = read_text_capped(&abs, 4 << 20)?;
                let root = data::parse_xml_to_json(&raw);
                let collapsed = HashSet::new();
                let flat = flatten_json(&root, &collapsed);
                DocBody::Tree {
                    root,
                    raw_text: raw,
                    show_raw: false,
                    collapsed,
                    flat,
                    cursor: 0,
                }
            }
            FileKind::Csv(delim) => {
                let raw = read_text_capped(&abs, 16 << 20)?;
                let (headers, rows, truncated) = data::parse_csv(&raw, *delim, 5000);
                base_meta.push(("Columns".into(), headers.len().to_string()));
                base_meta.push(("Rows".into(), format!("{}{}", rows.len(), if truncated { "+" } else { "" })));
                DocBody::Grid {
                    sheets: vec![GridSheet {
                        name: title.clone(),
                        headers,
                        rows,
                        truncated,
                    }],
                    sheet_idx: 0,
                    col_offset: 0,
                    sort_col: None,
                    sqlite_tables: Vec::new(),
                    sqlite_path: None,
                    custom_sql: None,
                }
            }
            FileKind::Xlsx => {
                let bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
                let parsed = data::parse_xlsx(&bytes)?;
                base_meta.push(("Sheets".into(), parsed.len().to_string()));
                let sheets = parsed
                    .into_iter()
                    .map(|s: XlsxSheet| GridSheet {
                        name: s.name,
                        headers: s.headers,
                        rows: s.rows,
                        truncated: false,
                    })
                    .collect();
                DocBody::Grid {
                    sheets,
                    sheet_idx: 0,
                    col_offset: 0,
                    sort_col: None,
                    sqlite_tables: Vec::new(),
                    sqlite_path: None,
                    custom_sql: None,
                }
            }
            FileKind::Sqlite => {
                let db = ReadOnlySqlite::open(&abs)?;
                let tables = db.list_tables()?;
                base_meta.push((
                    "Read Mode".into(),
                    if db.is_snapshot {
                        "read-only snapshot (idle WAL)".into()
                    } else {
                        "live read-only".into()
                    },
                ));
                base_meta.push(("Tables/Views".into(), tables.len().to_string()));
                let mut sheets = Vec::new();
                for t in &tables {
                    let quoted = t.name.replace('"', "\"\"");
                    if let Ok(res) = db.query(&format!("SELECT * FROM \"{quoted}\" LIMIT 500"), 500) {
                        sheets.push(GridSheet {
                            name: t.name.clone(),
                            headers: res.columns,
                            rows: res.rows,
                            truncated: res.truncated,
                        });
                    }
                }
                if sheets.is_empty() {
                    sheets.push(GridSheet {
                        name: "(empty)".into(),
                        headers: vec!["No tables found".into()],
                        rows: Vec::new(),
                        truncated: false,
                    });
                }
                DocBody::Grid {
                    sheets,
                    sheet_idx: 0,
                    col_offset: 0,
                    sort_col: None,
                    sqlite_tables: tables,
                    sqlite_path: Some(abs.clone()),
                    custom_sql: None,
                }
            }
            FileKind::Docx => {
                let bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
                let txt = data::extract_docx_text(&bytes)?;
                let lines: Vec<String> = txt.lines().map(String::from).collect();
                DocBody::Text {
                    lang: "Text".into(),
                    lines,
                    _mmap: None,
                    diff_files: Vec::new(),
                    highlight_range: None,
                    search_matches: Vec::new(),
                    search_idx: 0,
                }
            }
            FileKind::Eml => {
                let raw = read_text_capped(&abs, 4 << 20)?;
                let (hdrs, body_txt) = data::parse_eml(&raw);
                let mut lines = Vec::new();
                for (k, v) in &hdrs {
                    base_meta.push((k.clone(), v.clone()));
                    lines.push(format!("{k}: {v}"));
                }
                lines.push("─".repeat(60));
                lines.extend(body_txt.lines().map(String::from));
                DocBody::Text {
                    lang: "Text".into(),
                    lines,
                    _mmap: None,
                    diff_files: Vec::new(),
                    highlight_range: None,
                    search_matches: Vec::new(),
                    search_idx: 0,
                }
            }
            FileKind::Html => {
                let raw = read_text_capped(&abs, 4 << 20)?;
                let txt = data::html_to_text(&raw);
                base_meta.push(("Tip".into(), "Press 'o' to open in default browser".into()));
                DocBody::Text {
                    lang: "Text".into(),
                    lines: txt.lines().map(String::from).collect(),
                    _mmap: None,
                    diff_files: Vec::new(),
                    highlight_range: None,
                    search_matches: Vec::new(),
                    search_idx: 0,
                }
            }
            FileKind::Zip => {
                let bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
                let zlist: Vec<ZipEntry> = data::list_zip(&bytes)?;
                base_meta.push(("Entries".into(), zlist.len().to_string()));
                let entries: Vec<(String, u64)> = zlist
                    .iter()
                    .map(|e| (e.name.clone(), e.uncomp_size as u64))
                    .collect();
                let preview_lines = preview_zip_entry(&bytes, zlist.first());
                DocBody::Archive {
                    entries,
                    selected: 0,
                    preview_lines,
                    is_dir: false,
                }
            }
            FileKind::Tar => {
                let bytes = std::fs::read(&abs).map_err(|e| e.to_string())?;
                let entries = data::list_tar(&bytes);
                base_meta.push(("Entries".into(), entries.len().to_string()));
                let preview_lines = entries
                    .iter()
                    .take(200)
                    .map(|(n, sz)| format!("{:>10}  {n}", fmt_bytes(*sz)))
                    .collect();
                DocBody::Archive {
                    entries,
                    selected: 0,
                    preview_lines,
                    is_dir: false,
                }
            }
            FileKind::Video => open_video_body(&abs, &mut base_meta)?,
            FileKind::Audio => open_audio_body(&abs, &mut base_meta, theme)?,
            FileKind::Diff => open_text_body(&abs, "Diff / Patch", file_size, jump_line)?,
            FileKind::Code(lang) => open_text_body(&abs, lang, file_size, jump_line)?,
            FileKind::Hex => {
                let bytes = read_head(&abs, 65536)?;
                DocBody::Hex {
                    bytes,
                    total_len: file_size,
                }
            }
            FileKind::Directory => unreachable!(),
        };

        let scroll_y = jump_line.map(|(s, _)| s.saturating_sub(4)).unwrap_or(0);
        let select_cursor = jump_line.map(|(s, _)| s.saturating_sub(1)).unwrap_or(0);

        Ok(Self {
            path: abs,
            title,
            kind,
            file_size,
            origin_block,
            meta: base_meta,
            scroll_y,
            scroll_x: 0,
            zoom: 1.0,
            pan_x: 0.5,
            pan_y: 0.5,
            follow: false,
            select_anchor: None,
            select_cursor,
            body,
        })
    }

    pub fn open_compare(
        a: &Path,
        b: &Path,
        mode: CompareMode,
        origin_block: String,
        theme: &Theme,
    ) -> Result<Self, String> {
        let mut doc = Self::open(a, origin_block, None, theme)?;
        let abs_b = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
        let dec_b = platform::decode_image(&abs_b, 0, 0)?;
        let img_b = RgbaImage::from_raw(dec_b.width, dec_b.height, dec_b.rgba);
        let key_b = fnv1a_64(&img_b.pixels[..img_b.pixels.len().min(65536)])
            ^ ((img_b.width as u64) << 32)
            ^ 0xC049;
        if let DocBody::Image {
            compare_path,
            compare_img,
            compare_key,
            compare_mode,
            ..
        } = &mut doc.body
        {
            *compare_path = Some(abs_b.clone());
            *compare_img = Some(img_b);
            *compare_key = key_b;
            *compare_mode = mode;
            let bname = abs_b
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("b");
            doc.title = format!("{} ↔ {}", doc.title, bname);
            doc.meta.push(("Compare B".into(), abs_b.display().to_string()));
        }
        Ok(doc)
    }

    pub fn open_git_diff(cwd: &Path, args: &[String], origin_block: String) -> Result<Self, String> {
        let mut cmd = Command::new("git");
        cmd.current_dir(cwd).args(["--no-pager", "diff"]);
        if args.is_empty() {
            cmd.arg("HEAD");
        } else {
            cmd.args(args);
        }
        let out = cmd.output().map_err(|e| format!("git diff failed: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let lines: Vec<String> = if text.trim().is_empty() {
            vec!["(working tree clean — no diff output)".into()]
        } else {
            text.lines().map(String::from).collect()
        };
        let diff_files = extract_diff_files(&lines);
        let title = if args.is_empty() {
            "git diff".into()
        } else {
            format!("git diff {}", args.join(" "))
        };
        Ok(Self {
            path: cwd.to_path_buf(),
            title,
            kind: FileKind::Diff,
            file_size: text.len() as u64,
            origin_block,
            meta: vec![
                ("Repo".into(), cwd.display().to_string()),
                ("Changed Files".into(), diff_files.len().to_string()),
                ("Lines".into(), lines.len().to_string()),
            ],
            scroll_y: 0,
            scroll_x: 0,
            zoom: 1.0,
            pan_x: 0.5,
            pan_y: 0.5,
            follow: false,
            select_anchor: None,
            select_cursor: 0,
            body: DocBody::Text {
                lang: "Diff / Patch".into(),
                lines,
                _mmap: None,
                diff_files,
                highlight_range: None,
                search_matches: Vec::new(),
                search_idx: 0,
            },
        })
    }

    fn open_dir(abs: PathBuf, title: String, origin_block: String) -> Result<Self, String> {
        let mut entries = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&abs) {
            for ent in rd.flatten() {
                let name = ent.file_name().to_string_lossy().into_owned();
                let is_dir = ent.file_type().map(|t| t.is_dir()).unwrap_or(false);
                let sz = ent.metadata().map(|m| m.len()).unwrap_or(0);
                let label = if is_dir { format!("{name}/") } else { name };
                entries.push((label, sz));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let preview_lines = entries
            .iter()
            .map(|(n, sz)| format!("{:>10}  {n}", fmt_bytes(*sz)))
            .collect();
        Ok(Self {
            path: abs.clone(),
            title: format!("{title}/"),
            kind: FileKind::Directory,
            file_size: 0,
            origin_block,
            meta: vec![
                ("Directory".into(), abs.display().to_string()),
                ("Items".into(), entries.len().to_string()),
            ],
            scroll_y: 0,
            scroll_x: 0,
            zoom: 1.0,
            pan_x: 0.5,
            pan_y: 0.5,
            follow: false,
            select_anchor: None,
            select_cursor: 0,
            body: DocBody::Archive {
                entries,
                selected: 0,
                preview_lines,
                is_dir: true,
            },
        })
    }

    pub fn reload(&mut self, theme: &Theme) {
        if !self.path.is_file() {
            return;
        }
        // Preserve Markdown previous block hashes for live change-gutter highlights!
        let old_md_hashes = match &self.body {
            DocBody::Markdown { blocks, .. } => Some(blocks.iter().filter_map(block_hash).collect::<HashSet<u64>>()),
            _ => None,
        };
        let old_scroll = self.scroll_y;
        let old_page = match &self.body {
            DocBody::Pdf { page_idx, .. } => Some(*page_idx),
            _ => None,
        };
        if let Ok(mut fresh) = Document::open(&self.path, self.origin_block.clone(), None, theme) {
            fresh.zoom = self.zoom;
            fresh.pan_x = self.pan_x;
            fresh.pan_y = self.pan_y;
            fresh.follow = self.follow;
            fresh.scroll_y = old_scroll;
            if let (Some(prev_h), DocBody::Markdown { blocks, prev_hashes, changed_hashes, .. }) =
                (old_md_hashes, &mut fresh.body)
            {
                let cur_h: HashSet<u64> = blocks.iter().filter_map(block_hash).collect();
                *changed_hashes = cur_h.difference(&prev_h).copied().collect();
                *prev_hashes = cur_h;
            }
            if let (Some(p), DocBody::Pdf { page_idx, info, .. }) = (old_page, &mut fresh.body) {
                *page_idx = p.min(info.page_count.saturating_sub(1));
            }
            if fresh.follow {
                fresh.jump_to_end();
            }
            *self = fresh;
        }
    }

    pub fn content_len(&self) -> usize {
        match &self.body {
            DocBody::Text { lines, .. } => lines.len(),
            DocBody::Markdown { lines, .. } => lines.len(),
            DocBody::Tree {
                raw_text,
                show_raw,
                flat,
                ..
            } => {
                if *show_raw {
                    raw_text.lines().count()
                } else {
                    flat.len()
                }
            }
            DocBody::Grid {
                sheets, sheet_idx, ..
            } => sheets.get(*sheet_idx).map(|s| s.rows.len()).unwrap_or(0),
            DocBody::Archive { preview_lines, .. } => preview_lines.len(),
            DocBody::Hex { bytes, .. } => bytes.len().div_ceil(16),
            _ => 0,
        }
    }

    pub fn viewport_rows_for(&self, canvas_h: usize) -> usize {
        match &self.body {
            DocBody::Tree { show_raw: false, .. } => canvas_h.saturating_sub(2).max(1),
            DocBody::Grid { .. } => canvas_h.saturating_sub(2).max(1),
            _ => canvas_h.max(1),
        }
    }

    pub fn max_scroll(&self, canvas_h: usize) -> usize {
        let total = self.content_len();
        let vh = self.viewport_rows_for(canvas_h);
        total.saturating_sub(vh)
    }

    pub fn clamp_scroll(&mut self, canvas_h: usize) {
        let max_s = self.max_scroll(canvas_h);
        if self.scroll_y > max_s {
            self.scroll_y = max_s;
        }
    }

    pub fn scroll_fraction(&self, canvas_h: usize) -> Option<(usize, usize, usize)> {
        let total = self.content_len();
        let vh = self.viewport_rows_for(canvas_h);
        if total <= vh {
            return None;
        }
        Some((self.scroll_y.min(total.saturating_sub(vh)), vh, total))
    }

    pub fn jump_to_end(&mut self) {
        match &mut self.body {
            DocBody::Pdf {
                info,
                page_idx,
                rendered_page,
                ..
            } => {
                *page_idx = info.page_count.saturating_sub(1);
                *rendered_page = None;
            }
            DocBody::Tree { flat, cursor, .. } => {
                *cursor = flat.len().saturating_sub(1);
                self.scroll_y = flat.len().saturating_sub(1);
            }
            _ => {
                let total = self.content_len();
                self.scroll_y = total.saturating_sub(1);
            }
        }
    }

    pub fn rail_items(&self) -> Vec<RailItem> {
        match &self.body {
            DocBody::Pdf {
                info,
                page_idx,
                use_outline_rail,
                ..
            } => {
                if *use_outline_rail && !info.outline.is_empty() {
                    info.outline
                        .iter()
                        .map(|o| RailItem {
                            label: o.title.clone(),
                            detail: format!("p.{}", o.page_1based),
                            depth: o.depth,
                            active: o.page_1based == *page_idx + 1,
                        })
                        .collect()
                } else {
                    (0..info.page_count)
                        .map(|i| RailItem {
                            label: format!("Page {}", i + 1),
                            detail: String::new(),
                            depth: 0,
                            active: i == *page_idx,
                        })
                        .collect()
                }
            }
            DocBody::Markdown {
                headings,
                heading_line_map,
                ..
            } => headings
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let active = heading_line_map
                        .get(i)
                        .map(|&ln| self.scroll_y >= ln)
                        .unwrap_or(false)
                        && heading_line_map
                            .get(i + 1)
                            .map(|&nxt| self.scroll_y < nxt)
                            .unwrap_or(true);
                    RailItem {
                        label: h.title.clone(),
                        detail: format!("H{}", h.level),
                        depth: (h.level as usize).saturating_sub(1),
                        active,
                    }
                })
                .collect(),
            DocBody::Grid {
                sheets,
                sheet_idx,
                sqlite_tables,
                ..
            } => sheets
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    let cnt = sqlite_tables
                        .get(i)
                        .and_then(|t| t.row_count)
                        .unwrap_or(s.rows.len() as u64);
                    RailItem {
                        label: s.name.clone(),
                        detail: format!("{cnt}r"),
                        depth: 0,
                        active: i == *sheet_idx,
                    }
                })
                .collect(),
            DocBody::Text { diff_files, .. } => diff_files
                .iter()
                .map(|(name, line)| RailItem {
                    label: name.clone(),
                    detail: format!("L{}", line + 1),
                    depth: 0,
                    active: self.scroll_y >= *line,
                })
                .collect(),
            DocBody::Image {
                npz_arrays,
                npz_idx,
                frame_count,
                frame_idx,
                ..
            } => {
                if !npz_arrays.is_empty() {
                    npz_arrays
                        .iter()
                        .enumerate()
                        .map(|(i, a)| RailItem {
                            label: a.name.clone(),
                            detail: format!("{:?}", a.shape),
                            depth: 0,
                            active: i == *npz_idx,
                        })
                        .collect()
                } else if *frame_count > 1 {
                    (0..*frame_count)
                        .map(|i| RailItem {
                            label: format!("Frame {}", i + 1),
                            detail: String::new(),
                            depth: 0,
                            active: i == *frame_idx,
                        })
                        .collect()
                } else {
                    Vec::new()
                }
            }
            DocBody::Video {
                timestamps,
                frame_idx,
                show_contact,
                ..
            } => {
                let mut items = vec![RailItem {
                    label: "Contact Sheet".into(),
                    detail: "4x3".into(),
                    depth: 0,
                    active: *show_contact,
                }];
                for (i, ts) in timestamps.iter().enumerate() {
                    items.push(RailItem {
                        label: format!("Frame {}", i + 1),
                        detail: format!("{ts:.1}s"),
                        depth: 0,
                        active: !*show_contact && i == *frame_idx,
                    });
                }
                items
            }
            DocBody::Archive {
                entries, selected, ..
            } => entries
                .iter()
                .enumerate()
                .map(|(i, (name, sz))| RailItem {
                    label: name.clone(),
                    detail: fmt_bytes(*sz),
                    depth: 0,
                    active: i == *selected,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn select_rail(&mut self, idx: usize) {
        match &mut self.body {
            DocBody::Pdf {
                info,
                page_idx,
                rendered_page,
                use_outline_rail,
                ..
            } => {
                let target = if *use_outline_rail && !info.outline.is_empty() {
                    info.outline
                        .get(idx)
                        .map(|o| o.page_1based.saturating_sub(1))
                        .unwrap_or(0)
                } else {
                    idx
                };
                if target < info.page_count {
                    *page_idx = target;
                    *rendered_page = None;
                }
            }
            DocBody::Markdown {
                heading_line_map, ..
            } => {
                if let Some(&ln) = heading_line_map.get(idx) {
                    self.scroll_y = ln;
                }
            }
            DocBody::Grid {
                sheets, sheet_idx, ..
            } => {
                if idx < sheets.len() {
                    *sheet_idx = idx;
                    self.scroll_y = 0;
                    self.scroll_x = 0;
                }
            }
            DocBody::Text { diff_files, .. } => {
                if let Some((_, ln)) = diff_files.get(idx) {
                    self.scroll_y = *ln;
                }
            }
            DocBody::Image {
                npz_arrays,
                npz_idx,
                img,
                content_key,
                frame_idx,
                frame_count,
                ..
            } => {
                if !npz_arrays.is_empty() && idx < npz_arrays.len() {
                    *npz_idx = idx;
                    if let Some(hm) = &npz_arrays[idx].heatmap {
                        *img = hm.clone();
                        *content_key = fnv1a_64(&img.pixels[..img.pixels.len().min(65536)])
                            ^ (idx as u64).wrapping_mul(0x9E37);
                    }
                } else if *frame_count > 1 && idx < *frame_count {
                    *frame_idx = idx;
                    if let Ok(dec) = platform::decode_image(&self.path, idx, 0) {
                        *content_key = fnv1a_64(&dec.rgba[..dec.rgba.len().min(65536)])
                            ^ (idx as u64).wrapping_mul(0x517C);
                        *img = RgbaImage::from_raw(dec.width, dec.height, dec.rgba);
                    }
                }
            }
            DocBody::Video {
                timestamps,
                frame_idx,
                frame_img,
                show_contact,
                ..
            } => {
                if idx == 0 {
                    *show_contact = true;
                } else if idx - 1 < timestamps.len() {
                    *show_contact = false;
                    *frame_idx = idx - 1;
                    *frame_img = None;
                }
            }
            DocBody::Archive {
                entries,
                selected,
                preview_lines,
                is_dir,
            }
                if idx < entries.len() => {
                    *selected = idx;
                    self.scroll_y = 0;
                    if *is_dir {
                        let target = self.path.join(entries[idx].0.trim_end_matches('/'));
                        if target.is_file()
                            && let Ok(txt) = read_text_capped(&target, 256 << 10) {
                                *preview_lines = txt.lines().take(500).map(String::from).collect();
                            }
                    } else if let Ok(bytes) = std::fs::read(&self.path)
                        && let Ok(zlist) = data::list_zip(&bytes) {
                            *preview_lines = preview_zip_entry(&bytes, zlist.get(idx));
                        }
                }
            _ => {}
        }
    }

    pub fn position_badge(&self) -> String {
        match &self.body {
            DocBody::Pdf { info, page_idx, .. } => {
                format!("p.{}/{}", *page_idx + 1, info.page_count.max(1))
            }
            DocBody::Image {
                img,
                compare_mode,
                wipe_pct,
                ..
            } => match compare_mode {
                CompareMode::Off => format!("{}×{} {:.0}%", img.width, img.height, self.zoom * 100.0),
                CompareMode::SideBySide => format!("2-up {:.0}%", self.zoom * 100.0),
                CompareMode::Wipe => format!("wipe {:.0}%", *wipe_pct * 100.0),
                CompareMode::PixelDiff => {
                    if let DocBody::Image {
                        diff_cache: Some((_, _, pct, maxd)),
                        ..
                    } = &self.body
                    {
                        format!("diff {:.2}% (Δ{maxd})", pct)
                    } else {
                        "pixel-diff".into()
                    }
                }
            },
            DocBody::Text { lines, .. } => {
                format!("L{}/{}", (self.scroll_y + 1).min(lines.len().max(1)), lines.len())
            }
            DocBody::Markdown { lines, .. } => {
                format!("L{}/{}", (self.scroll_y + 1).min(lines.len().max(1)), lines.len())
            }
            DocBody::Tree { flat, cursor, .. } => {
                format!("{}/{}", (*cursor + 1).min(flat.len().max(1)), flat.len())
            }
            DocBody::Grid {
                sheets, sheet_idx, ..
            } => {
                let s = sheets.get(*sheet_idx);
                format!(
                    "{} {}r",
                    s.map(|x| x.name.as_str()).unwrap_or(""),
                    s.map(|x| x.rows.len()).unwrap_or(0)
                )
            }
            DocBody::Video {
                timestamps,
                frame_idx,
                show_contact,
                ..
            } => {
                if *show_contact {
                    "filmstrip".into()
                } else {
                    format!("{:.1}s", timestamps.get(*frame_idx).copied().unwrap_or(0.0))
                }
            }
            DocBody::Archive { entries, selected, .. } => {
                format!("{}/{}", (*selected + 1).min(entries.len().max(1)), entries.len())
            }
            DocBody::Hex { total_len, .. } => format!("hex {}", fmt_bytes(*total_len)),
        }
    }

    /// Reference string for `y` copy or `c` agent callout (e.g. `src/foo.rs:L12-L24` or `spec.pdf#p.3`).
    pub fn selection_ref(&self) -> (String, String) {
        let cwd = std::env::current_dir().unwrap_or_default();
        let rel = self
            .path
            .strip_prefix(&cwd)
            .unwrap_or(&self.path)
            .display()
            .to_string();
        match &self.body {
            DocBody::Text { lines, .. } => {
                let (a, b) = if let Some(anch) = self.select_anchor {
                    (anch.min(self.select_cursor), anch.max(self.select_cursor))
                } else {
                    (self.scroll_y, self.scroll_y)
                };
                let loc = if a == b {
                    format!("{rel}:L{}", a + 1)
                } else {
                    format!("{rel}:L{}-L{}", a + 1, b + 1)
                };
                let snippet: String = lines
                    .get(a..=(b.min(lines.len().saturating_sub(1))))
                    .map(|sl| sl.iter().take(8).cloned().collect::<Vec<_>>().join("\n"))
                    .unwrap_or_default();
                (loc, snippet)
            }
            DocBody::Pdf { page_idx, .. } => {
                let loc = format!("{rel}#p.{}", *page_idx + 1);
                let txt = platform::pdf_page_text(&self.path, *page_idx).unwrap_or_default();
                (loc, txt.chars().take(400).collect())
            }
            DocBody::Tree { flat, cursor, .. } => {
                let path = flat.get(*cursor).map(|r| r.path.as_str()).unwrap_or("$");
                let prev = flat.get(*cursor).map(|r| r.preview.clone()).unwrap_or_default();
                (format!("{rel}#{path}"), prev)
            }
            _ => (rel, String::new()),
        }
    }

    pub fn ensure_markdown_layout(
        &mut self,
        width_cols: u16,
        cell_w: u16,
        cell_h: u16,
        theme: &Theme,
        has_kgp: bool,
    ) {
        let DocBody::Markdown {
            blocks,
            changed_hashes,
            layout_sig,
            lines,
            images,
            heading_line_map,
            ..
        } = &mut self.body
        else {
            return;
        };
        let sig = (width_cols, cell_w, cell_h, theme.dark);
        if *layout_sig == sig && !lines.is_empty() {
            return;
        }
        *layout_sig = sig;
        lines.clear();
        images.clear();
        heading_line_map.clear();

        // Optimal editorial reading measure (Glow / iA Writer / Preview feel)
        let wrap_w = (width_cols as usize).saturating_sub(6).clamp(24, 78);
        let max_px_w = ((wrap_w as u32) * (cell_w as u32)).clamp(240, 1400);

        // Subtle 1-row top breathing room below the minimal top bar
        lines.push(RichLine::Text {
            spans: Vec::new(),
            changed: false,
        });

        for blk in blocks.iter() {
            let changed = block_hash(blk).is_some_and(|h| changed_hashes.contains(&h));
            match blk {
                MdBlock::Heading { level, text, hash } => {
                    heading_line_map.push(lines.len());
                    if lines.len() > 1 {
                        lines.push(RichLine::Text {
                            spans: Vec::new(),
                            changed: false,
                        });
                    }
                    // Render H1 as crisp Retina editorial title via CoreText + KGP U=1
                    if *level == 1 && has_kgp {
                        let fg = theme.fg;
                        let rgba_u32 = ((fg.r as u32) << 24)
                            | ((fg.g as u32) << 16)
                            | ((fg.b as u32) << 8)
                            | 0xFF;
                        if let Ok((px, tw, th)) =
                            platform::render_text(text, 25.0, true, rgba_u32, max_px_w as usize)
                        {
                            let img = RgbaImage::from_raw(tw, th, px);
                            let cols = (tw.div_ceil(cell_w.max(1) as u32) as u16).clamp(1, wrap_w as u16);
                            let rows = (th.div_ceil(cell_h.max(1) as u32) as u16).clamp(1, 3);
                            let key = *hash ^ ((cols as u64) << 16) ^ (rows as u64) ^ (theme.dark as u64) ^ 0xE1;
                            let img_idx = images.len();
                            images.push(MdCachedImg { key, img, cols, rows });
                            for r in 0..rows {
                                lines.push(RichLine::ImageRow {
                                    key,
                                    image_idx: img_idx,
                                    img_row: r,
                                    cols,
                                    total_rows: rows,
                                    changed,
                                });
                            }
                            lines.push(RichLine::Text {
                                spans: vec![Span {
                                    text: "─".repeat(wrap_w),
                                    style: Style::plain().fg(theme.border),
                                }],
                                changed: false,
                            });
                            lines.push(RichLine::Text {
                                spans: Vec::new(),
                                changed: false,
                            });
                            continue;
                        }
                    }
                    let (col, underline) = match level {
                        1 => (theme.fg, true),
                        2 => (theme.fg, false),
                        3 => (theme.accent, false),
                        _ => (theme.muted, false),
                    };
                    lines.push(RichLine::Text {
                        spans: vec![Span {
                            text: text.clone(),
                            style: Style::plain().fg(col).bold(),
                        }],
                        changed,
                    });
                    if underline || *level == 2 {
                        lines.push(RichLine::Text {
                            spans: vec![Span {
                                text: "─".repeat(if underline { wrap_w } else { text.chars().count().min(wrap_w) }),
                                style: Style::plain().fg(theme.border),
                            }],
                            changed: false,
                        });
                    }
                    lines.push(RichLine::Text {
                        spans: Vec::new(),
                        changed: false,
                    });
                }
                MdBlock::Paragraph { text, .. } => {
                    for wline in wrap_styled_spans(&style_inline_md(text, theme), wrap_w) {
                        lines.push(RichLine::Text {
                            spans: wline,
                            changed,
                        });
                    }
                    lines.push(RichLine::Text {
                        spans: Vec::new(),
                        changed: false,
                    });
                }
                MdBlock::Bullet {
                    indent,
                    marker,
                    text,
                    ..
                } => {
                    let pad = "  ".repeat((*indent).min(5));
                    let lead = format!("{pad}{marker} ");
                    let lead_w = lead.chars().count();
                    let wrapped = wrap_styled_spans(
                        &style_inline_md(text, theme),
                        wrap_w.saturating_sub(lead_w).max(16),
                    );
                    for (wi, wline) in wrapped.into_iter().enumerate() {
                        let mut spans = vec![Span {
                            text: if wi == 0 {
                                lead.clone()
                            } else {
                                " ".repeat(lead_w)
                            },
                            style: Style::plain().fg(theme.accent).bold(),
                        }];
                        spans.extend(wline);
                        lines.push(RichLine::Text { spans, changed });
                    }
                }
                MdBlock::Quote { alert, lines: ql, .. } => {
                    let bar_col = match alert.as_deref() {
                        Some("WARNING") | Some("CAUTION") => theme.red,
                        Some("IMPORTANT") => theme.magenta,
                        Some("TIP") => theme.green,
                        _ => theme.accent,
                    };
                    if let Some(tag) = alert {
                        lines.push(RichLine::Text {
                            spans: vec![
                                Span {
                                    text: "┃ ".into(),
                                    style: Style::plain().fg(bar_col).bold(),
                                },
                                Span {
                                    text: tag.clone(),
                                    style: Style::plain().fg(bar_col).bold(),
                                },
                            ],
                            changed,
                        });
                    }
                    for q in ql {
                        for wline in wrap_styled_spans(
                            &style_inline_md(q, theme),
                            wrap_w.saturating_sub(3).max(16),
                        ) {
                            let mut spans = vec![Span {
                                text: "┃ ".into(),
                                style: Style::plain().fg(bar_col),
                            }];
                            spans.extend(wline);
                            lines.push(RichLine::Text { spans, changed });
                        }
                    }
                    lines.push(RichLine::Text {
                        spans: Vec::new(),
                        changed: false,
                    });
                }
                MdBlock::Code { lang, lines: cl, .. } => {
                    let lang_norm = normalize_md_lang(lang);
                    if !lang.is_empty() {
                        lines.push(RichLine::Text {
                            spans: vec![
                                Span {
                                    text: "▎ ".into(),
                                    style: Style::plain().fg(theme.border),
                                },
                                Span {
                                    text: lang.clone(),
                                    style: Style::plain().fg(theme.muted).dim(),
                                },
                            ],
                            changed,
                        });
                    }
                    for cln in cl {
                        let mut spans = vec![Span {
                            text: "▎ ".into(),
                            style: Style::plain().fg(theme.border),
                        }];
                        spans.extend(syntax::highlight_line(cln, lang_norm, theme));
                        lines.push(RichLine::Text { spans, changed });
                    }
                    lines.push(RichLine::Text {
                        spans: Vec::new(),
                        changed: false,
                    });
                }
                MdBlock::Mermaid { src, hash } => {
                    if has_kgp
                        && let Some(img) = mermaid::render_mermaid(src, theme, max_px_w) {
                            let cols = (img.width.div_ceil(cell_w.max(1) as u32) as u16)
                                .clamp(4, wrap_w as u16);
                            let rows = (img.height.div_ceil(cell_h.max(1) as u32) as u16)
                                .clamp(2, 40);
                            let key = *hash ^ ((cols as u64) << 16) ^ (rows as u64) ^ 0x4D4552;
                            let img_idx = images.len();
                            images.push(MdCachedImg { key, img, cols, rows });
                            for r in 0..rows {
                                lines.push(RichLine::ImageRow {
                                    key,
                                    image_idx: img_idx,
                                    img_row: r,
                                    cols,
                                    total_rows: rows,
                                    changed,
                                });
                            }
                            lines.push(RichLine::Text {
                                spans: Vec::new(),
                                changed: false,
                            });
                            continue;
                        }
                    for al in mermaid::render_mermaid_ascii(src) {
                        lines.push(RichLine::Text {
                            spans: vec![Span {
                                text: al,
                                style: Style::plain().fg(theme.cyan),
                            }],
                            changed,
                        });
                    }
                }
                MdBlock::Image { alt, target, hash } => {
                    let resolved = self
                        .path
                        .parent()
                        .map(|d| d.join(target))
                        .unwrap_or_else(|| PathBuf::from(target));
                    if has_kgp && resolved.is_file()
                        && let Ok(dec) = platform::decode_image(&resolved, 0, max_px_w as usize) {
                            let img = RgbaImage::from_raw(dec.width, dec.height, dec.rgba);
                            let cols = (img.width.div_ceil(cell_w.max(1) as u32) as u16)
                                .clamp(4, wrap_w as u16);
                            let rows = (img.height.div_ceil(cell_h.max(1) as u32) as u16)
                                .clamp(2, 32);
                            let key = *hash ^ ((cols as u64) << 16) ^ (rows as u64);
                            let img_idx = images.len();
                            images.push(MdCachedImg { key, img, cols, rows });
                            for r in 0..rows {
                                lines.push(RichLine::ImageRow {
                                    key,
                                    image_idx: img_idx,
                                    img_row: r,
                                    cols,
                                    total_rows: rows,
                                    changed,
                                });
                            }
                            continue;
                        }
                    lines.push(RichLine::Text {
                        spans: vec![Span {
                            text: format!("[image: {alt} → {target}]"),
                            style: Style::plain().fg(theme.cyan).italic(),
                        }],
                        changed,
                    });
                }
                MdBlock::Table { headers, rows, .. } => {
                    let ncols = headers.len().max(1);
                    // Proportional booktabs column sizing — no wasted width on short columns!
                    let mut nat_w: Vec<usize> = (0..ncols)
                        .map(|c| {
                            let hw = headers.get(c).map(|s| s.chars().count()).unwrap_or(1);
                            let rw = rows
                                .iter()
                                .filter_map(|r| r.get(c))
                                .map(|s| s.chars().count())
                                .max()
                                .unwrap_or(1);
                            hw.max(rw).max(1)
                        })
                        .collect();
                    let gutter_total = ncols.saturating_sub(1) * 2;
                    let avail = wrap_w.saturating_sub(gutter_total).max(ncols * 3);
                    let sum: usize = nat_w.iter().sum();
                    if sum > avail {
                        // Shrink widest columns first while keeping narrow columns (e.g. `#`) intact
                        let mut excess = sum - avail;
                        while excess > 0 {
                            if let Some((idx, &maxv)) = nat_w.iter().enumerate().max_by_key(|&(_, v)| v) {
                                if maxv <= 4 {
                                    break;
                                }
                                nat_w[idx] -= 1;
                                excess -= 1;
                            } else {
                                break;
                            }
                        }
                    }
                    let table_w = (nat_w.iter().sum::<usize>() + gutter_total).min(wrap_w);
                    let fmt_row = |cells: &[String]| -> String {
                        let mut s = String::new();
                        for (c, &cw) in nat_w.iter().enumerate() {
                            if c > 0 {
                                s.push_str("  ");
                            }
                            let val = cells.get(c).map(|x| x.as_str()).unwrap_or("");
                            let clean = crate::term::width::truncate_cols(val, cw);
                            let used = crate::term::width::str_width(&clean);
                            s.push_str(&clean);
                            if c + 1 < ncols && used < cw {
                                s.push_str(&" ".repeat(cw - used));
                            }
                        }
                        s
                    };
                    lines.push(RichLine::Text {
                        spans: vec![Span {
                            text: fmt_row(headers),
                            style: Style::plain().fg(theme.muted).bold(),
                        }],
                        changed,
                    });
                    lines.push(RichLine::Text {
                        spans: vec![Span {
                            text: "─".repeat(table_w),
                            style: Style::plain().fg(theme.border),
                        }],
                        changed: false,
                    });
                    for r in rows {
                        lines.push(RichLine::Text {
                            spans: vec![Span {
                                text: fmt_row(r),
                                style: Style::plain().fg(theme.fg),
                            }],
                            changed,
                        });
                    }
                    lines.push(RichLine::Text {
                        spans: Vec::new(),
                        changed: false,
                    });
                }
                MdBlock::Rule => {
                    lines.push(RichLine::Text {
                        spans: vec![Span {
                            text: "─".repeat(wrap_w.min(72)),
                            style: Style::plain().fg(theme.border),
                        }],
                        changed: false,
                    });
                }
            }
        }
    }

    pub fn ensure_pdf_page_rendered(&mut self, target_w: u32, target_h: u32) {
        let DocBody::Pdf {
            page_idx,
            rendered_page,
            search_hits,
            hit_idx,
            ..
        } = &mut self.body
        else {
            return;
        };
        let req_w = (target_w as f32 * self.zoom.max(1.0)).round().clamp(120.0, 3200.0) as u32;
        let req_h = (target_h as f32 * self.zoom.max(1.0)).round().clamp(120.0, 3200.0) as u32;
        if let Some((rp, rw, rh, _, _)) = rendered_page
            && *rp == *page_idx
                && rw.abs_diff(req_w) < 96
                && rh.abs_diff(req_h) < 96
            {
                return;
            }
        if let Ok((rgba, w, h)) =
            platform::pdf_render_page(&self.path, *page_idx, req_w as usize, req_h as usize)
        {
            let mut img = RgbaImage::from_raw(w, h, rgba);
            // Paint translucent yellow search-match highlight rectangles directly on the page!
            for (hi, hit) in search_hits.iter().enumerate() {
                if hit.page_idx == *page_idx {
                    let rx = (hit.x0 * w as f32) as i32;
                    let ry = (hit.y0 * h as f32) as i32;
                    let rw = ((hit.x1 - hit.x0) * w as f32).max(6.0) as i32;
                    let rh = ((hit.y1 - hit.y0) * h as f32).max(6.0) as i32;
                    let col = if hi == *hit_idx {
                        [255, 165, 0, 145]
                    } else {
                        [255, 235, 60, 115]
                    };
                    img.fill_rect(rx, ry, rw, rh, col);
                }
            }
            let key = fnv1a_64(&img.pixels[..img.pixels.len().min(32768)])
                ^ ((*page_idx as u64) << 40)
                ^ ((w as u64) << 20)
                ^ (h as u64)
                ^ (search_hits.len() as u64);
            *rendered_page = Some((*page_idx, req_w, req_h, img, key));
        }
    }

    pub fn ensure_video_frame(&mut self) {
        let DocBody::Video {
            timestamps,
            frame_idx,
            frame_img,
            contact_sheet,
            show_contact,
            ..
        } = &mut self.body
        else {
            return;
        };
        if *show_contact {
            if contact_sheet.is_some() {
                return;
            }
            if let Ok(img) = extract_video_contact_sheet(&self.path, timestamps) {
                let key = fnv1a_64(&img.pixels[..img.pixels.len().min(32768)]) ^ 0x564944;
                *contact_sheet = Some((img, key));
            }
        } else {
            if frame_img.is_some() {
                return;
            }
            let ts = timestamps.get(*frame_idx).copied().unwrap_or(0.0);
            if let Ok(img) = extract_video_frame(&self.path, ts, 960) {
                let key = fnv1a_64(&img.pixels[..img.pixels.len().min(32768)])
                    ^ ((*frame_idx as u64) << 32);
                *frame_img = Some((img, key));
            }
        }
    }

    pub fn apply_search(&mut self, query: &str) -> String {
        if query.is_empty() {
            return String::new();
        }
        let ql = query.to_ascii_lowercase();
        match &mut self.body {
            DocBody::Pdf {
                search_query,
                search_hits,
                hit_idx,
                page_idx,
                rendered_page,
                ..
            } => {
                *search_query = query.to_string();
                *search_hits = platform::pdf_search(&self.path, query).unwrap_or_default();
                *hit_idx = 0;
                if let Some(first) = search_hits.first() {
                    *page_idx = first.page_idx;
                    *rendered_page = None;
                    format!("{} matches (p.{})", search_hits.len(), first.page_idx + 1)
                } else {
                    "0 matches".into()
                }
            }
            DocBody::Text {
                lines,
                search_matches,
                search_idx,
                ..
            } => {
                *search_matches = lines
                    .iter()
                    .enumerate()
                    .filter(|(_, l)| l.to_ascii_lowercase().contains(&ql))
                    .map(|(i, _)| i)
                    .collect();
                *search_idx = 0;
                if let Some(&first) = search_matches.first() {
                    self.scroll_y = first.saturating_sub(3);
                    format!("{} matches (L{})", search_matches.len(), first + 1)
                } else {
                    "0 matches".into()
                }
            }
            DocBody::Tree { flat, cursor, .. } => {
                if let Some(pos) = flat.iter().position(|r| {
                    r.key.to_ascii_lowercase().contains(&ql)
                        || r.preview.to_ascii_lowercase().contains(&ql)
                }) {
                    *cursor = pos;
                    self.scroll_y = pos.saturating_sub(3);
                    format!("matched {}", flat[pos].path)
                } else {
                    "0 matches".into()
                }
            }
            DocBody::Grid {
                sheets,
                sheet_idx,
                sqlite_path,
                custom_sql,
                ..
            } => {
                // Allow direct SQL queries in SQLite files when search starts with SELECT
                if let Some(db_path) = sqlite_path.as_ref()
                    && query.trim_start().to_ascii_uppercase().starts_with("SELECT ")
                        && let Ok(db) = ReadOnlySqlite::open(db_path) {
                            match db.query(query, 500) {
                                Ok(res) => {
                                    *custom_sql = Some(query.to_string());
                                    sheets.push(GridSheet {
                                        name: "SQL Query".into(),
                                        headers: res.columns,
                                        rows: res.rows,
                                        truncated: res.truncated,
                                    });
                                    *sheet_idx = sheets.len() - 1;
                                    self.scroll_y = 0;
                                    return format!("SQL ok ({} rows)", sheets[*sheet_idx].rows.len());
                                }
                                Err(e) => return format!("SQL error: {e}"),
                            }
                        }
                if let Some(sh) = sheets.get(*sheet_idx)
                    && let Some(ri) = sh
                        .rows
                        .iter()
                        .position(|r| r.iter().any(|c| c.to_ascii_lowercase().contains(&ql)))
                    {
                        self.scroll_y = ri.saturating_sub(2);
                        return format!("matched row {}", ri + 1);
                    }
                "0 matches".into()
            }
            DocBody::Markdown { lines, .. } => {
                for (i, rl) in lines.iter().enumerate() {
                    if let RichLine::Text { spans, .. } = rl {
                        let joined: String = spans.iter().map(|s| s.text.as_str()).collect();
                        if joined.to_ascii_lowercase().contains(&ql) {
                            self.scroll_y = i.saturating_sub(2);
                            return format!("matched L{}", i + 1);
                        }
                    }
                }
                "0 matches".into()
            }
            _ => String::new(),
        }
    }

    pub fn next_search_match(&mut self, forward: bool) {
        match &mut self.body {
            DocBody::Pdf {
                search_hits,
                hit_idx,
                page_idx,
                rendered_page,
                ..
            } => {
                if search_hits.is_empty() {
                    return;
                }
                *hit_idx = if forward {
                    (*hit_idx + 1) % search_hits.len()
                } else {
                    (*hit_idx + search_hits.len() - 1) % search_hits.len()
                };
                *page_idx = search_hits[*hit_idx].page_idx;
                *rendered_page = None;
            }
            DocBody::Text {
                search_matches,
                search_idx,
                ..
            } => {
                if search_matches.is_empty() {
                    return;
                }
                *search_idx = if forward {
                    (*search_idx + 1) % search_matches.len()
                } else {
                    (*search_idx + search_matches.len() - 1) % search_matches.len()
                };
                self.scroll_y = search_matches[*search_idx].saturating_sub(3);
            }
            _ => {}
        }
    }

    pub fn toggle_tree_node(&mut self) {
        if let DocBody::Tree {
            root,
            collapsed,
            flat,
            cursor,
            ..
        } = &mut self.body
            && let Some(row) = flat.get(*cursor)
                && row.expandable {
                    let p = row.path.clone();
                    if !collapsed.remove(&p) {
                        collapsed.insert(p);
                    }
                    *flat = flatten_json(root, collapsed);
                    if *cursor >= flat.len() {
                        *cursor = flat.len().saturating_sub(1);
                    }
                }
    }
}

fn open_text_body(
    abs: &Path,
    lang: &str,
    file_size: u64,
    jump_line: Option<(usize, Option<usize>)>,
) -> Result<DocBody, String> {
    let (lines, mmap) = if file_size > (16 << 20) {
        let mm = ReadOnlyMmap::open(abs).map_err(|e| e.to_string())?;
        let slice = &mm.as_bytes()[..mm.as_bytes().len().min(4 << 20)];
        let txt = String::from_utf8_lossy(slice);
        let mut ls: Vec<String> = txt.lines().map(String::from).collect();
        ls.push(format!("… [mmap truncated display at 4 MiB of {}]", fmt_bytes(file_size)));
        (ls, Some(mm))
    } else {
        let bytes = std::fs::read(abs).map_err(|e| e.to_string())?;
        let txt = String::from_utf8_lossy(&bytes);
        (txt.lines().map(String::from).collect(), None)
    };
    let diff_files = if lang == "Diff / Patch" {
        extract_diff_files(&lines)
    } else {
        Vec::new()
    };
    let highlight_range = jump_line.map(|(s, e)| {
        let s0 = s.saturating_sub(1);
        let e0 = e.unwrap_or(s).saturating_sub(1).max(s0);
        (s0, e0)
    });
    Ok(DocBody::Text {
        lang: lang.to_string(),
        lines,
        _mmap: mmap,
        diff_files,
        highlight_range,
        search_matches: Vec::new(),
        search_idx: 0,
    })
}

fn open_video_body(abs: &Path, meta: &mut Vec<(String, String)>) -> Result<DocBody, String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration,bit_rate:stream=codec_name,width,height,r_frame_rate",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(abs)
        .output();
    let mut duration_s = 10.0f64;
    let mut fps = 30.0f64;
    if let Ok(o) = out
        && o.status.success() {
            let txt = String::from_utf8_lossy(&o.stdout);
            for line in txt.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    match k {
                        "duration" => {
                            if let Ok(d) = v.parse::<f64>() {
                                duration_s = d.max(0.5);
                                meta.push(("Duration".into(), format!("{d:.1} s")));
                            }
                        }
                        "codec_name" => meta.push(("Codec".into(), v.to_string())),
                        "width" => meta.push(("Width".into(), v.to_string())),
                        "height" => meta.push(("Height".into(), v.to_string())),
                        "r_frame_rate" => {
                            if let Some((a, b)) = v.split_once('/')
                                && let (Ok(n), Ok(d)) = (a.parse::<f64>(), b.parse::<f64>())
                                    && d > 0.0 {
                                        fps = n / d;
                                        meta.push(("FPS".into(), format!("{fps:.2}")));
                                    }
                        }
                        _ => {}
                    }
                }
            }
        }
    let count = 12usize;
    let timestamps: Vec<f64> = (0..count)
        .map(|i| (duration_s * (i as f64 + 0.5)) / count as f64)
        .collect();
    Ok(DocBody::Video {
        duration_s,
        fps,
        timestamps,
        frame_idx: 0,
        frame_img: None,
        contact_sheet: None,
        show_contact: true,
    })
}

fn open_audio_body(
    abs: &Path,
    meta: &mut Vec<(String, String)>,
    theme: &Theme,
) -> Result<DocBody, String> {
    // Decode mono 8kHz s16le via ffmpeg and render a crisp waveform RGBA image!
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(abs)
        .args(["-ac", "1", "-ar", "8000", "-f", "s16le", "-"])
        .output()
        .map_err(|e| format!("ffmpeg audio decode failed: {e}"))?;
    let pcm = &out.stdout;
    let samples = pcm.len() / 2;
    meta.push(("Duration".into(), format!("{:.2} s", samples as f64 / 8000.0)));
    let w = 880u32;
    let h = 240u32;
    let mut img = RgbaImage::new(w, h, [theme.bg.r, theme.bg.g, theme.bg.b, 255]);
    let mid = (h / 2) as i32;
    img.draw_line_aa(0.0, mid as f32, w as f32, mid as f32, 1.0, [theme.border.r, theme.border.g, theme.border.b, 255]);
    if samples > 0 {
        let step = (samples / w as usize).max(1);
        let col = [theme.cyan.r, theme.cyan.g, theme.cyan.b, 255];
        for x in 0..w as usize {
            let start = x * step;
            let end = ((x + 1) * step).min(samples);
            let mut peak = 0i32;
            for s in start..end {
                let v = i16::from_le_bytes([pcm[s * 2], pcm[s * 2 + 1]]) as i32;
                peak = peak.max(v.abs());
            }
            let bar = ((peak as f32 / 32768.0) * (h as f32 * 0.45)) as i32;
            img.fill_rect(x as i32, mid - bar, 1, (bar * 2).max(1), col);
        }
    }
    let key = fnv1a_64(&img.pixels[..img.pixels.len().min(32768)]) ^ 0x415544;
    Ok(DocBody::Image {
        img,
        raw_png: None,
        content_key: key,
        frame_idx: 0,
        frame_count: 1,
        rotation: 0,
        viridis_on: false,
        orig_rgba: None,
        compare_path: None,
        compare_img: None,
        compare_key: 0,
        compare_mode: CompareMode::Off,
        wipe_pct: 0.5,
        diff_cache: None,
        npz_arrays: Vec::new(),
        npz_idx: 0,
    })
}

fn extract_video_frame(path: &Path, ts: f64, max_w: u32) -> Result<RgbaImage, String> {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &format!("{ts:.2}"), "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            &format!("scale='min({max_w},iw)':-2"),
            "-f",
            "image2pipe",
            "-vcodec",
            "ppm",
            "-",
        ])
        .output()
        .map_err(|e| format!("ffmpeg frame failed: {e}"))?;
    let (rgba, w, h) = pnm::decode_pnm(&out.stdout)?;
    Ok(RgbaImage::from_raw(w, h, rgba))
}

fn extract_video_contact_sheet(path: &Path, timestamps: &[f64]) -> Result<RgbaImage, String> {
    let cols = 4u32;
    let rows = 3u32;
    let tw = 240u32;
    let th = 140u32;
    let gap = 6u32;
    let mut sheet = RgbaImage::new(
        cols * tw + (cols + 1) * gap,
        rows * th + (rows + 1) * gap,
        [18, 20, 26, 255],
    );
    for (i, &ts) in timestamps.iter().take((cols * rows) as usize).enumerate() {
        if let Ok(fr) = extract_video_frame(path, ts, tw) {
            let fit = fr.resize_bilinear(tw, th);
            let gx = gap + (i as u32 % cols) * (tw + gap);
            let gy = gap + (i as u32 / cols) * (th + gap);
            sheet.blit(gx as i32, gy as i32, &fit);
            let stamp = format!("{ts:.1}s");
            sheet.fill_rect(gx as i32 + 4, gy as i32 + 4, 44, 14, [0, 0, 0, 175]);
            sheet.draw_bitmap_text(gx as i32 + 7, gy as i32 + 7, &stamp, 1, [245, 245, 250, 255]);
        }
    }
    Ok(sheet)
}

fn extract_diff_files(lines: &[String]) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if let Some(rest) = l.strip_prefix("diff --git ") {
            let name = rest
                .split_whitespace()
                .last()
                .unwrap_or(rest)
                .trim_start_matches("b/")
                .to_string();
            out.push((name, i));
        } else if let Some(rest) = l.strip_prefix("+++ b/")
            && out.last().map(|(_, ln)| i.saturating_sub(*ln) > 5).unwrap_or(true) {
                out.push((rest.to_string(), i));
            }
    }
    out
}

fn preview_zip_entry(zip_bytes: &[u8], entry: Option<&ZipEntry>) -> Vec<String> {
    let Some(e) = entry else {
        return vec!["(empty archive)".into()];
    };
    if e.name.ends_with('/') {
        return vec![format!("Directory: {}", e.name)];
    }
    match data::read_zip_entry(zip_bytes, e, 256 << 10) {
        Ok(raw) => {
            if raw[..raw.len().min(1024)].contains(&0) {
                format_hex_lines(&raw[..raw.len().min(4096)])
            } else {
                String::from_utf8_lossy(&raw)
                    .lines()
                    .take(400)
                    .map(String::from)
                    .collect()
            }
        }
        Err(err) => vec![format!("(cannot extract {}: {err})", e.name)],
    }
}

pub fn format_hex_lines(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::with_capacity(bytes.len().div_ceil(16));
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let mut hex = String::with_capacity(48);
        let mut asc = String::with_capacity(16);
        for (i, &b) in chunk.iter().enumerate() {
            if i == 8 {
                hex.push(' ');
            }
            hex.push_str(&format!("{b:02x} "));
            asc.push(if (0x20..=0x7e).contains(&b) { b as char } else { '.' });
        }
        out.push(format!("{:08x}  {:<49} |{asc}|", row * 16, hex));
    }
    out
}

pub fn flatten_json(root: &Json, collapsed: &HashSet<String>) -> Vec<TreeRow> {
    let mut out = Vec::new();
    flatten_rec(root, "$", "root", 0, collapsed, &mut out);
    out
}

fn flatten_rec(
    val: &Json,
    path: &str,
    key: &str,
    depth: usize,
    collapsed: &HashSet<String>,
    out: &mut Vec<TreeRow>,
) {
    if out.len() >= 10_000 {
        return;
    }
    match val {
        Json::Obj(map) => {
            let is_col = collapsed.contains(path);
            out.push(TreeRow {
                path: path.to_string(),
                depth,
                key: key.to_string(),
                preview: format!("{{ {} keys }}", map.len()),
                expandable: !map.is_empty(),
                is_collapsed: is_col,
                val_kind: "obj",
            });
            if !is_col {
                for (k, v) in map {
                    let child_path = format!("{path}.{k}");
                    flatten_rec(v, &child_path, k, depth + 1, collapsed, out);
                }
            }
        }
        Json::Arr(arr) => {
            let is_col = collapsed.contains(path);
            out.push(TreeRow {
                path: path.to_string(),
                depth,
                key: key.to_string(),
                preview: format!("[ {} items ]", arr.len()),
                expandable: !arr.is_empty(),
                is_collapsed: is_col,
                val_kind: "arr",
            });
            if !is_col {
                for (i, v) in arr.iter().enumerate() {
                    let child_path = format!("{path}[{i}]");
                    flatten_rec(v, &child_path, &format!("[{i}]"), depth + 1, collapsed, out);
                }
            }
        }
        _ => {
            let (kind, prev) = match val {
                Json::Null => ("null", "null".to_string()),
                Json::Bool(b) => ("bool", b.to_string()),
                Json::Num(n) => ("num", n.to_string()),
                Json::Str(s) => ("str", format!("\"{}\"", sanitize(s))),
                _ => ("", String::new()),
            };
            out.push(TreeRow {
                path: path.to_string(),
                depth,
                key: key.to_string(),
                preview: prev,
                expandable: false,
                is_collapsed: false,
                val_kind: kind,
            });
        }
    }
}

fn json_inline_preview(v: &Json) -> String {
    match v {
        Json::Null => "null".into(),
        Json::Bool(b) => b.to_string(),
        Json::Num(n) => n.to_string(),
        Json::Str(s) => s.clone(),
        Json::Arr(a) => format!("[{}]", a.len()),
        Json::Obj(m) => format!("{{{}}}", m.len()),
    }
}

fn block_hash(b: &MdBlock) -> Option<u64> {
    match b {
        MdBlock::Heading { hash, .. }
        | MdBlock::Paragraph { hash, .. }
        | MdBlock::Bullet { hash, .. }
        | MdBlock::Quote { hash, .. }
        | MdBlock::Code { hash, .. }
        | MdBlock::Mermaid { hash, .. }
        | MdBlock::Table { hash, .. }
        | MdBlock::Image { hash, .. } => Some(*hash),
        MdBlock::Rule => None,
    }
}

fn normalize_md_lang(lang: &str) -> &'static str {
    match lang.to_ascii_lowercase().as_str() {
        "rs" | "rust" => "Rust",
        "swift" => "Swift",
        "py" | "python" => "Python",
        "ts" | "tsx" | "typescript" => "TypeScript",
        "js" | "jsx" | "javascript" => "JavaScript",
        "go" => "Go",
        "sql" => "SQL",
        "sh" | "bash" | "zsh" | "shell" => "Shell",
        "lua" => "Lua",
        "diff" | "patch" => "Diff / Patch",
        _ => "Code",
    }
}

fn style_inline_md(line: &str, theme: &Theme) -> Vec<Span> {
    style_inline_md_base(line, theme, Style::plain().fg(theme.fg))
}

fn style_inline_md_base(line: &str, theme: &Theme, base: Style) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut rest = line;
    while !rest.is_empty() {
        // Markdown links `[label](url)` -> render crisp underlined label
        if let Some(after) = rest.strip_prefix('[')
            && let Some(close_b) = after.find("](") {
                let tail = &after[close_b + 2..];
                if let Some(close_p) = tail.find(')') {
                    let label = &after[..close_b];
                    let link_st = Style::plain().fg(theme.accent).underline();
                    let link_st = if base.bold { link_st.bold() } else { link_st };
                    spans.push(Span {
                        text: label.to_string(),
                        style: link_st,
                    });
                    rest = &tail[close_p + 1..];
                    continue;
                }
            }
        if let Some(after) = rest.strip_prefix('`')
            && let Some(end) = after.find('`') {
                let mut st = Style::plain().fg(theme.cyan).bg(theme.surface);
                if base.bold {
                    st = st.bold();
                }
                spans.push(Span {
                    text: format!(" {} ", &after[..end]),
                    style: st,
                });
                rest = &after[end + 1..];
                continue;
            }
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**") {
                spans.extend(style_inline_md_base(&after[..end], theme, base.bold()));
                rest = &after[end + 2..];
                continue;
            }
        if let Some(after) = rest.strip_prefix('*')
            && let Some(end) = after.find('*')
                && end > 0 && !after.starts_with(' ') {
                    spans.extend(style_inline_md_base(&after[..end], theme, base.italic()));
                    rest = &after[end + 1..];
                    continue;
                }
        let mut next = rest.len();
        for (idx, ch) in rest.char_indices().skip(1) {
            if ch == '`' || ch == '*' || ch == '[' {
                next = idx;
                break;
            }
        }
        spans.push(Span {
            text: rest[..next].to_string(),
            style: base,
        });
        rest = &rest[next..];
    }
    spans
}

fn wrap_styled_spans(spans: &[Span], width: usize) -> Vec<Vec<Span>> {
    if width < 8 {
        return vec![spans.to_vec()];
    }
    let mut lines: Vec<Vec<Span>> = vec![Vec::new()];
    let mut cur_w = 0usize;

    for sp in spans {
        // Keep inline code pills atomic unless longer than width
        if sp.style.bg != crate::term::screen::Color::Default {
            let sw = sp.text.chars().count();
            if cur_w > 0 && cur_w + sw > width {
                lines.push(Vec::new());
                cur_w = 0;
            }
            lines.last_mut().unwrap().push(sp.clone());
            cur_w += sw;
            continue;
        }
        let mut chunk = String::new();
        for tok in sp.text.split_inclusive(' ') {
            let tw = tok.chars().count();
            if cur_w > 0 && cur_w + tw > width {
                if !chunk.is_empty() {
                    lines.last_mut().unwrap().push(Span {
                        text: std::mem::take(&mut chunk),
                        style: sp.style,
                    });
                }
                lines.push(Vec::new());
                cur_w = 0;
                let trimmed = tok.trim_start();
                chunk.push_str(trimmed);
                cur_w += trimmed.chars().count();
            } else {
                chunk.push_str(tok);
                cur_w += tw;
            }
        }
        if !chunk.is_empty() {
            lines.last_mut().unwrap().push(Span {
                text: chunk,
                style: sp.style,
            });
        }
    }
    if lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    lines
}

fn read_head(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; max_bytes];
    let n = f.read(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(n);
    Ok(buf)
}

fn read_text_capped(path: &Path, max_bytes: usize) -> Result<String, String> {
    let bytes = read_head(path, max_bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn fmt_bytes(n: u64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else if n < 1024 * 1024 * 1024 {
        format!("{:.1} MB", n as f64 / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", n as f64 / (1024.0 * 1024.0 * 1024.0))
    }
}
