use crate::gfx::canvas::{RgbaImage, viridis};
use crate::parsers::json::Json;
use crate::sys::zlib;
use std::collections::BTreeMap;

/// Parse RFC 4180 CSV or TSV into header + rows (capped for safe memory usage).
pub fn parse_csv(input: &str, delim: char, max_rows: usize) -> (Vec<String>, Vec<Vec<String>>, bool) {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut cur_row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();
    let mut truncated = false;

    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(ch);
            }
        } else if ch == '"' && field.is_empty() {
            in_quotes = true;
        } else if ch == delim {
            cur_row.push(std::mem::take(&mut field));
        } else if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            cur_row.push(std::mem::take(&mut field));
            if !cur_row.iter().all(|c| c.is_empty()) {
                rows.push(std::mem::take(&mut cur_row));
                if rows.len() > max_rows {
                    truncated = true;
                    break;
                }
            } else {
                cur_row.clear();
            }
        } else if ch == '\n' {
            cur_row.push(std::mem::take(&mut field));
            if !cur_row.iter().all(|c| c.is_empty()) {
                rows.push(std::mem::take(&mut cur_row));
                if rows.len() > max_rows {
                    truncated = true;
                    break;
                }
            } else {
                cur_row.clear();
            }
        } else {
            field.push(ch);
        }
    }
    if !field.is_empty() || !cur_row.is_empty() {
        cur_row.push(field);
        rows.push(cur_row);
    }

    if rows.is_empty() {
        return (Vec::new(), Vec::new(), false);
    }
    let headers = rows.remove(0);
    (headers, rows, truncated)
}

/// Safe read-only indented YAML parser -> `Json` tree (zero external crates, zero RUSTSEC).
pub fn parse_yaml(input: &str) -> Json {
    let lines: Vec<(usize, String)> = input
        .lines()
        .filter_map(|raw| {
            let trimmed_end = raw.trim_end();
            let stripped = trimmed_end.trim_start_matches(' ');
            if stripped.is_empty() || stripped.starts_with('#') || stripped == "---" || stripped == "..." {
                return None;
            }
            let indent = trimmed_end.len() - stripped.len();
            Some((indent, stripped.to_string()))
        })
        .collect();
    let mut idx = 0;
    parse_yaml_block(&lines, &mut idx, 0)
}

fn parse_yaml_block(lines: &[(usize, String)], idx: &mut usize, min_indent: usize) -> Json {
    if *idx >= lines.len() {
        return Json::Null;
    }
    if lines[*idx].1.starts_with("- ") || lines[*idx].1 == "-" {
        let base = lines[*idx].0;
        let mut arr = Vec::new();
        while *idx < lines.len() && lines[*idx].0 == base && (lines[*idx].1.starts_with("- ") || lines[*idx].1 == "-") {
            let rest = lines[*idx].1.strip_prefix("- ").unwrap_or("").trim().to_string();
            *idx += 1;
            if rest.is_empty() {
                if *idx < lines.len() && lines[*idx].0 > base {
                    arr.push(parse_yaml_block(lines, idx, base + 1));
                } else {
                    arr.push(Json::Null);
                }
            } else if let Some((k, v)) = split_yaml_kv(&rest) {
                let mut map = BTreeMap::new();
                map.insert(k, parse_yaml_scalar(&v));
                while *idx < lines.len() && lines[*idx].0 > base {
                    let sub_ind = lines[*idx].0;
                    if let Some((sk, sv)) = split_yaml_kv(&lines[*idx].1) {
                        *idx += 1;
                        if sv.is_empty() && *idx < lines.len() && lines[*idx].0 > sub_ind {
                            map.insert(sk, parse_yaml_block(lines, idx, sub_ind + 1));
                        } else {
                            map.insert(sk, parse_yaml_scalar(&sv));
                        }
                    } else {
                        break;
                    }
                }
                arr.push(Json::Obj(map));
            } else {
                arr.push(parse_yaml_scalar(&rest));
            }
        }
        return Json::Arr(arr);
    }

    let base = lines[*idx].0.max(min_indent);
    let mut map = BTreeMap::new();
    while *idx < lines.len() && lines[*idx].0 >= base {
        let cur_indent = lines[*idx].0;
        if cur_indent > base {
            *idx += 1;
            continue;
        }
        let line = lines[*idx].1.clone();
        *idx += 1;
        if let Some((k, v)) = split_yaml_kv(&line) {
            if v.is_empty() || v == "|" || v == ">" {
                if *idx < lines.len() && lines[*idx].0 > cur_indent {
                    if v == "|" || v == ">" {
                        let block_indent = lines[*idx].0;
                        let mut parts = Vec::new();
                        while *idx < lines.len() && lines[*idx].0 >= block_indent {
                            parts.push(lines[*idx].1.clone());
                            *idx += 1;
                        }
                        map.insert(k, Json::Str(parts.join(if v == "|" { "\n" } else { " " })));
                    } else {
                        map.insert(k, parse_yaml_block(lines, idx, cur_indent + 1));
                    }
                } else {
                    map.insert(k, Json::Null);
                }
            } else {
                map.insert(k, parse_yaml_scalar(&v));
            }
        }
    }
    Json::Obj(map)
}

