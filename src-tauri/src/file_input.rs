//! Universal composer file input and shared format inspection helpers.
//!
//! The rule this module protects: any regular file the human picks or drops can
//! enter a prompt safely, without silent failure and without loading unbounded
//! bytes into memory.
//!
//! Classification happens from the file's bytes first and its extension second:
//!
//! 1. Supported inline images (`PNG`, `JPEG`, `GIF`, `WebP`) under the image
//!    ceiling stay on the native `ImageAttachment` path so vision models receive
//!    them inline.
//! 2. PDFs (`%PDF-`) extract page-by-page through `pdf_input` when selectable
//!    text is available; scans, oversized PDFs, or hosts without `pdftotext`
//!    degrade cleanly to a path-backed file attachment with an honest note
//!    instead of refusing the file outright.
//! 3. Common office/document formats (`.docx`, `.xlsx`, `.pptx`, `.odt`, `.rtf`)
//!    extract bounded readable text locally when possible and fall back to a
//!    path-backed reference otherwise.
//! 4. Plain text, code, markup, CSV, JSON and other non-binary files inline up
//!    to [`MAX_INLINE_TEXT_BYTES`] bytes and state when truncated.
//! 5. Any other binary file (archives, media, databases, executables, large
//!    assets) attaches by path and metadata so the agent can inspect or process
//!    it with its tools.
use std::fmt;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::image_input::{self, ImageAttachment};
use crate::pdf_input::{self, PdfAttachment};

/// Largest inline text payload read for a general file attachment (256 KiB).
/// Larger text files inline their leading slice and state `truncated: true`.
pub const MAX_INLINE_TEXT_BYTES: usize = 256 * 1024;

/// Leading bytes inspected to sniff magic numbers and detect NUL bytes.
pub const SNIFF_BYTES: usize = 8 * 1024;

/// Maximum office/archive file size we attempt local text extraction on (32 MiB).
pub const MAX_OFFICE_EXTRACT_BYTES: u64 = 32 * 1024 * 1024;

/// Timeout for bounded helper subprocesses (`unzip`, `tar`, `textutil`).
const HELPER_TIMEOUT: Duration = Duration::from_secs(10);

/// How the composer and prompt builder treat one attached file.
/// Mirrors `FileAttachmentKind` in `src/contracts/types.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileAttachmentKind {
    Image,
    Pdf,
    Text,
    Binary,
}

/// One file inspected by Rust for the composer. Mirrors `FileAttachment` in
/// `src/contracts/types.ts` field for field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileAttachment {
    pub kind: FileAttachmentKind,
    pub name: String,
    pub path: String,
    pub mime_type: String,
    pub byte_length: u64,
    /// Inline text content for `kind == Text`; `None` for other kinds.
    pub content: Option<String>,
    /// True when `content` is a leading slice of a larger file.
    pub truncated: bool,
    /// Optional human/agent note explaining extraction or fallback.
    pub note: Option<String>,
    /// Populated only when `kind == Image`.
    pub image: Option<ImageAttachment>,
    /// Populated only when `kind == Pdf`.
    pub pdf: Option<PdfAttachment>,
}

/// One entry listed from a ZIP or TAR archive (used by workspace previews).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEntry {
    pub name: String,
    pub size_bytes: u64,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileInputError {
    NotAFile(String),
    Io(String),
}

impl fmt::Display for FileInputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FileInputError::NotAFile(path) => write!(formatter, "not a file: {path}"),
            FileInputError::Io(reason) => write!(formatter, "could not read the file: {reason}"),
        }
    }
}

impl std::error::Error for FileInputError {}

/// Lowercase file extension without the leading dot, if any.
pub fn extension_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
}

