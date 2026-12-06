use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Pnm,
    Svg,
    Pdf,
    Markdown,
    Diff,
    Json,
    Jsonl,
    Yaml,
    Toml,
    Xml,
    Html,
    Csv(char),
    Xlsx,
    Docx,
    Sqlite,
    Zip,
    Tar,
    Npz,
    Eml,
    Video,
    Audio,
    Code(&'static str),
    Directory,
    Hex,
}

impl FileKind {
    pub fn label(&self) -> &'static str {
        match self {
            FileKind::Image => "Image",
            FileKind::Pnm => "PNM Image",
            FileKind::Svg => "SVG Vector",
            FileKind::Pdf => "PDF Document",
            FileKind::Markdown => "Markdown",
            FileKind::Diff => "Diff / Patch",
            FileKind::Json => "JSON",
            FileKind::Jsonl => "JSON Lines",
            FileKind::Yaml => "YAML",
            FileKind::Toml => "TOML",
            FileKind::Xml => "XML / Plist",
            FileKind::Html => "HTML",
            FileKind::Csv('\t') => "TSV Table",
            FileKind::Csv(_) => "CSV Table",
            FileKind::Xlsx => "Excel Workbook",
            FileKind::Docx => "Word Document",
            FileKind::Sqlite => "SQLite Database",
            FileKind::Zip => "ZIP Archive",
            FileKind::Tar => "TAR Archive",
            FileKind::Npz => "NumPy Array",
            FileKind::Eml => "Email (.eml)",
            FileKind::Video => "Video",
            FileKind::Audio => "Audio",
            FileKind::Code(lang) => lang,
            FileKind::Directory => "Directory",
            FileKind::Hex => "Binary / Hex",
        }
    }
}

pub fn detect(path: &Path, head: &[u8]) -> FileKind {
    if path.is_dir() {
        return FileKind::Directory;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // 1. High-confidence binary magic bytes first
    if head.starts_with(b"%PDF-") {
        return FileKind::Pdf;
    }
    if head.starts_with(b"SQLite format 3\0") {
        return FileKind::Sqlite;
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n")
        || head.starts_with(b"\xff\xd8\xff")
        || head.starts_with(b"GIF87a")
        || head.starts_with(b"GIF89a")
        || (head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WEBP")
        || head.starts_with(b"II*\0")
        || head.starts_with(b"MM\0*")
        || head.starts_with(b"BM")
        || head.starts_with(b"\x76\x2f\x31\x01") // OpenEXR
        || head.starts_with(b"8BPS") // PSD
        || (head.len() >= 12
            && &head[4..8] == b"ftyp"
            && matches!(&head[8..12], b"heic" | b"heix" | b"mif1" | b"avif"))
    {
        return FileKind::Image;
    }
    if head.len() >= 2 && head[0] == b'P' && matches!(head[1], b'1'..=b'6') && matches!(head.get(2), Some(b' ' | b'\n' | b'\r' | b'\t')) {
        return FileKind::Pnm;
    }
    if head.starts_with(b"\x93NUMPY") {
        return FileKind::Npz;
    }
    if head.starts_with(b"PK\x03\x04") {
        return match ext.as_str() {
            "xlsx" | "xlsm" => FileKind::Xlsx,
            "docx" => FileKind::Docx,
            "npz" => FileKind::Npz,
            _ => FileKind::Zip,
        };
    }
    if head.len() >= 262 && &head[257..262] == b"ustar" {
        return FileKind::Tar;
    }

    // 2. Extension-guided structured & media types
    match ext.as_str() {
        "svg" => return FileKind::Svg,
        "pdf" => return FileKind::Pdf,
        "md" | "markdown" | "mdx" => return FileKind::Markdown,
        "diff" | "patch" => return FileKind::Diff,
        "json" => return FileKind::Json,
        "jsonl" | "ndjson" => return FileKind::Jsonl,
        "yml" | "yaml" => return FileKind::Yaml,
        "toml" => return FileKind::Toml,
        "xml" | "plist" | "xhtml" | "csproj" => return FileKind::Xml,
        "html" | "htm" => return FileKind::Html,
        "csv" => return FileKind::Csv(','),
        "tsv" => return FileKind::Csv('\t'),
        "xlsx" | "xlsm" => return FileKind::Xlsx,
        "docx" => return FileKind::Docx,
        "db" | "sqlite" | "sqlite3" => return FileKind::Sqlite,
        "zip" | "jar" | "whl" => return FileKind::Zip,
        "tar" | "tgz" => return FileKind::Tar,
        "npz" | "npy" => return FileKind::Npz,
        "eml" => return FileKind::Eml,
        "mp4" | "mov" | "webm" | "mkv" | "m4v" | "avi" => return FileKind::Video,
        "wav" | "mp3" | "m4a" | "flac" | "ogg" | "aac" => return FileKind::Audio,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "tiff" | "tif" | "bmp" | "exr" | "ico" | "qoi" => {
            return FileKind::Image;
        }
        "pgm" | "ppm" | "pbm" | "pnm" => return FileKind::Pnm,
        _ => {}
    }

    // 3. Text vs binary sniff (NUL bytes -> binary hex)
    let sample = &head[..head.len().min(4096)];
    let is_binary = sample.contains(&0);
    if is_binary {
        return FileKind::Hex;
    }

    // 4. Content sniff for extensionless files
    let txt = String::from_utf8_lossy(sample);
    let trimmed = txt.trim_start();
    if trimmed.starts_with("<svg") {
        return FileKind::Svg;
    }
    if trimmed.starts_with("<!DOCTYPE html") || trimmed.starts_with("<html") {
        return FileKind::Html;
    }
    if trimmed.starts_with("diff --git ") || trimmed.starts_with("--- a/") {
        return FileKind::Diff;
    }

    // 5. Code language table
    let lang = match ext.as_str() {
        "rs" => "Rust",
        "swift" => "Swift",
        "py" | "pyi" => "Python",
        "ts" | "tsx" | "mts" => "TypeScript",
        "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
        "go" => "Go",
        "c" | "h" => "C",
        "cc" | "cpp" | "cxx" | "hpp" => "C++",
        "sql" => "SQL",
        "cls" | "trigger" | "apex" => "Apex",
        "lean" => "Lean",
        "slang" | "wgsl" | "glsl" | "hlsl" | "metal" | "vert" | "frag" => "Shader",
        "sh" | "bash" | "zsh" => "Shell",
        "lua" => "Lua",
        "css" | "scss" => "CSS",
        "rb" => "Ruby",
        "java" | "kt" => "Java/Kotlin",
        "zig" => "Zig",
        "log" => "Log",
        _ => {
            if trimmed.starts_with("#!/") && trimmed.contains("python") {
                "Python"
            } else if trimmed.starts_with("#!/") {
                "Shell"
            } else {
                "Text"
            }
        }
    };
    FileKind::Code(lang)
}