fn split_yaml_kv(line: &str) -> Option<(String, String)> {
    let mut in_sq = false;
    let mut in_dq = false;
    for (i, ch) in line.char_indices() {
        match ch {
            '\'' if !in_dq => in_sq = !in_sq,
            '"' if !in_sq => in_dq = !in_dq,
            ':' if !in_sq && !in_dq => {
                let rest = &line[i + 1..];
                if rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t') {
                    let k = line[..i].trim().trim_matches('"').trim_matches('\'').to_string();
                    let v = strip_yaml_comment(rest.trim());
                    return Some((k, v));
                }
            }
            _ => {}
        }
    }
    None
}

fn strip_yaml_comment(s: &str) -> String {
    let mut in_sq = false;
    let mut in_dq = false;
    for (i, ch) in s.char_indices() {
        match ch {
            '\'' if !in_dq => in_sq = !in_sq,
            '"' if !in_sq => in_dq = !in_dq,
            '#' if !in_sq && !in_dq && (i == 0 || s.as_bytes()[i - 1] == b' ') => {
                return s[..i].trim().to_string();
            }
            _ => {}
        }
    }
    s.to_string()
}

fn parse_yaml_scalar(s: &str) -> Json {
    let s = s.trim();
    if s.is_empty() || s == "null" || s == "~" {
        return Json::Null;
    }
    if s == "true" {
        return Json::Bool(true);
    }
    if s == "false" {
        return Json::Bool(false);
    }
    if ((s.starts_with('[') && s.ends_with(']')) || (s.starts_with('{') && s.ends_with('}')))
        && let Ok(j) = crate::parsers::json::parse(s) {
            return j;
        }
    if !s.starts_with('"') && !s.starts_with('\'')
        && let Ok(n) = s.parse::<f64>() {
            return Json::Num(n);
        }
    Json::Str(s.trim_matches('"').trim_matches('\'').to_string())
}

/// Owned TOML parser -> `Json` tree.
pub fn parse_toml(input: &str) -> Json {
    let mut root = BTreeMap::<String, Json>::new();
    let mut cur_path: Vec<String> = Vec::new();

    for raw in input.lines() {
        let line = strip_yaml_comment(raw.trim());
        if line.is_empty() {
            continue;
        }
        if line.starts_with("[[") && line.ends_with("]]") {
            let inner = &line[2..line.len() - 2];
            cur_path = inner.split('.').map(|s| s.trim().trim_matches('"').to_string()).collect();
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let inner = &line[1..line.len() - 1];
            cur_path = inner.split('.').map(|s| s.trim().trim_matches('"').to_string()).collect();
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            let key = k.trim().trim_matches('"').to_string();
            let val = parse_yaml_scalar(v.trim());
            insert_nested(&mut root, &cur_path, key, val);
        }
    }
    Json::Obj(root)
}