/// Detects a MIME type from magic bytes first, then file extension, then NUL-byte
/// heuristics.
pub fn detect_mime(path: &Path, head: &[u8]) -> &'static str {
    if let Some(img) = image_input::sniff_mime(head) {
        return img;
    }
    if pdf_input::is_pdf(head) {
        return "application/pdf";
    }
    if head.starts_with(b"SQLite format 3\0") {
        return "application/vnd.sqlite3";
    }
    if head.starts_with(b"{\\rtf") {
        return "application/rtf";
    }
    if head.starts_with(b"BM") && head.len() >= 14 {
        return "image/bmp";
    }
    if head.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return "image/x-icon";
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        let brand = &head[8..12];
        if brand == b"avif" || brand == b"avis" {
            return "image/avif";
        }
        if brand == b"M4A " || brand == b"M4B " {
            return "audio/mp4";
        }
        if brand == b"qt  " {
            return "video/quicktime";
        }
        return "video/mp4";
    }
    if head.len() >= 12 && head.starts_with(b"RIFF") && &head[8..12] == b"WAVE" {
        return "audio/wav";
    }
    if head.starts_with(b"fLaC") {
        return "audio/flac";
    }
    if head.starts_with(b"OggS") {
        return "audio/ogg";
    }
    if head.starts_with(b"ID3")
        || (head.len() >= 2
            && head[0] == 0xFF
            && (head[1] & 0xE0) == 0xE0
            && matches!(extension_lower(path).as_deref(), Some("mp3" | "mp2")))
    {
        return "audio/mpeg";
    }
    if head.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return match extension_lower(path).as_deref() {
            Some("weba") => "audio/webm",
            Some("mkv") => "video/x-matroska",
            _ => "video/webm",
        };
    }
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        return match extension_lower(path).as_deref() {
            Some("docx") => {
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
            Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            Some("pptx") => {
                "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            }
            Some("odt") => "application/vnd.oasis.opendocument.text",
            Some("ods") => "application/vnd.oasis.opendocument.spreadsheet",
            Some("odp") => "application/vnd.oasis.opendocument.presentation",
            Some("epub") => "application/epub+zip",
            Some("jar") => "application/java-archive",
            _ => "application/zip",
        };
    }
    if head.starts_with(&[0x1F, 0x8B]) {
        return "application/gzip";
    }
    if head.starts_with(b"BZh") {
        return "application/x-bzip2";
    }
    if head.starts_with(&[0xFD, b'7', b'z', b'X', b'Z', 0x00]) {
        return "application/x-xz";
    }
    if head.starts_with(&[0x28, 0xB5, 0x2F, 0xFD]) {
        return "application/zstd";
    }
    if head.starts_with(b"7z\xBC\xAF\x27\x1C") {
        return "application/x-7z-compressed";
    }
    if head.starts_with(b"Rar!") {
        return "application/vnd.rar";
    }
    if head.starts_with(b"\0asm") {
        return "application/wasm";
    }
    if head.starts_with(b"\x7fELF") {
        return "application/x-elf";
    }
    if head.starts_with(b"wOF2") {
        return "font/woff2";
    }
    if head.starts_with(b"wOFF") {
        return "font/woff";
    }
    if head.starts_with(b"OTTO") {
        return "font/otf";
    }

    if let Some(ext) = extension_lower(path)
        && let Some(by_ext) = mime_from_extension(&ext)
    {
        return by_ext;
    }

    if !head.contains(&0) {
        "text/plain"
    } else {
        "application/octet-stream"
    }
}

fn mime_from_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "txt" | "log" | "env" | "gitignore" | "editorconfig" => Some("text/plain"),
        "md" | "markdown" | "mdx" => Some("text/markdown"),
        "csv" => Some("text/csv"),
        "tsv" => Some("text/tab-separated-values"),
        "json" | "geojson" => Some("application/json"),
        "jsonl" | "ndjson" => Some("application/x-ndjson"),
        "yaml" | "yml" => Some("application/yaml"),
        "toml" => Some("application/toml"),
        "xml" | "plist" | "xhtml" => Some("application/xml"),
        "html" | "htm" => Some("text/html"),
        "css" | "scss" | "sass" | "less" => Some("text/css"),
        "js" | "mjs" | "cjs" | "jsx" => Some("text/javascript"),
        "ts" | "mts" | "cts" | "tsx" => Some("text/typescript"),
        "vue" | "svelte" => Some("text/plain"),
        "rs" => Some("text/x-rust"),
        "py" | "pyi" => Some("text/x-python"),
        "go" => Some("text/x-go"),
        "java" => Some("text/x-java"),
        "kt" | "kts" => Some("text/x-kotlin"),
        "c" | "h" => Some("text/x-c"),
        "cpp" | "cc" | "cxx" | "hpp" => Some("text/x-c++"),
        "cs" => Some("text/x-csharp"),
        "rb" => Some("text/x-ruby"),
        "php" => Some("text/x-php"),
        "swift" => Some("text/x-swift"),
        "sh" | "bash" | "zsh" | "fish" => Some("text/x-shellscript"),
        "sql" => Some("application/sql"),
        "svg" => Some("image/svg+xml"),
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "bmp" => Some("image/bmp"),
        "ico" => Some("image/x-icon"),
        "avif" => Some("image/avif"),
        "pdf" => Some("application/pdf"),
        "mp3" => Some("audio/mpeg"),
        "wav" => Some("audio/wav"),
        "ogg" | "oga" => Some("audio/ogg"),
        "m4a" => Some("audio/mp4"),
        "aac" => Some("audio/aac"),
        "flac" => Some("audio/flac"),
        "opus" => Some("audio/opus"),
        "mp4" | "m4v" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        "mov" => Some("video/quicktime"),
        "ogv" => Some("video/ogg"),
        "zip" => Some("application/zip"),
        "tar" => Some("application/x-tar"),
        "gz" | "tgz" => Some("application/gzip"),
        "db" | "sqlite" | "sqlite3" => Some("application/vnd.sqlite3"),
        "docx" => Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        "xlsx" => Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
        "pptx" => Some("application/vnd.openxmlformats-officedocument.presentationml.presentation"),
        "odt" => Some("application/vnd.oasis.opendocument.text"),
        "ods" => Some("application/vnd.oasis.opendocument.spreadsheet"),
        "odp" => Some("application/vnd.oasis.opendocument.presentation"),
        "rtf" => Some("application/rtf"),
        "parquet" => Some("application/vnd.apache.parquet"),
        _ => None,
    }
}