fn insert_nested(root: &mut BTreeMap<String, Json>, path: &[String], key: String, val: Json) {
    if path.is_empty() {
        root.insert(key, val);
        return;
    }
    let entry = root
        .entry(path[0].clone())
        .or_insert_with(|| Json::Obj(BTreeMap::new()));
    if let Json::Obj(sub) = entry {
        insert_nested(sub, &path[1..], key, val);
    }
}

/// Readable XML/HTML text & structure extractor.
pub fn parse_xml_to_json(input: &str) -> Json {
    let mut stack: Vec<(String, BTreeMap<String, Json>, Vec<Json>)> = Vec::new();
    let mut roots: Vec<Json> = Vec::new();
    let mut pos = 0;

    while pos < input.len() {
        let Some(lt) = input[pos..].find('<') else {
            let text = input[pos..].trim();
            if !text.is_empty()
                && let Some(top) = stack.last_mut() {
                    top.2.push(Json::Str(text.to_string()));
                }
            break;
        };
        let text = input[pos..pos + lt].trim();
        if !text.is_empty()
            && let Some(top) = stack.last_mut() {
                top.2.push(Json::Str(decode_xml_entities(text)));
            }
        let start = pos + lt;
        let Some(gt) = input[start..].find('>') else { break };
        let tag = input[start + 1..start + gt].trim();
        pos = start + gt + 1;

        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(close) = tag.strip_prefix('/') {
            let close_name = close.trim();
            if let Some((name, mut attrs, children)) = stack.pop() {
                let node = build_xml_node(&name, &mut attrs, children);
                if let Some(parent) = stack.last_mut() {
                    parent.2.push(node);
                } else {
                    roots.push(node);
                }
                let _ = close_name;
            }
            continue;
        }
        let self_closing = tag.ends_with('/');
        let clean = tag.trim_end_matches('/').trim();
        let name = clean.split_whitespace().next().unwrap_or("node").to_string();
        let attrs = parse_xml_attrs(&clean[name.len()..]);
        if self_closing {
            let mut a = attrs;
            let node = build_xml_node(&name, &mut a, Vec::new());
            if let Some(parent) = stack.last_mut() {
                parent.2.push(node);
            } else {
                roots.push(node);
            }
        } else {
            stack.push((name, attrs, Vec::new()));
        }
    }
    while let Some((name, mut attrs, children)) = stack.pop() {
        let node = build_xml_node(&name, &mut attrs, children);
        if let Some(parent) = stack.last_mut() {
            parent.2.push(node);
        } else {
            roots.push(node);
        }
    }
    if roots.len() == 1 {
        roots.pop().unwrap()
    } else {
        Json::Arr(roots)
    }
}

fn build_xml_node(name: &str, attrs: &mut BTreeMap<String, Json>, children: Vec<Json>) -> Json {
    let mut m = BTreeMap::new();
    if attrs.is_empty() && children.len() == 1 {
        m.insert(name.to_string(), children.into_iter().next().unwrap());
        return Json::Obj(m);
    }
    let mut inner = std::mem::take(attrs);
    if !children.is_empty() {
        inner.insert("_children".into(), Json::Arr(children));
    }
    m.insert(name.to_string(), Json::Obj(inner));
    Json::Obj(m)
}

fn parse_xml_attrs(s: &str) -> BTreeMap<String, Json> {
    let mut map = BTreeMap::new();
    let mut i = 0;
    let b = s.as_bytes();
    while i < b.len() {
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let ks = i;
        while i < b.len() && b[i] != b'=' && !b[i].is_ascii_whitespace() {
            i += 1;
        }
        let key = s[ks..i].trim();
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b'=') {
            i += 1;
        }
        if i >= b.len() || key.is_empty() {
            break;
        }
        let q = b[i];
        if q == b'"' || q == b'\'' {
            i += 1;
            let vs = i;
            while i < b.len() && b[i] != q {
                i += 1;
            }
            let val = decode_xml_entities(&s[vs..i]);
            map.insert(format!("@{key}"), Json::Str(val));
            if i < b.len() {
                i += 1;
            }
        } else {
            while i < b.len() && !b[i].is_ascii_whitespace() {
                i += 1;
            }
        }
    }
    map
}

pub fn decode_xml_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
}

/// Convert HTML into crisp readable text lines (strips `<script>`/`<style>` cleanly).
pub fn html_to_text(html: &str) -> String {
    let mut out = String::new();
    let mut pos = 0;
    let mut skip_tag: Option<&str> = None;
    while pos < html.len() {
        let Some(lt) = html[pos..].find('<') else {
            if skip_tag.is_none() {
                out.push_str(&decode_xml_entities(&html[pos..]));
            }
            break;
        };
        if skip_tag.is_none() {
            let chunk = &html[pos..pos + lt];
            if !chunk.trim().is_empty() {
                out.push_str(&decode_xml_entities(chunk));
            }
        }
        let start = pos + lt;
        let Some(gt) = html[start..].find('>') else { break };
        let tag = html[start + 1..start + gt].trim();
        pos = start + gt + 1;
        let low = tag.to_ascii_lowercase();
        if let Some(sk) = skip_tag {
            if low.starts_with(&format!("/{sk}")) {
                skip_tag = None;
            }
            continue;
        }
        if low.starts_with("script") {
            skip_tag = Some("script");
        } else if low.starts_with("style") {
            skip_tag = Some("style");
        } else if matches!(
            low.split_whitespace().next().unwrap_or(""),
            "p" | "/p" | "div" | "/div" | "br" | "br/" | "li" | "tr" | "h1" | "h2" | "h3" | "h4" | "/h1" | "/h2" | "/h3"
        ) {
            if !out.ends_with('\n') {
                out.push('\n');
            }
            if low.starts_with("li") {
                out.push_str("  • ");
            }
        }
    }
    out
}

/// Owned ZIP archive entry metadata + raw deflate extraction via system `libz`.
#[derive(Clone, Debug)]
pub struct ZipEntry {
    pub name: String,
    pub method: u16,
    pub comp_size: u32,
    pub uncomp_size: u32,
    pub local_header_offset: u32,
}

pub fn list_zip(data: &[u8]) -> Result<Vec<ZipEntry>, String> {
    // Locate End of Central Directory (EOCD: PK\x05\x06) scanning backwards
    let search_start = data.len().saturating_sub(65557);
    let mut eocd = None;
    for i in (search_start..=data.len().saturating_sub(22)).rev() {
        if &data[i..i + 4] == b"PK\x05\x06" {
            eocd = Some(i);
            break;
        }
    }
    let eocd_pos = eocd.ok_or("missing ZIP EOCD record")?;
    let total_entries = u16::from_le_bytes([data[eocd_pos + 10], data[eocd_pos + 11]]) as usize;
    let cd_offset = u32::from_le_bytes([
        data[eocd_pos + 16],
        data[eocd_pos + 17],
        data[eocd_pos + 18],
        data[eocd_pos + 19],
    ]) as usize;

    let mut entries = Vec::with_capacity(total_entries.min(4096));
    let mut p = cd_offset;
    for _ in 0..total_entries {
        if p + 46 > data.len() || &data[p..p + 4] != b"PK\x01\x02" {
            break;
        }
        let method = u16::from_le_bytes([data[p + 10], data[p + 11]]);
        let comp_size = u32::from_le_bytes([data[p + 20], data[p + 21], data[p + 22], data[p + 23]]);
        let uncomp_size = u32::from_le_bytes([data[p + 24], data[p + 25], data[p + 26], data[p + 27]]);
        let name_len = u16::from_le_bytes([data[p + 28], data[p + 29]]) as usize;
        let extra_len = u16::from_le_bytes([data[p + 30], data[p + 31]]) as usize;
        let comment_len = u16::from_le_bytes([data[p + 32], data[p + 33]]) as usize;
        let local_off = u32::from_le_bytes([data[p + 42], data[p + 43], data[p + 44], data[p + 45]]);
        if p + 46 + name_len > data.len() {
            break;
        }
        let name = String::from_utf8_lossy(&data[p + 46..p + 46 + name_len]).into_owned();
        entries.push(ZipEntry {
            name,
            method,
            comp_size,
            uncomp_size,
            local_header_offset: local_off,
        });
        p += 46 + name_len + extra_len + comment_len;
    }
    Ok(entries)
}