/// Reads and classifies any regular file for the composer.
pub fn read_file_attachment(path: &Path) -> Result<FileAttachment, FileInputError> {
    let display = path.display().to_string();
    let metadata =
        std::fs::metadata(path).map_err(|_| FileInputError::NotAFile(display.clone()))?;
    if !metadata.is_file() {
        return Err(FileInputError::NotAFile(display));
    }
    let byte_length = metadata.len();
    let name = path
        .file_name()
        .map(|entry| entry.to_string_lossy().to_string())
        .filter(|entry| !entry.trim().is_empty())
        .unwrap_or_else(|| "file".to_string());

    let mut file =
        std::fs::File::open(path).map_err(|err| FileInputError::Io(err.to_string()))?;
    let mut head = Vec::new();
    file.by_ref()
        .take(SNIFF_BYTES as u64)
        .read_to_end(&mut head)
        .map_err(|err| FileInputError::Io(err.to_string()))?;

    let mime_type = detect_mime(path, &head).to_string();

    // 1. Supported inline image within the image payload cap.
    if image_input::sniff_mime(&head).is_some()
        && byte_length <= image_input::MAX_IMAGE_BYTES as u64
        && let Ok(image) = image_input::read_image_attachment(path)
    {
        return Ok(FileAttachment {
            kind: FileAttachmentKind::Image,
            name: image.name.clone(),
            path: display,
            mime_type: image.mime_type.clone(),
            byte_length,
            content: None,
            truncated: false,
            note: None,
            image: Some(image),
            pdf: None,
        });
    }

    // 2. PDF: extract page-by-page when selectable text is available, otherwise
    //    attach as a path-backed file with an honest note.
    if pdf_input::is_pdf(&head) {
        match pdf_input::read_pdf_attachment(path) {
            Ok(pdf) if pdf.has_text => {
                return Ok(FileAttachment {
                    kind: FileAttachmentKind::Pdf,
                    name: pdf.name.clone(),
                    path: display,
                    mime_type: "application/pdf".to_string(),
                    byte_length,
                    content: None,
                    truncated: false,
                    note: None,
                    image: None,
                    pdf: Some(pdf),
                });
            }
            Ok(_) => {
                return Ok(FileAttachment {
                    kind: FileAttachmentKind::Binary,
                    name,
                    path: display,
                    mime_type: "application/pdf".to_string(),
                    byte_length,
                    content: None,
                    truncated: false,
                    note: Some(
                        "PDF has no selectable text (likely scanned); path attached for tools"
                            .to_string(),
                    ),
                    image: None,
                    pdf: None,
                });
            }
            Err(err) => {
                return Ok(FileAttachment {
                    kind: FileAttachmentKind::Binary,
                    name,
                    path: display,
                    mime_type: "application/pdf".to_string(),
                    byte_length,
                    content: None,
                    truncated: false,
                    note: Some(format!("PDF text not inlined ({err}); path attached for tools")),
                    image: None,
                    pdf: None,
                });
            }
        }
    }

    // 3. Office / RTF documents: extract readable text locally when bounded.
    let ext = extension_lower(path);
    if let Some(ref ext) = ext
        && matches!(ext.as_str(), "docx" | "xlsx" | "pptx" | "odt" | "rtf")
        && byte_length <= MAX_OFFICE_EXTRACT_BYTES
        && let Some((text, truncated)) = extract_office_text(path, ext, MAX_INLINE_TEXT_BYTES)
        && !text.trim().is_empty()
    {
        return Ok(FileAttachment {
            kind: FileAttachmentKind::Text,
            name,
            path: display,
            mime_type,
            byte_length,
            content: Some(text),
            truncated,
            note: Some("Extracted text from document".to_string()),
            image: None,
            pdf: None,
        });
    }

    // 4. Plain text / code / data files (no NUL byte in the sniffed prefix).
    if !head.contains(&0) {
        let mut bytes = head;
        let remaining = MAX_INLINE_TEXT_BYTES.saturating_sub(bytes.len());
        if remaining > 0 {
            let mut extra = Vec::new();
            file.take(remaining as u64 + 1)
                .read_to_end(&mut extra)
                .map_err(|err| FileInputError::Io(err.to_string()))?;
            bytes.extend_from_slice(&extra);
        }
        let truncated = bytes.len() > MAX_INLINE_TEXT_BYTES
            || byte_length > MAX_INLINE_TEXT_BYTES as u64;
        if bytes.len() > MAX_INLINE_TEXT_BYTES {
            bytes.truncate(MAX_INLINE_TEXT_BYTES);
        }
        let content = String::from_utf8_lossy(&bytes).into_owned();
        return Ok(FileAttachment {
            kind: FileAttachmentKind::Text,
            name,
            path: display,
            mime_type,
            byte_length,
            content: Some(content),
            truncated,
            note: None,
            image: None,
            pdf: None,
        });
    }

    // 5. Any other binary file: attach by path and metadata so the agent can
    //    inspect or process it with its tools.
    let note = if image_input::sniff_mime(&head).is_some() {
        Some("Image exceeds inline upload limit; path attached for tools".to_string())
    } else {
        None
    };
    Ok(FileAttachment {
        kind: FileAttachmentKind::Binary,
        name,
        path: display,
        mime_type,
        byte_length,
        content: None,
        truncated: false,
        note,
        image: None,
        pdf: None,
    })
}

// ── Shared office, archive & hex helpers (reused by workspace previews) ─────

/// Formats a compact hex + ASCII preview of the leading bytes of a binary file.
pub fn format_hex_dump(bytes: &[u8], max_bytes: usize) -> String {
    let slice = &bytes[..bytes.len().min(max_bytes)];
    let mut out = String::new();
    for (offset, chunk) in slice.chunks(16).enumerate() {
        let addr = offset * 16;
        out.push_str(&format!("{addr:08x}  "));
        for i in 0..16 {
            if let Some(&b) = chunk.get(i) {
                out.push_str(&format!("{b:02x} "));
            } else {
                out.push_str("   ");
            }
            if i == 7 {
                out.push(' ');
            }
        }
        out.push_str(" |");
        for &b in chunk {
            let ch = if (0x20..=0x7E).contains(&b) {
                b as char
            } else {
                '.'
            };
            out.push(ch);
        }
        out.push_str("|\n");
    }
    out
}