pub fn read_zip_entry(data: &[u8], entry: &ZipEntry, max_bytes: usize) -> Result<Vec<u8>, String> {
    let off = entry.local_header_offset as usize;
    if off + 30 > data.len() || &data[off..off + 4] != b"PK\x03\x04" {
        return Err("invalid ZIP local header".into());
    }
    let name_len = u16::from_le_bytes([data[off + 26], data[off + 27]]) as usize;
    let extra_len = u16::from_le_bytes([data[off + 28], data[off + 29]]) as usize;
    let data_start = off + 30 + name_len + extra_len;
    let data_end = data_start + entry.comp_size as usize;
    if data_end > data.len() {
        return Err("truncated ZIP entry".into());
    }
    let raw = &data[data_start..data_end];
    match entry.method {
        0 => Ok(raw[..raw.len().min(max_bytes)].to_vec()),
        8 => zlib::inflate_raw(raw, max_bytes),
        m => Err(format!("unsupported ZIP compression method {m}")),
    }
}

/// Owned `.xlsx` workbook parser using our ZIP + XML helpers (zero `calamine` crate!).
pub struct XlsxSheet {
    pub name: String,
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

pub fn parse_xlsx(data: &[u8]) -> Result<Vec<XlsxSheet>, String> {
    let entries = list_zip(data)?;
    let find = |name: &str| entries.iter().find(|e| e.name == name);

    // 1. Parse sharedStrings.xml if present
    let mut shared_strings = Vec::new();
    if let Some(ss_entry) = find("xl/sharedStrings.xml")
        && let Ok(bytes) = read_zip_entry(data, ss_entry, 16 << 20) {
            let xml = String::from_utf8_lossy(&bytes);
            for si in xml.split("<si").skip(1) {
                let end = si.find("</si>").unwrap_or(si.len());
                let chunk = &si[..end];
                let mut acc = String::new();
                for tpart in chunk.split("<t").skip(1) {
                    if let Some(gt) = tpart.find('>') {
                        let body = &tpart[gt + 1..];
                        if let Some(te) = body.find("</t>") {
                            acc.push_str(&decode_xml_entities(&body[..te]));
                        }
                    }
                }
                shared_strings.push(acc);
            }
        }

    // 2. Collect sheet names from workbook.xml
    let mut sheet_names = Vec::new();
    if let Some(wb_entry) = find("xl/workbook.xml")
        && let Ok(bytes) = read_zip_entry(data, wb_entry, 2 << 20) {
            let xml = String::from_utf8_lossy(&bytes);
            for part in xml.split("<sheet ").skip(1) {
                let end = part.find('>').unwrap_or(part.len());
                let attrs = parse_xml_attrs(&part[..end]);
                if let Some(Json::Str(name)) = attrs.get("@name") {
                    sheet_names.push(name.clone());
                }
            }
        }

    // 3. Parse xl/worksheets/sheet*.xml
    let mut sheet_entries: Vec<&ZipEntry> = entries
        .iter()
        .filter(|e| e.name.starts_with("xl/worksheets/sheet") && e.name.ends_with(".xml"))
        .collect();
    sheet_entries.sort_by(|a, b| a.name.cmp(&b.name));

    let mut sheets = Vec::new();
    for (idx, entry) in sheet_entries.iter().enumerate() {
        let bytes = read_zip_entry(data, entry, 16 << 20)?;
        let xml = String::from_utf8_lossy(&bytes);
        let mut rows: Vec<Vec<String>> = Vec::new();

        for row_chunk in xml.split("<row").skip(1) {
            let rend = row_chunk.find("</row>").unwrap_or(row_chunk.len());
            let rbody = &row_chunk[..rend];
            let mut row_vals: Vec<String> = Vec::new();
            for cell in rbody.split("<c ").skip(1) {
                let cend = cell.find("</c>").or_else(|| cell.find("/>")).unwrap_or(cell.len());
                let cbody = &cell[..cend];
                let tag_end = cbody.find('>').unwrap_or(cbody.len());
                let attrs = parse_xml_attrs(&cbody[..tag_end]);
                let cell_type = attrs.get("@t").and_then(|v| v.as_str()).unwrap_or("");
                let col_idx = attrs
                    .get("@r")
                    .and_then(|v| v.as_str())
                    .map(excel_col_index)
                    .unwrap_or(row_vals.len());
                while row_vals.len() <= col_idx {
                    row_vals.push(String::new());
                }
                let val = if cell_type == "inlineStr" {
                    extract_tag_text(cbody, "t").unwrap_or_default()
                } else if let Some(vraw) = extract_tag_text(cbody, "v") {
                    if cell_type == "s" {
                        vraw.parse::<usize>()
                            .ok()
                            .and_then(|i| shared_strings.get(i).cloned())
                            .unwrap_or(vraw)
                    } else if cell_type == "b" {
                        if vraw == "1" { "TRUE".into() } else { "FALSE".into() }
                    } else {
                        vraw
                    }
                } else {
                    String::new()
                };
                row_vals[col_idx] = val;
            }
            if !row_vals.is_empty() {
                rows.push(row_vals);
            }
            if rows.len() >= 5000 {
                break;
            }
        }

        let name = sheet_names
            .get(idx)
            .cloned()
            .unwrap_or_else(|| format!("Sheet{}", idx + 1));
        let headers = if !rows.is_empty() {
            rows.remove(0)
        } else {
            Vec::new()
        };
        sheets.push(XlsxSheet { name, headers, rows });
    }
    Ok(sheets)
}

fn excel_col_index(cell_ref: &str) -> usize {
    let mut n = 0usize;
    for ch in cell_ref.chars() {
        if ch.is_ascii_alphabetic() {
            n = n * 26 + (ch.to_ascii_uppercase() as usize - 'A' as usize + 1);
        } else {
            break;
        }
    }
    n.saturating_sub(1)
}

fn extract_tag_text(s: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let i = s.find(&open)?;
    let gt = s[i..].find('>')?;
    let body = &s[i + gt + 1..];
    let end = body.find(&close)?;
    Some(decode_xml_entities(&body[..end]))
}

/// Extract clean readable text from `.docx` (`word/document.xml`).
pub fn extract_docx_text(data: &[u8]) -> Result<String, String> {
    let entries = list_zip(data)?;
    let doc = entries
        .iter()
        .find(|e| e.name == "word/document.xml")
        .ok_or("missing word/document.xml")?;
    let bytes = read_zip_entry(data, doc, 16 << 20)?;
    let xml = String::from_utf8_lossy(&bytes);
    let mut out = String::new();
    for para in xml.split("<w:p").skip(1) {
        let pend = para.find("</w:p>").unwrap_or(para.len());
        let pbody = &para[..pend];
        let mut line = String::new();
        for t in pbody.split("<w:t").skip(1) {
            if let Some(gt) = t.find('>') {
                let body = &t[gt + 1..];
                if let Some(end) = body.find("</w:t>") {
                    line.push_str(&decode_xml_entities(&body[..end]));
                }
            }
        }
        if !line.trim().is_empty() {
            out.push_str(&line);
            out.push('\n');
        }
    }
    Ok(out)
}

/// Owned `.npy` / `.npz` parser + Viridis 2D slice heatmap generator (for physics/turbulence sims!).
pub struct NpyArray {
    pub name: String,
    pub dtype: String,
    pub shape: Vec<usize>,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub heatmap: Option<RgbaImage>,
}

pub fn parse_npy(name: &str, data: &[u8]) -> Result<NpyArray, String> {
    if data.len() < 12 || &data[0..6] != b"\x93NUMPY" {
        return Err("invalid .npy magic".into());
    }
    let major = data[6];
    let (hdr_len, hdr_start) = if major == 1 {
        (u16::from_le_bytes([data[8], data[9]]) as usize, 10)
    } else {
        (u32::from_le_bytes([data[8], data[9], data[10], data[11]]) as usize, 12)
    };
    if hdr_start + hdr_len > data.len() {
        return Err("truncated .npy header".into());
    }
    let hdr = String::from_utf8_lossy(&data[hdr_start..hdr_start + hdr_len]);
    let dtype = extract_py_field(&hdr, "descr").unwrap_or_else(|| "unknown".into());
    let shape_s = extract_py_tuple(&hdr, "shape").unwrap_or_default();
    let shape: Vec<usize> = shape_s
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let payload = &data[hdr_start + hdr_len..];

    let total: usize = shape.iter().product::<usize>().max(1);
    let sample_n = total.min(2_000_000);
    let vals = decode_npy_floats(&dtype, payload, sample_n);
    let (mut min, mut max, mut sum) = (f64::INFINITY, f64::NEG_INFINITY, 0.0f64);
    let mut finite_n = 0usize;
    for &v in &vals {
        if v.is_finite() {
            min = min.min(v);
            max = max.max(v);
            sum += v;
            finite_n += 1;
        }
    }
    let mean = if finite_n > 0 { sum / finite_n as f64 } else { 0.0 };
    if !min.is_finite() {
        min = 0.0;
        max = 0.0;
    }

    // Build a 2D Viridis heatmap if array is 2D+ (taking first 2D slice of 3D+ tensors)
    let heatmap = if shape.len() >= 2 {
        let h = shape[shape.len() - 2].clamp(1, 2048);
        let w = shape[shape.len() - 1].clamp(1, 2048);
        if vals.len() >= w * h {
            let span = (max - min).abs().max(1e-12);
            let mut px = vec![0u8; w * h * 4];
            for i in 0..(w * h) {
                let v = vals[i];
                let t = if v.is_finite() {
                    ((v - min) / span) as f32
                } else {
                    0.0
                };
                px[i * 4..i * 4 + 4].copy_from_slice(&viridis(t));
            }
            Some(RgbaImage::from_raw(w as u32, h as u32, px))
        } else {
            None
        }
    } else {
        None
    };

    Ok(NpyArray {
        name: name.to_string(),
        dtype,
        shape,
        min,
        max,
        mean,
        heatmap,
    })
}

pub fn parse_npz(data: &[u8]) -> Result<Vec<NpyArray>, String> {
    if data.starts_with(b"\x93NUMPY") {
        return Ok(vec![parse_npy("array", data)?]);
    }
    let entries = list_zip(data)?;
    let mut out = Vec::new();
    for e in &entries {
        if e.name.ends_with(".npy")
            && let Ok(raw) = read_zip_entry(data, e, 64 << 20) {
                let label = e.name.trim_end_matches(".npy");
                if let Ok(arr) = parse_npy(label, &raw) {
                    out.push(arr);
                }
            }
    }
    Ok(out)
}

fn decode_npy_floats(dtype: &str, payload: &[u8], max_n: usize) -> Vec<f64> {
    let mut out = Vec::new();
    match dtype {
        "<f4" | "f4" => {
            for c in payload.as_chunks::<4>().0.iter().take(max_n) {
                out.push(f32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f64);
            }
        }
        "<f8" | "f8" => {
            for c in payload.as_chunks::<8>().0.iter().take(max_n) {
                out.push(f64::from_le_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]));
            }
        }
        "<i4" | "i4" => {
            for c in payload.as_chunks::<4>().0.iter().take(max_n) {
                out.push(i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f64);
            }
        }
        "|u1" | "u1" => {
            for &b in payload.iter().take(max_n) {
                out.push(b as f64);
            }
        }
        _ => {}
    }
    out
}

fn extract_py_field(s: &str, key: &str) -> Option<String> {
    let pat = format!("'{key}'");
    let i = s.find(&pat)?;
    let rest = &s[i + pat.len()..];
    let colon = rest.find(':')?;
    let val = rest[colon + 1..].trim_start();
    let q = val.chars().next()?;
    if q == '\'' || q == '"' {
        let inner = &val[1..];
        let end = inner.find(q)?;
        Some(inner[..end].to_string())
    } else {
        None
    }
}

fn extract_py_tuple(s: &str, key: &str) -> Option<String> {
    let pat = format!("'{key}'");
    let i = s.find(&pat)?;
    let rest = &s[i + pat.len()..];
    let lp = rest.find('(')?;
    let rp = rest[lp + 1..].find(')')?;
    Some(rest[lp + 1..lp + 1 + rp].to_string())
}

/// Owned `.tar` header listing.
pub fn list_tar(data: &[u8]) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 512 <= data.len() {
        let hdr = &data[pos..pos + 512];
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        let name_end = hdr[0..100].iter().position(|&b| b == 0).unwrap_or(100);
        let name = String::from_utf8_lossy(&hdr[0..name_end]).into_owned();
        let size_s = String::from_utf8_lossy(&hdr[124..136])
            .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
            .to_string();
        let size = u64::from_str_radix(&size_s, 8).unwrap_or(0);
        if !name.is_empty() {
            out.push((name, size));
        }
        let blocks = size.div_ceil(512) as usize;
        pos = pos.saturating_add(512 + blocks * 512);
    }
    out
}