/// Pure-Rust ZIP Central Directory listing. Works on stored and deflated ZIPs
/// alike because Central Directory metadata is uncompressed.
pub fn list_zip_entries(path: &Path, max_entries: usize) -> Option<Vec<ArchiveEntry>> {
    let mut file = std::fs::File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    if file_len < 22 {
        return None;
    }

    // End of Central Directory (EOCD) sits within the last 65,557 bytes.
    let search_len = file_len.min(65_557) as usize;
    let search_start = file_len - search_len as u64;
    file.seek(SeekFrom::Start(search_start)).ok()?;
    let mut tail = vec![0u8; search_len];
    file.read_exact(&mut tail).ok()?;

    let mut eocd_pos = None;
    for i in (0..=tail.len().saturating_sub(22)).rev() {
        if &tail[i..i + 4] == b"PK\x05\x06" {
            let comment_len = u16::from_le_bytes([tail[i + 20], tail[i + 21]]) as usize;
            if i + 22 + comment_len == tail.len() {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let eocd = eocd_pos?;
    let total_entries = u16::from_le_bytes([tail[eocd + 10], tail[eocd + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        tail[eocd + 12],
        tail[eocd + 13],
        tail[eocd + 14],
        tail[eocd + 15],
    ]) as u64;
    let cd_offset = u32::from_le_bytes([
        tail[eocd + 16],
        tail[eocd + 17],
        tail[eocd + 18],
        tail[eocd + 19],
    ]) as u64;

    // Guard against corrupted or zip64/oversized central directories.
    if cd_offset.saturating_add(cd_size) > file_len || cd_size > 16 * 1024 * 1024 {
        return None;
    }

    file.seek(SeekFrom::Start(cd_offset)).ok()?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd).ok()?;

    let mut entries = Vec::new();
    let mut pos = 0usize;
    while pos + 46 <= cd.len() && entries.len() < max_entries && entries.len() < total_entries {
        if &cd[pos..pos + 4] != b"PK\x01\x02" {
            break;
        }
        let uncompressed =
            u32::from_le_bytes([cd[pos + 24], cd[pos + 25], cd[pos + 26], cd[pos + 27]]) as u64;
        let name_len = u16::from_le_bytes([cd[pos + 28], cd[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[pos + 30], cd[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[pos + 32], cd[pos + 33]]) as usize;
        let name_start = pos + 46;
        let name_end = name_start.saturating_add(name_len);
        if name_end > cd.len() {
            break;
        }
        let name = String::from_utf8_lossy(&cd[name_start..name_end]).into_owned();
        let is_dir = name.ends_with('/');
        entries.push(ArchiveEntry {
            name,
            size_bytes: if is_dir { 0 } else { uncompressed },
            is_dir,
        });
        pos = name_end
            .saturating_add(extra_len)
            .saturating_add(comment_len);
    }

    Some(entries)
}

/// Lists entries of a `.tar`, `.tar.gz`, or `.tgz` archive via argv-only `tar`.
pub fn list_tar_entries(path: &Path, max_entries: usize) -> Option<Vec<ArchiveEntry>> {
    let ext = extension_lower(path).unwrap_or_default();
    let flag = if ext == "gz" || ext == "tgz" {
        "-tzf"
    } else {
        "-tf"
    };
    let output = run_capped_command("tar", &[flag], path, &[], 512 * 1024)?;
    let text = String::from_utf8_lossy(&output);
    let mut entries = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let is_dir = trimmed.ends_with('/');
        entries.push(ArchiveEntry {
            name: trimmed.to_string(),
            size_bytes: 0,
            is_dir,
        });
        if entries.len() >= max_entries {
            break;
        }
    }
    Some(entries)
}

/// Reads a single entry from a ZIP archive: first tries pure-Rust stored
/// extraction (zero subprocesses for uncompressed entries), then falls back to
/// argv-only `unzip -p` for deflated entries.
fn read_zip_member(path: &Path, member: &str, byte_cap: usize) -> Option<Vec<u8>> {
    if let Some(stored) = read_stored_zip_member(path, member, byte_cap) {
        return Some(stored);
    }
    run_capped_command("unzip", &["-p"], path, &[member], byte_cap)
}

/// Pure-Rust reader for Method 0 (stored) ZIP entries.
fn read_stored_zip_member(path: &Path, target: &str, byte_cap: usize) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    if !(30..=MAX_OFFICE_EXTRACT_BYTES).contains(&file_len) {
        return None;
    }

    // Locate the member via the Central Directory so data descriptors are handled cleanly.
    let search_len = file_len.min(65_557) as usize;
    file.seek(SeekFrom::Start(file_len - search_len as u64)).ok()?;
    let mut tail = vec![0u8; search_len];
    file.read_exact(&mut tail).ok()?;

    let mut eocd_pos = None;
    for i in (0..=tail.len().saturating_sub(22)).rev() {
        if &tail[i..i + 4] == b"PK\x05\x06" {
            let comment_len = u16::from_le_bytes([tail[i + 20], tail[i + 21]]) as usize;
            if i + 22 + comment_len == tail.len() {
                eocd_pos = Some(i);
                break;
            }
        }
    }
    let eocd = eocd_pos?;
    let cd_size = u32::from_le_bytes([
        tail[eocd + 12],
        tail[eocd + 13],
        tail[eocd + 14],
        tail[eocd + 15],
    ]) as u64;
    let cd_offset = u32::from_le_bytes([
        tail[eocd + 16],
        tail[eocd + 17],
        tail[eocd + 18],
        tail[eocd + 19],
    ]) as u64;
    if cd_offset.saturating_add(cd_size) > file_len || cd_size > 16 * 1024 * 1024 {
        return None;
    }

    file.seek(SeekFrom::Start(cd_offset)).ok()?;
    let mut cd = vec![0u8; cd_size as usize];
    file.read_exact(&mut cd).ok()?;

    let mut pos = 0usize;
    while pos + 46 <= cd.len() {
        if &cd[pos..pos + 4] != b"PK\x01\x02" {
            break;
        }
        let method = u16::from_le_bytes([cd[pos + 10], cd[pos + 11]]);
        let uncompressed =
            u32::from_le_bytes([cd[pos + 24], cd[pos + 25], cd[pos + 26], cd[pos + 27]]) as usize;
        let name_len = u16::from_le_bytes([cd[pos + 28], cd[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([cd[pos + 30], cd[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([cd[pos + 32], cd[pos + 33]]) as usize;
        let local_offset =
            u32::from_le_bytes([cd[pos + 42], cd[pos + 43], cd[pos + 44], cd[pos + 45]]) as u64;
        let name_start = pos + 46;
        let name_end = name_start.saturating_add(name_len);
        if name_end > cd.len() {
            break;
        }
        if &cd[name_start..name_end] == target.as_bytes() {
            if method != 0 {
                return None;
            }
            file.seek(SeekFrom::Start(local_offset)).ok()?;
            let mut local = [0u8; 30];
            file.read_exact(&mut local).ok()?;
            if &local[0..4] != b"PK\x03\x04" {
                return None;
            }
            let l_name_len = u16::from_le_bytes([local[26], local[27]]) as u64;
            let l_extra_len = u16::from_le_bytes([local[28], local[29]]) as u64;
            let data_start = local_offset + 30 + l_name_len + l_extra_len;
            file.seek(SeekFrom::Start(data_start)).ok()?;
            let to_read = uncompressed.min(byte_cap);
            let mut data = vec![0u8; to_read];
            file.read_exact(&mut data).ok()?;
            return Some(data);
        }
        pos = name_end
            .saturating_add(extra_len)
            .saturating_add(comment_len);
    }
    None
}

/// Runs an argv-only command with a bounded timeout and stdout cap.
fn run_capped_command(
    program: &str,
    pre_args: &[&str],
    path: &Path,
    post_args: &[&str],
    byte_cap: usize,
) -> Option<Vec<u8>> {
    let mut child = Command::new(program)
        .args(pre_args)
        .arg(path)
        .args(post_args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(byte_cap as u64).read_to_end(&mut buf);
        buf
    });

    let deadline = Instant::now() + HELPER_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    drop(reader);
                    return None;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                drop(reader);
                return None;
            }
        }
    };

    let bytes = reader.join().ok()?;
    if !status.success() && bytes.is_empty() {
        return None;
    }
    Some(bytes)
}

/// Extracts bounded human-readable text/Markdown from `.docx`, `.xlsx`, `.pptx`,
/// `.odt`, and `.rtf` files. Returns `(text, truncated)`.
pub fn extract_office_text(
    path: &Path,
    ext: &str,
    max_bytes: usize,
) -> Option<(String, bool)> {
    let xml_cap = max_bytes.saturating_mul(6).min(8 * 1024 * 1024);
    let raw = match ext {
        "docx" => {
            let xml = read_zip_member(path, "word/document.xml", xml_cap)?;
            extract_docx_xml(&String::from_utf8_lossy(&xml))
        }
        "odt" => {
            let xml = read_zip_member(path, "content.xml", xml_cap)?;
            extract_odt_xml(&String::from_utf8_lossy(&xml))
        }
        "pptx" => extract_pptx_text(path, xml_cap)?,
        "xlsx" => extract_xlsx_text(path, xml_cap)?,
        "rtf" => extract_rtf_text(path, max_bytes)?,
        _ => return None,
    };

    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.len() <= max_bytes {
        return Some((trimmed, false));
    }
    let mut cut = max_bytes;
    while cut > 0 && !trimmed.is_char_boundary(cut) {
        cut -= 1;
    }
    Some((trimmed[..cut].to_string(), true))
}

fn unescape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(idx) = rest.find('&') {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + 1..];
        if let Some(semi) = after.find(';') {
            let entity = &after[..semi];
            match entity {
                "amp" => out.push('&'),
                "lt" => out.push('<'),
                "gt" => out.push('>'),
                "quot" => out.push('"'),
                "apos" => out.push('\''),
                _ if entity.starts_with('#') => {
                    let parsed = if let Some(hex) =
                        entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X"))
                    {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        entity[1..].parse::<u32>().ok()
                    };
                    if let Some(ch) = parsed.and_then(char::from_u32) {
                        out.push(ch);
                    }
                }
                _ => {
                    out.push('&');
                    out.push_str(entity);
                    out.push(';');
                }
            }
            rest = &after[semi + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Extracts paragraphs, headings, tabs, line breaks and tables from OOXML
/// `word/document.xml`.
pub fn extract_docx_xml(xml: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_text = false;
    let mut in_cell = false;
    let mut row_cells: Vec<String> = Vec::new();
    let mut heading_level: Option<usize> = None;

    let mut rest = xml;
    while !rest.is_empty() {
        if let Some(lt) = rest.find('<') {
            if in_text && lt > 0 {
                current.push_str(&unescape_xml(&rest[..lt]));
            }
            let after_lt = &rest[lt + 1..];
            let Some(gt) = after_lt.find('>') else {
                break;
            };
            let tag = &after_lt[..gt];
            rest = &after_lt[gt + 1..];

            let tag_name = tag
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/');

            if tag_name == "w:pStyle" {
                if let Some(val) = extract_xml_attr(tag, "w:val")
                    && let Some(num) = val
                        .strip_prefix("Heading")
                        .and_then(|s| s.parse::<usize>().ok())
                    && (1..=6).contains(&num)
                {
                    heading_level = Some(num);
                }
            } else if tag_name == "w:t" && !tag.ends_with('/') {
                in_text = true;
            } else if tag_name == "/w:t" {
                in_text = false;
            } else if tag_name == "w:tab" {
                current.push('\t');
            } else if tag_name == "w:br" || tag_name == "w:cr" {
                current.push('\n');
            } else if tag_name == "w:tr" {
                row_cells.clear();
            } else if tag_name == "w:tc" {
                in_cell = true;
                current.clear();
            } else if tag_name == "/w:tc" {
                row_cells.push(current.trim().replace('\n', " "));
                current.clear();
                in_cell = false;
            } else if tag_name == "/w:tr" {
                if !row_cells.is_empty() {
                    lines.push(format!("| {} |", row_cells.join(" | ")));
                }
                row_cells.clear();
            } else if tag_name == "/w:p" {
                if in_cell {
                    if !current.is_empty() && !current.ends_with(' ') {
                        current.push(' ');
                    }
                } else {
                    let text = current.trim().to_string();
                    if !text.is_empty() {
                        if let Some(level) = heading_level.take() {
                            lines.push(format!("{} {}", "#".repeat(level), text));
                        } else {
                            lines.push(text);
                        }
                    }
                    heading_level = None;
                    current.clear();
                }
            }
        } else {
            if in_text {
                current.push_str(&unescape_xml(rest));
            }
            break;
        }
    }

    lines.join("\n\n")
}

fn extract_odt_xml(xml: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut rest = xml;
    while !rest.is_empty() {
        if let Some(lt) = rest.find('<') {
            if depth > 0 && lt > 0 {
                current.push_str(&unescape_xml(&rest[..lt]));
            }
            let after_lt = &rest[lt + 1..];
            let Some(gt) = after_lt.find('>') else {
                break;
            };
            let tag = &after_lt[..gt];
            rest = &after_lt[gt + 1..];
            let tag_name = tag
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/');

            if (tag_name == "text:p" || tag_name == "text:h") && !tag.ends_with('/') {
                depth += 1;
            } else if tag_name == "/text:p" || tag_name == "/text:h" {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let text = current.trim().to_string();
                    if !text.is_empty() {
                        lines.push(text);
                    }
                    current.clear();
                }
            } else if tag_name == "text:tab" {
                current.push('\t');
            } else if tag_name == "text:line-break" {
                current.push('\n');
            }
        } else {
            break;
        }
    }
    lines.join("\n\n")
}

fn extract_pptx_text(path: &Path, xml_cap: usize) -> Option<String> {
    let entries = list_zip_entries(path, 500)?;
    let mut slides: Vec<(usize, String)> = entries
        .into_iter()
        .filter_map(|entry| {
            let num = entry
                .name
                .strip_prefix("ppt/slides/slide")?
                .strip_suffix(".xml")?
                .parse::<usize>()
                .ok()?;
            Some((num, entry.name))
        })
        .collect();
    slides.sort_by_key(|(num, _)| *num);

    let mut sections = Vec::new();
    for (num, member) in slides.into_iter().take(60) {
        let Some(bytes) = read_zip_member(path, &member, xml_cap / 4) else {
            continue;
        };
        let xml = String::from_utf8_lossy(&bytes);
        let text = extract_tag_runs(&xml, "a:t", "/a:p");
        if !text.trim().is_empty() {
            sections.push(format!("## Slide {num}\n\n{text}"));
        }
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

fn extract_tag_runs(xml: &str, text_tag: &str, para_close_tag: &str) -> String {
    let close_text_tag = format!("/{text_tag}");
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut in_text = false;
    let mut rest = xml;
    while !rest.is_empty() {
        if let Some(lt) = rest.find('<') {
            if in_text && lt > 0 {
                current.push_str(&unescape_xml(&rest[..lt]));
            }
            let after_lt = &rest[lt + 1..];
            let Some(gt) = after_lt.find('>') else {
                break;
            };
            let tag = &after_lt[..gt];
            rest = &after_lt[gt + 1..];
            let tag_name = tag
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/');
            if tag_name == text_tag && !tag.ends_with('/') {
                in_text = true;
            } else if tag_name == close_text_tag {
                in_text = false;
            } else if tag_name == para_close_tag {
                let text = current.trim().to_string();
                if !text.is_empty() {
                    lines.push(text);
                }
                current.clear();
            }
        } else {
            break;
        }
    }
    lines.join("\n")
}

fn extract_xlsx_text(path: &Path, xml_cap: usize) -> Option<String> {
    let shared: Vec<String> = read_zip_member(path, "xl/sharedStrings.xml", xml_cap)
        .map(|bytes| parse_xlsx_shared_strings(&String::from_utf8_lossy(&bytes)))
        .unwrap_or_default();

    let entries = list_zip_entries(path, 500)?;
    let mut sheets: Vec<(usize, String)> = entries
        .into_iter()
        .filter_map(|entry| {
            let num = entry
                .name
                .strip_prefix("xl/worksheets/sheet")?
                .strip_suffix(".xml")?
                .parse::<usize>()
                .ok()?;
            Some((num, entry.name))
        })
        .collect();
    sheets.sort_by_key(|(num, _)| *num);

    let mut sections = Vec::new();
    for (num, member) in sheets.into_iter().take(5) {
        let Some(bytes) = read_zip_member(path, &member, xml_cap / 2) else {
            continue;
        };
        let rows = parse_xlsx_sheet_rows(&String::from_utf8_lossy(&bytes), &shared, 200);
        if rows.is_empty() {
            continue;
        }
        let max_cols = rows.iter().map(|r| r.len()).max().unwrap_or(0).clamp(1, 30);
        let mut table = Vec::new();
        table.push(format!("## Sheet {num}"));
        let header = rows[0]
            .iter()
            .take(max_cols)
            .map(|c| c.replace('|', "\\|"))
            .chain(std::iter::repeat_n(
                String::new(),
                max_cols.saturating_sub(rows[0].len()),
            ))
            .collect::<Vec<_>>();
        table.push(format!("| {} |", header.join(" | ")));
        table.push(format!(
            "| {} |",
            std::iter::repeat_n("---", max_cols)
                .collect::<Vec<_>>()
                .join(" | ")
        ));
        for row in rows.iter().skip(1) {
            let cells = row
                .iter()
                .take(max_cols)
                .map(|c| c.replace('|', "\\|"))
                .chain(std::iter::repeat_n(
                    String::new(),
                    max_cols.saturating_sub(row.len()),
                ))
                .collect::<Vec<_>>();
            table.push(format!("| {} |", cells.join(" | ")));
        }
        sections.push(table.join("\n"));
    }
    if sections.is_empty() {
        None
    } else {
        Some(sections.join("\n\n"))
    }
}

fn parse_xlsx_shared_strings(xml: &str) -> Vec<String> {
    let mut strings = Vec::new();
    let mut current = String::new();
    let mut in_si = false;
    let mut in_t = false;
    let mut rest = xml;
    while !rest.is_empty() {
        if let Some(lt) = rest.find('<') {
            if in_si && in_t && lt > 0 {
                current.push_str(&unescape_xml(&rest[..lt]));
            }
            let after_lt = &rest[lt + 1..];
            let Some(gt) = after_lt.find('>') else {
                break;
            };
            let tag = &after_lt[..gt];
            rest = &after_lt[gt + 1..];
            let tag_name = tag
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/');
            if tag_name == "si" && !tag.ends_with('/') {
                in_si = true;
                current.clear();
            } else if tag_name == "/si" {
                strings.push(std::mem::take(&mut current));
                in_si = false;
            } else if tag_name == "t" && !tag.ends_with('/') {
                in_t = true;
            } else if tag_name == "/t" {
                in_t = false;
            }
        } else {
            break;
        }
    }
    strings
}

fn parse_xlsx_sheet_rows(xml: &str, shared: &[String], max_rows: usize) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell_type = String::new();
    let mut cell_val = String::new();
    let mut in_row = false;
    let mut in_val = false;
    let mut rest = xml;

    while !rest.is_empty() && rows.len() < max_rows {
        if let Some(lt) = rest.find('<') {
            if in_val && lt > 0 {
                cell_val.push_str(&unescape_xml(&rest[..lt]));
            }
            let after_lt = &rest[lt + 1..];
            let Some(gt) = after_lt.find('>') else {
                break;
            };
            let tag = &after_lt[..gt];
            rest = &after_lt[gt + 1..];
            let tag_name = tag
                .split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/');
            if tag_name == "row" && !tag.ends_with('/') {
                in_row = true;
                row.clear();
            } else if tag_name == "/row" {
                if in_row && row.iter().any(|cell| !cell.trim().is_empty()) {
                    rows.push(std::mem::take(&mut row));
                }
                in_row = false;
            } else if tag_name == "c" && !tag.ends_with('/') {
                cell_type = extract_xml_attr(tag, "t").unwrap_or_default();
                cell_val.clear();
            } else if tag_name == "/c" {
                let value = if cell_type == "s" {
                    cell_val
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|idx| shared.get(idx))
                        .cloned()
                        .unwrap_or_default()
                } else {
                    cell_val.trim().to_string()
                };
                row.push(value.replace('\n', " "));
                cell_type.clear();
                cell_val.clear();
            } else if (tag_name == "v" || tag_name == "t") && !tag.ends_with('/') {
                in_val = true;
            } else if tag_name == "/v" || tag_name == "/t" {
                in_val = false;
            }
        } else {
            break;
        }
    }
    rows
}

fn extract_rtf_text(path: &Path, max_bytes: usize) -> Option<String> {
    // On macOS `textutil` gives clean RTF conversion; fall back to pure-Rust stripping elsewhere.
    #[cfg(target_os = "macos")]
    {
        if let Some(out) = run_capped_command(
            "textutil",
            &["-convert", "txt", "-stdout"],
            path,
            &[],
            max_bytes,
        ) {
            let text = String::from_utf8_lossy(&out).into_owned();
            if !text.trim().is_empty() {
                return Some(text);
            }
        }
    }
    let bytes = std::fs::read(path).ok()?;
    let raw = String::from_utf8_lossy(&bytes[..bytes.len().min(max_bytes * 2)]);
    Some(strip_rtf_controls(&raw))
}

fn strip_rtf_controls(raw: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '{' | '}' => i += 1,
            '\\' => {
                i += 1;
                if i >= chars.len() {
                    break;
                }
                if chars[i] == '\\' || chars[i] == '{' || chars[i] == '}' {
                    out.push(chars[i]);
                    i += 1;
                    continue;
                }
                let start = i;
                while i < chars.len() && chars[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let word: String = chars[start..i].iter().collect();
                if i < chars.len() && (chars[i] == '-' || chars[i].is_ascii_digit()) {
                    i += 1;
                    while i < chars.len() && chars[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                if i < chars.len() && chars[i] == ' ' {
                    i += 1;
                }
                if word == "par" || word == "line" {
                    out.push('\n');
                } else if word == "tab" {
                    out.push('\t');
                }
            }
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

fn extract_xml_attr(tag: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=\"");
    let start = tag.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let mut dir = std::env::temp_dir();
            dir.push(format!(
                "nabla_file_input_{}_{}_{tag}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            TempDir(dir)
        }

        fn write(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, bytes).expect("write fixture");
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_text_code_and_csv_files_inline() {
        let dir = TempDir::new("text");
        let path = dir.write("sales.csv", b"month,total\nJan,100\nFeb,250\n");

        let attachment = read_file_attachment(&path).expect("read csv");
        assert_eq!(attachment.kind, FileAttachmentKind::Text);
        assert_eq!(attachment.name, "sales.csv");
        assert_eq!(attachment.mime_type, "text/csv");
        assert_eq!(attachment.truncated, false);
        assert_eq!(
            attachment.content.as_deref(),
            Some("month,total\nJan,100\nFeb,250\n")
        );
    }

    #[test]
    fn truncates_large_text_files_without_rejecting_them() {
        let dir = TempDir::new("large_text");
        let body = vec![b'x'; MAX_INLINE_TEXT_BYTES + 128];
        let path = dir.write("huge.log", &body);

        let attachment = read_file_attachment(&path).expect("read large log");
        assert_eq!(attachment.kind, FileAttachmentKind::Text);
        assert!(attachment.truncated);
        assert_eq!(attachment.byte_length, (MAX_INLINE_TEXT_BYTES + 128) as u64);
        assert_eq!(
            attachment.content.as_ref().map(|c| c.len()),
            Some(MAX_INLINE_TEXT_BYTES)
        );
    }

    #[test]
    fn routes_supported_images_to_image_attachment() {
        let dir = TempDir::new("img");
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x01];
        let path = dir.write("chart.png", &png);

        let attachment = read_file_attachment(&path).expect("read png");
        assert_eq!(attachment.kind, FileAttachmentKind::Image);
        assert_eq!(attachment.mime_type, "image/png");
        assert!(attachment.image.is_some());
    }

    #[test]
    fn accepts_arbitrary_binary_files_by_path_and_metadata() {
        let dir = TempDir::new("bin");
        let path = dir.write("module.wasm", b"\0asm\x01\x00\x00\x00");

        let attachment = read_file_attachment(&path).expect("read wasm");
        assert_eq!(attachment.kind, FileAttachmentKind::Binary);
        assert_eq!(attachment.mime_type, "application/wasm");
        assert_eq!(attachment.byte_length, 8);
        assert_eq!(attachment.content, None);
    }

    #[test]
    fn extracts_stored_docx_and_lists_zip_entries() {
        let dir = TempDir::new("docx");
        let docx_bytes = crate::docx_export::markdown_to_docx_bytes(
            "# Quarterly Plan\n\nShip universal attachments.\n\n| Area | Status |\n| --- | --- |\n| Input | Ready |\n",
        );
        let path = dir.write("plan.docx", &docx_bytes);

        let entries = list_zip_entries(&path, 50).expect("zip entries");
        assert!(entries.iter().any(|e| e.name == "word/document.xml"));

        let attachment = read_file_attachment(&path).expect("read docx");
        assert_eq!(attachment.kind, FileAttachmentKind::Text);
        let text = attachment.content.expect("extracted docx text");
        assert!(text.contains("# Quarterly Plan"), "{text}");
        assert!(text.contains("Ship universal attachments."), "{text}");
        assert!(text.contains("| Area | Status |"), "{text}");
    }

    #[test]
    fn rejects_directories_and_missing_paths() {
        let dir = TempDir::new("err");
        assert!(matches!(
            read_file_attachment(&dir.0),
            Err(FileInputError::NotAFile(_))
        ));
        assert!(matches!(
            read_file_attachment(&dir.0.join("missing.dat")),
            Err(FileInputError::NotAFile(_))
        ));
    }
}