/// Owned RFC 5322 `.eml` parser.
pub fn parse_eml(input: &str) -> (Vec<(String, String)>, String) {
    let (hdr_part, body) = input
        .split_once("\r\n\r\n")
        .or_else(|| input.split_once("\n\n"))
        .unwrap_or((input, ""));
    let mut headers = Vec::new();
    for line in hdr_part.lines() {
        if line.starts_with(' ') || line.starts_with('\t') {
            if let Some(last) = headers.last_mut() {
                let (_, v): &mut (String, String) = last;
                v.push(' ');
                v.push_str(line.trim());
            }
        } else if let Some((k, v)) = line.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            if matches!(kl.as_str(), "from" | "to" | "cc" | "date" | "subject" | "content-type") {
                headers.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
    }
    let clean_body = if body.contains("<html") || body.contains("<HTML") || body.contains("<body") {
        html_to_text(body)
    } else {
        body.to_string()
    };
    (headers, clean_body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_handles_quotes_and_commas() {
        let (h, rows, trunc) = parse_csv("a,b\n\"hello, world\",42\n", ',', 100);
        assert!(!trunc);
        assert_eq!(h, vec!["a", "b"]);
        assert_eq!(rows, vec![vec!["hello, world", "42"]]);
    }

    #[test]
    fn yaml_and_toml_parse_to_json_tree() {
        let y = parse_yaml("name: prev\ncount: 3\nitems:\n  - one\n  - two\n");
        assert_eq!(y.get("name").and_then(|v| v.as_str()), Some("prev"));
        assert_eq!(y.get("count").and_then(|v| v.as_u64()), Some(3));

        let t = parse_toml("[package]\nname = \"prev\"\nversion = 1\n");
        assert_eq!(
            t.get("package").and_then(|p| p.get("name")).and_then(|v| v.as_str()),
            Some("prev")
        );
    }
}
