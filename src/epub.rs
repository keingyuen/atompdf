//! Ultra-lightweight native EPUB 2 & EPUB 3 parser, paginator, WIC image decoder,
//! and full-text search engine for AtomPDF.
//!
//! Designed for 4 GB RAM / 60 Hz Windows PCs:
//! - Zero WebView2 / Chromium / heavy HTML engine overhead
//! - Pure-Rust ZIP + XML/XHTML parser with full UTF-8 / Vietnamese support
//! - Windows Imaging Component (WIC) for zero-bloat JPEG/PNG/GIF/WebP cover & illustration decoding
//! - Paginates chapters into virtual book pages rendered crisply with DirectWrite + Direct2D

use crate::pdfium_ffi::{NormRect, OutlineItem, SearchMatch};
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use zip::ZipArchive;

/// Virtual book page dimensions in DIPs (comfortable classic book proportion).
pub const EPUB_PAGE_W: f32 = 620.0;
pub const EPUB_PAGE_H: f32 = 860.0;
pub const EPUB_MARGIN_X: f32 = 58.0;
pub const EPUB_MARGIN_TOP: f32 = 54.0;
pub const EPUB_MARGIN_BOTTOM: f32 = 52.0;
pub const EPUB_CONTENT_W: f32 = EPUB_PAGE_W - EPUB_MARGIN_X * 2.0;

/// Maximum pixel dimension for decoded inline EPUB images (keeps RAM lean on 4 GB machines).
const MAX_INLINE_IMAGE_SIDE: u32 = 1024;
/// Maximum number of decoded inline images cached per EPUB book.
const MAX_CACHED_BOOK_IMAGES: usize = 64;

pub fn is_epub_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("epub"))
        .unwrap_or(false)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Heading1,
    Heading2,
    Heading3,
    Body,
    Quote,
    ListItem,
}

impl BlockKind {
    pub fn font_size(self) -> f32 {
        match self {
            BlockKind::Heading1 => 21.0,
            BlockKind::Heading2 => 17.5,
            BlockKind::Heading3 => 15.0,
            BlockKind::Body => 13.5,
            BlockKind::Quote => 12.8,
            BlockKind::ListItem => 13.5,
        }
    }

    pub fn line_height(self) -> f32 {
        match self {
            BlockKind::Heading1 => 28.0,
            BlockKind::Heading2 => 24.0,
            BlockKind::Heading3 => 21.0,
            BlockKind::Body => 21.5,
            BlockKind::Quote => 20.5,
            BlockKind::ListItem => 21.5,
        }
    }

    pub fn space_before(self) -> f32 {
        match self {
            BlockKind::Heading1 => 10.0,
            BlockKind::Heading2 => 12.0,
            BlockKind::Heading3 => 9.0,
            BlockKind::Body => 0.0,
            BlockKind::Quote => 6.0,
            BlockKind::ListItem => 2.0,
        }
    }

    pub fn space_after(self) -> f32 {
        match self {
            BlockKind::Heading1 => 14.0,
            BlockKind::Heading2 => 10.0,
            BlockKind::Heading3 => 8.0,
            BlockKind::Body => 9.5,
            BlockKind::Quote => 10.0,
            BlockKind::ListItem => 6.0,
        }
    }

    pub fn left_indent(self) -> f32 {
        match self {
            BlockKind::Quote => 22.0,
            BlockKind::ListItem => 18.0,
            _ => 0.0,
        }
    }
}

/// Inline style span measured in UTF-16 code units (for DirectWrite `DWRITE_TEXT_RANGE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSpan {
    pub start_u16: u32,
    pub len_u16: u32,
    pub bold: bool,
    pub italic: bool,
}

#[derive(Debug, Clone)]
pub enum EpubBlockContent {
    Text {
        text: String,
        kind: BlockKind,
        spans: Vec<TextSpan>,
        align_center: bool,
    },
    Image {
        key: String,
        width_dips: f32,
        height_dips: f32,
    },
    Rule,
}

#[derive(Debug, Clone)]
pub struct EpubPageBlock {
    pub y_dips: f32,
    pub height_dips: f32,
    pub content: EpubBlockContent,
}

#[derive(Debug, Clone)]
pub struct EpubPage {
    pub chapter_title: String,
    pub page_number: usize,
    pub blocks: Vec<EpubPageBlock>,
}

/// Decoded premultiplied BGRA8888 bitmap data for an EPUB cover or illustration.
#[derive(Debug, Clone)]
pub struct EpubImageData {
    pub width: u32,
    pub height: u32,
    pub pbgra: Vec<u8>,
}

#[derive(Debug)]
pub struct EpubBook {
    pub title: String,
    #[allow(dead_code)]
    pub author: String,
    pub pages: Vec<EpubPage>,
    pub images: HashMap<String, Arc<EpubImageData>>,
    pub outline: Vec<OutlineItem>,
}

impl EpubBook {
    /// Case-insensitive Unicode full-text search across all paginated EPUB pages.
    pub fn search(&self, query: &str) -> Vec<SearchMatch> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut results = Vec::new();
        for (p_idx, page) in self.pages.iter().enumerate() {
            for block in &page.blocks {
                let EpubBlockContent::Text { text, kind, .. } = &block.content else {
                    continue;
                };
                let hay = text.to_lowercase();
                if hay.is_empty() || !hay.contains(&needle) {
                    continue;
                }
                let x_left = (EPUB_MARGIN_X + kind.left_indent()) / EPUB_PAGE_W;
                let x_right = (EPUB_PAGE_W - EPUB_MARGIN_X) / EPUB_PAGE_W;
                let mut search_from = 0usize;
                while let Some(rel) = hay[search_from..].find(&needle) {
                    let abs_pos = search_from + rel;
                    let frac_in_block = (abs_pos as f32 / hay.len().max(1) as f32).clamp(0.0, 0.92);
                    let est_y = (block.y_dips + block.height_dips * frac_in_block)
                        .clamp(EPUB_MARGIN_TOP, EPUB_PAGE_H - EPUB_MARGIN_BOTTOM);
                    let line_h = kind.line_height();
                    let top = (est_y / EPUB_PAGE_H).clamp(0.0, 0.98);
                    let bottom = ((est_y + line_h) / EPUB_PAGE_H).clamp(top + 0.01, 1.0);
                    results.push(SearchMatch {
                        page_index: p_idx,
                        rects: vec![NormRect {
                            left: x_left,
                            top,
                            right: x_right,
                            bottom,
                        }],
                        y_frac: top,
                    });
                    if results.len() >= 2000 {
                        return results;
                    }
                    search_from = abs_pos + needle.len().max(1);
                }
            }
        }
        results
    }
}

/// Open and parse an `.epub` file from disk into a paginated `EpubBook`.
pub fn load_epub(path: &Path) -> Result<EpubBook, String> {
    let file = File::open(path).map_err(|e| format!("Failed to open EPUB: {e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("Invalid EPUB ZIP archive: {e}"))?;
    load_epub_from_archive(&mut archive, path)
}

/// Extract the EPUB cover image (if present) resized to a compact BGRA thumbnail
/// for the Recently Opened Home grid.
pub fn extract_epub_thumbnail(path: &Path) -> Option<(u32, u32, Vec<u8>)> {
    let file = File::open(path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let opf_path = find_opf_path(&mut archive)?;
    let opf_xml = read_zip_text(&mut archive, &opf_path)?;
    let opf_dir = parent_dir(&opf_path);
    let opf = parse_opf(&opf_xml, &opf_dir);

    let cover_href = opf.cover_image_href?;
    let bytes = read_zip_bytes(&mut archive, &cover_href)?;
    let img = decode_image_wic(&bytes, 280, 260)?;
    Some((img.width, img.height, img.pbgra))
}

fn load_epub_from_archive<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    path: &Path,
) -> Result<EpubBook, String> {
    let opf_path = find_opf_path(archive)
        .ok_or_else(|| "EPUB is missing META-INF/container.xml or OPF package".to_string())?;
    let opf_xml = read_zip_text(archive, &opf_path)
        .ok_or_else(|| format!("Failed to read OPF package: {opf_path}"))?;
    let opf_dir = parent_dir(&opf_path);
    let opf = parse_opf(&opf_xml, &opf_dir);

    let fallback_title = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Untitled EPUB".to_string());
    let title = if opf.title.trim().is_empty() {
        fallback_title
    } else {
        opf.title.trim().to_string()
    };

    let mut images: HashMap<String, Arc<EpubImageData>> = HashMap::new();
    let mut pages: Vec<EpubPage> = Vec::new();
    let mut href_to_page: HashMap<String, usize> = HashMap::new();
    let mut auto_outline: Vec<OutlineItem> = Vec::new();

    // If cover image exists, prepend a dedicated cover page (only if first spine item isn't already cover-only).
    let mut added_cover_page = false;
    if let Some(ref cover_href) = opf.cover_image_href {
        if let Some(bytes) = read_zip_bytes(archive, cover_href) {
            if let Some(decoded) = decode_image_wic(&bytes, MAX_INLINE_IMAGE_SIDE, MAX_INLINE_IMAGE_SIDE) {
                let img_arc = Arc::new(decoded);
                let (dw, dh) = fit_image_dips(
                    img_arc.width,
                    img_arc.height,
                    EPUB_CONTENT_W,
                    EPUB_PAGE_H - EPUB_MARGIN_TOP - EPUB_MARGIN_BOTTOM - 20.0,
                );
                let y = EPUB_MARGIN_TOP
                    + ((EPUB_PAGE_H - EPUB_MARGIN_TOP - EPUB_MARGIN_BOTTOM) - dh).max(0.0) * 0.5;
                images.insert(cover_href.clone(), img_arc);
                pages.push(EpubPage {
                    chapter_title: title.clone(),
                    page_number: 1,
                    blocks: vec![EpubPageBlock {
                        y_dips: y,
                        height_dips: dh,
                        content: EpubBlockContent::Image {
                            key: cover_href.clone(),
                            width_dips: dw,
                            height_dips: dh,
                        },
                    }],
                });
                added_cover_page = true;
            }
        }
    }

    // Parse & paginate each spine XHTML document.
    for (spine_idx, spine_href) in opf.spine_hrefs.iter().enumerate() {
        let Some(xhtml) = read_zip_text(archive, spine_href) else {
            continue;
        };
        let chap_dir = parent_dir(spine_href);
        let raw_blocks = parse_xhtml_blocks(&xhtml, &chap_dir);
        if raw_blocks.is_empty() {
            continue;
        }
        // Skip duplicate cover-only spine page if we already added the exact same cover image.
        if added_cover_page && spine_idx == 0 && raw_blocks.len() == 1 {
            if let RawBlock::Image { ref href } = raw_blocks[0] {
                if opf.cover_image_href.as_deref() == Some(href.as_str()) {
                    href_to_page.insert(normalize_href_key(spine_href), 0);
                    continue;
                }
            }
        }

        // Decode referenced inline images lazily up to MAX_CACHED_BOOK_IMAGES.
        for blk in &raw_blocks {
            if let RawBlock::Image { href } = blk {
                if !images.contains_key(href) && images.len() < MAX_CACHED_BOOK_IMAGES {
                    if let Some(bytes) = read_zip_bytes(archive, href) {
                        if let Some(decoded) =
                            decode_image_wic(&bytes, MAX_INLINE_IMAGE_SIDE, MAX_INLINE_IMAGE_SIDE)
                        {
                            images.insert(href.clone(), Arc::new(decoded));
                        }
                    }
                }
            }
        }

        let start_page = pages.len();
        href_to_page.insert(normalize_href_key(spine_href), start_page);

        let chapter_title = raw_blocks
            .iter()
            .find_map(|b| match b {
                RawBlock::Text { text, kind, .. }
                    if matches!(
                        kind,
                        BlockKind::Heading1 | BlockKind::Heading2 | BlockKind::Heading3
                    ) && !text.trim().is_empty() =>
                {
                    Some(text.trim().to_string())
                }
                _ => None,
            })
            .unwrap_or_else(|| title.clone());

        if chapter_title != title || spine_idx == 0 {
            auto_outline.push(OutlineItem {
                title: chapter_title.clone(),
                page_index: start_page,
                y_frac: Some(0.0),
                depth: 0,
            });
        }

        paginate_chapter(&raw_blocks, &chapter_title, &images, &mut pages);
    }

    // Fallback empty book guard: always have at least 1 page so viewer never panics.
    if pages.is_empty() {
        pages.push(EpubPage {
            chapter_title: title.clone(),
            page_number: 1,
            blocks: vec![EpubPageBlock {
                y_dips: EPUB_MARGIN_TOP,
                height_dips: 28.0,
                content: EpubBlockContent::Text {
                    text: format!("{title}\n(No readable text found in this EPUB.)"),
                    kind: BlockKind::Body,
                    spans: Vec::new(),
                    align_center: false,
                },
            }],
        });
    }

    // Renumber pages sequentially (1-based).
    for (i, page) in pages.iter_mut().enumerate() {
        page.page_number = i + 1;
    }

    // Parse TOC (EPUB 3 nav.xhtml or EPUB 2 toc.ncx) and resolve to page_index.
    let mut outline = Vec::new();
    if let Some(ref nav_href) = opf.nav_href {
        if let Some(nav_xml) = read_zip_text(archive, nav_href) {
            let nav_dir = parent_dir(nav_href);
            outline = parse_nav_toc(&nav_xml, &nav_dir, &href_to_page);
        }
    }
    if outline.is_empty() {
        if let Some(ref ncx_href) = opf.ncx_href {
            if let Some(ncx_xml) = read_zip_text(archive, ncx_href) {
                let ncx_dir = parent_dir(ncx_href);
                outline = parse_ncx_toc(&ncx_xml, &ncx_dir, &href_to_page);
            }
        }
    }
    if outline.is_empty() {
        outline = auto_outline;
    }

    Ok(EpubBook {
        title,
        author: opf.author,
        pages,
        images,
        outline,
    })
}

// ============================================================================
// ZIP & Path Helpers
// ============================================================================

fn read_zip_bytes<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    entry_path: &str,
) -> Option<Vec<u8>> {
    let cleaned = entry_path.trim_start_matches('/');
    if let Ok(mut f) = archive.by_name(cleaned) {
        let mut buf = Vec::with_capacity(f.size().min(16 * 1024 * 1024) as usize);
        if f.read_to_end(&mut buf).is_ok() {
            return Some(buf);
        }
    }
    // Fallback: case-insensitive match for quirky Windows-created EPUBs.
    let target_lower = cleaned.to_lowercase();
    let count = archive.len();
    for i in 0..count {
        if let Ok(mut f) = archive.by_index(i) {
            if f.name().trim_start_matches('/').to_lowercase() == target_lower {
                let mut buf = Vec::with_capacity(f.size().min(16 * 1024 * 1024) as usize);
                if f.read_to_end(&mut buf).is_ok() {
                    return Some(buf);
                }
            }
        }
    }
    None
}

fn read_zip_text<R: Read + std::io::Seek>(
    archive: &mut ZipArchive<R>,
    entry_path: &str,
) -> Option<String> {
    let bytes = read_zip_bytes(archive, entry_path)?;
    // Strip UTF-8 BOM if present.
    let slice = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        &bytes[3..]
    } else {
        &bytes[..]
    };
    Some(String::from_utf8_lossy(slice).into_owned())
}

fn parent_dir(path: &str) -> String {
    match path.rfind('/') {
        Some(idx) => path[..idx].to_string(),
        None => String::new(),
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn resolve_epub_path(base_dir: &str, href: &str) -> String {
    let without_frag = href.split('#').next().unwrap_or(href).trim();
    let decoded = percent_decode(without_frag).replace('\\', "/");
    let combined = if decoded.starts_with('/') || base_dir.is_empty() {
        decoded.trim_start_matches('/').to_string()
    } else {
        format!("{base_dir}/{decoded}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in combined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn normalize_href_key(href: &str) -> String {
    href.trim_start_matches('/').to_lowercase()
}

// ============================================================================
// Container.xml & OPF Parser
// ============================================================================

fn find_opf_path<R: Read + std::io::Seek>(archive: &mut ZipArchive<R>) -> Option<String> {
    if let Some(xml) = read_zip_text(archive, "META-INF/container.xml") {
        for tag in iter_xml_tags(&xml) {
            if tag.name.eq_ignore_ascii_case("rootfile") {
                if let Some(fp) = get_attr(&tag.attrs, "full-path") {
                    return Some(resolve_epub_path("", &fp));
                }
            }
        }
    }
    // Fallback: scan archive for any `.opf` file.
    for i in 0..archive.len() {
        if let Ok(f) = archive.by_index(i) {
            if f.name().to_lowercase().ends_with(".opf") {
                return Some(f.name().to_string());
            }
        }
    }
    None
}

struct OpfData {
    title: String,
    author: String,
    spine_hrefs: Vec<String>,
    cover_image_href: Option<String>,
    ncx_href: Option<String>,
    nav_href: Option<String>,
}

fn parse_opf(xml: &str, opf_dir: &str) -> OpfData {
    let mut title = String::new();
    let mut author = String::new();
    let mut manifest: HashMap<String, (String, String, String)> = HashMap::new(); // id -> (href, media_type, props)
    let mut spine_ids: Vec<String> = Vec::new();
    let mut cover_meta_id: Option<String> = None;
    let mut spine_toc_id: Option<String> = None;

    let mut in_title = false;
    let mut in_creator = false;

    for tok in tokenize_xml(xml) {
        match tok {
            XmlToken::Open {
                name,
                attrs,
                self_closing,
            } => {
                let local = local_name(&name).to_ascii_lowercase();
                match local.as_str() {
                    "title" if !self_closing && title.is_empty() => in_title = true,
                    "creator" if !self_closing && author.is_empty() => in_creator = true,
                    "meta" => {
                        if let (Some(n), Some(c)) = (get_attr(&attrs, "name"), get_attr(&attrs, "content")) {
                            if n.eq_ignore_ascii_case("cover") && !c.is_empty() {
                                cover_meta_id = Some(c);
                            }
                        }
                    }
                    "item" => {
                        if let (Some(id), Some(href)) = (get_attr(&attrs, "id"), get_attr(&attrs, "href")) {
                            let mt = get_attr(&attrs, "media-type").unwrap_or_default();
                            let props = get_attr(&attrs, "properties").unwrap_or_default();
                            let resolved = resolve_epub_path(opf_dir, &href);
                            manifest.insert(id, (resolved, mt, props));
                        }
                    }
                    "spine" => {
                        if let Some(toc) = get_attr(&attrs, "toc") {
                            spine_toc_id = Some(toc);
                        }
                    }
                    "itemref" => {
                        if let Some(idref) = get_attr(&attrs, "idref") {
                            let linear = get_attr(&attrs, "linear").unwrap_or_default();
                            if !linear.eq_ignore_ascii_case("no") {
                                spine_ids.push(idref);
                            }
                        }
                    }
                    _ => {}
                }
            }
            XmlToken::Close { name } => {
                let local = local_name(&name).to_ascii_lowercase();
                if local == "title" {
                    in_title = false;
                } else if local == "creator" {
                    in_creator = false;
                }
            }
            XmlToken::Text(t) => {
                if in_title {
                    title.push_str(&decode_entities(&t));
                } else if in_creator {
                    author.push_str(&decode_entities(&t));
                }
            }
        }
    }

    let mut spine_hrefs = Vec::with_capacity(spine_ids.len());
    for id in &spine_ids {
        if let Some((href, _, _)) = manifest.get(id) {
            spine_hrefs.push(href.clone());
        }
    }

    // Locate cover image: EPUB 3 `properties="cover-image"`, then EPUB 2 `<meta name="cover">`,
    // then heuristic manifest item with "cover" in id/href and image/* media-type.
    let mut cover_image_href = manifest.values().find_map(|(href, mt, props)| {
        if props.split_whitespace().any(|p| p.eq_ignore_ascii_case("cover-image"))
            && mt.to_ascii_lowercase().starts_with("image/")
        {
            Some(href.clone())
        } else {
            None
        }
    });
    if cover_image_href.is_none() {
        if let Some(ref cid) = cover_meta_id {
            if let Some((href, mt, _)) = manifest.get(cid) {
                if mt.to_ascii_lowercase().starts_with("image/") {
                    cover_image_href = Some(href.clone());
                }
            }
        }
    }
    if cover_image_href.is_none() {
        cover_image_href = manifest.iter().find_map(|(id, (href, mt, _))| {
            let mt_l = mt.to_ascii_lowercase();
            if mt_l.starts_with("image/")
                && !mt_l.contains("svg")
                && (id.to_ascii_lowercase().contains("cover")
                    || href.to_ascii_lowercase().contains("cover"))
            {
                Some(href.clone())
            } else {
                None
            }
        });
    }

    let nav_href = manifest.values().find_map(|(href, _, props)| {
        if props.split_whitespace().any(|p| p.eq_ignore_ascii_case("nav")) {
            Some(href.clone())
        } else {
            None
        }
    });

    let mut ncx_href = spine_toc_id
        .as_ref()
        .and_then(|id| manifest.get(id))
        .map(|(href, _, _)| href.clone());
    if ncx_href.is_none() {
        ncx_href = manifest.values().find_map(|(href, mt, _)| {
            if mt.eq_ignore_ascii_case("application/x-dtbncx+xml")
                || href.to_ascii_lowercase().ends_with(".ncx")
            {
                Some(href.clone())
            } else {
                None
            }
        });
    }

    OpfData {
        title: title.trim().to_string(),
        author: author.trim().to_string(),
        spine_hrefs,
        cover_image_href,
        ncx_href,
        nav_href,
    }
}

// ============================================================================
// TOC Parsers (EPUB 3 nav.xhtml & EPUB 2 toc.ncx)
// ============================================================================

fn parse_ncx_toc(
    xml: &str,
    ncx_dir: &str,
    href_to_page: &HashMap<String, usize>,
) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut depth: i32 = -1;
    let mut in_nav_label = false;
    let mut in_text = false;
    let mut cur_label = String::new();
    let mut cur_src: Option<String> = None;

    for tok in tokenize_xml(xml) {
        match tok {
            XmlToken::Open {
                name,
                attrs,
                self_closing,
            } => {
                let local = local_name(&name).to_ascii_lowercase();
                match local.as_str() {
                    "navpoint" => {
                        if !cur_label.trim().is_empty() {
                            if let Some(src) = cur_src.take() {
                                let resolved = resolve_epub_path(ncx_dir, &src);
                                if let Some(&page_idx) = href_to_page.get(&normalize_href_key(&resolved)) {
                                    items.push(OutlineItem {
                                        title: collapse_ws(&cur_label),
                                        page_index: page_idx,
                                        y_frac: Some(0.0),
                                        depth: depth.max(0).min(255) as u8,
                                    });
                                }
                            }
                            cur_label.clear();
                        }
                        if !self_closing {
                            depth += 1;
                        }
                    }
                    "navlabel" if !self_closing => {
                        in_nav_label = true;
                        cur_label.clear();
                    }
                    "text" if in_nav_label && !self_closing => in_text = true,
                    "content" => {
                        if let Some(src) = get_attr(&attrs, "src") {
                            cur_src = Some(src);
                        }
                    }
                    _ => {}
                }
            }
            XmlToken::Close { name } => {
                let local = local_name(&name).to_ascii_lowercase();
                match local.as_str() {
                    "text" => in_text = false,
                    "navlabel" => in_nav_label = false,
                    "navpoint" => {
                        if !cur_label.trim().is_empty() {
                            if let Some(src) = cur_src.take() {
                                let resolved = resolve_epub_path(ncx_dir, &src);
                                if let Some(&page_idx) = href_to_page.get(&normalize_href_key(&resolved)) {
                                    items.push(OutlineItem {
                                        title: collapse_ws(&cur_label),
                                        page_index: page_idx,
                                        y_frac: Some(0.0),
                                        depth: depth.max(0).min(255) as u8,
                                    });
                                }
                            }
                            cur_label.clear();
                        }
                        depth = (depth - 1).max(-1);
                    }
                    _ => {}
                }
            }
            XmlToken::Text(t) => {
                if in_text {
                    cur_label.push_str(&decode_entities(&t));
                }
            }
        }
    }
    items
}

fn parse_nav_toc(
    xml: &str,
    nav_dir: &str,
    href_to_page: &HashMap<String, usize>,
) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut in_toc_nav = false;
    let mut nav_depth = 0usize;
    let mut ol_depth = 0usize;
    let mut in_a = false;
    let mut cur_href: Option<String> = None;
    let mut cur_label = String::new();

    for tok in tokenize_xml(xml) {
        match tok {
            XmlToken::Open {
                name,
                attrs,
                self_closing,
            } => {
                let local = local_name(&name).to_ascii_lowercase();
                if local == "nav" && !self_closing {
                    let epub_type = get_attr(&attrs, "epub:type")
                        .or_else(|| get_attr(&attrs, "type"))
                        .unwrap_or_default();
                    if in_toc_nav || epub_type.split_whitespace().any(|w| w.eq_ignore_ascii_case("toc")) {
                        in_toc_nav = true;
                        nav_depth += 1;
                    }
                } else if in_toc_nav {
                    match local.as_str() {
                        "ol" | "ul" if !self_closing => ol_depth += 1,
                        "a" if !self_closing => {
                            in_a = true;
                            cur_href = get_attr(&attrs, "href");
                            cur_label.clear();
                        }
                        _ => {}
                    }
                }
            }
            XmlToken::Close { name } => {
                let local = local_name(&name).to_ascii_lowercase();
                if in_toc_nav {
                    match local.as_str() {
                        "nav" => {
                            nav_depth = nav_depth.saturating_sub(1);
                            if nav_depth == 0 {
                                in_toc_nav = false;
                            }
                        }
                        "ol" | "ul" => ol_depth = ol_depth.saturating_sub(1),
                        "a" => {
                            in_a = false;
                            if let Some(href) = cur_href.take() {
                                let label = collapse_ws(&cur_label);
                                if !label.is_empty() {
                                    let resolved = resolve_epub_path(nav_dir, &href);
                                    if let Some(&page_idx) =
                                        href_to_page.get(&normalize_href_key(&resolved))
                                    {
                                        items.push(OutlineItem {
                                            title: label,
                                            page_index: page_idx,
                                            y_frac: Some(0.0),
                                            depth: ol_depth.saturating_sub(1).min(255) as u8,
                                        });
                                    }
                                }
                            }
                            cur_label.clear();
                        }
                        _ => {}
                    }
                }
            }
            XmlToken::Text(t) => {
                if in_a {
                    cur_label.push_str(&decode_entities(&t));
                }
            }
        }
    }
    items
}

// ============================================================================
// XHTML Chapter Parser -> Styled RawBlocks
// ============================================================================

enum RawBlock {
    Text {
        text: String,
        kind: BlockKind,
        spans: Vec<TextSpan>,
        align_center: bool,
    },
    Image {
        href: String,
    },
    Rule,
}

fn parse_xhtml_blocks(xhtml: &str, chap_dir: &str) -> Vec<RawBlock> {
    let mut blocks = Vec::new();
    let mut skip_depth = 0usize;
    let mut bold_depth = 0usize;
    let mut italic_depth = 0usize;
    let mut quote_depth = 0usize;
    let mut list_depth = 0usize;

    let mut cur_kind = BlockKind::Body;
    let mut cur_center = false;
    let mut cur_text = String::new();
    let mut cur_spans: Vec<TextSpan> = Vec::new();
    let mut cur_u16_len: u32 = 0;

    let flush_block = |blocks: &mut Vec<RawBlock>,
                       cur_text: &mut String,
                       cur_spans: &mut Vec<TextSpan>,
                       cur_u16_len: &mut u32,
                       cur_kind: BlockKind,
                       cur_center: bool| {
        let trimmed = cur_text.trim();
        if !trimmed.is_empty() {
            // Adjust spans if leading whitespace was trimmed.
            let leading_bytes = cur_text.len() - cur_text.trim_start().len();
            let leading_u16 = cur_text[..leading_bytes].encode_utf16().count() as u32;
            let trimmed_u16 = trimmed.encode_utf16().count() as u32;
            let mut adj_spans = Vec::new();
            for sp in cur_spans.iter() {
                let s = sp.start_u16.saturating_sub(leading_u16);
                let e = (sp.start_u16 + sp.len_u16)
                    .saturating_sub(leading_u16)
                    .min(trimmed_u16);
                if e > s {
                    adj_spans.push(TextSpan {
                        start_u16: s,
                        len_u16: e - s,
                        bold: sp.bold,
                        italic: sp.italic,
                    });
                }
            }
            blocks.push(RawBlock::Text {
                text: trimmed.to_string(),
                kind: cur_kind,
                spans: adj_spans,
                align_center: cur_center,
            });
        }
        cur_text.clear();
        cur_spans.clear();
        *cur_u16_len = 0;
    };

    for tok in tokenize_xml(xhtml) {
        match tok {
            XmlToken::Open {
                name,
                attrs,
                self_closing,
            } => {
                let local = local_name(&name).to_ascii_lowercase();
                if skip_depth > 0 {
                    if !self_closing {
                        skip_depth += 1;
                    }
                    continue;
                }
                if matches!(local.as_str(), "head" | "style" | "script" | "title" | "noscript") {
                    if !self_closing {
                        skip_depth = 1;
                    }
                    continue;
                }

                match local.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                        flush_block(
                            &mut blocks,
                            &mut cur_text,
                            &mut cur_spans,
                            &mut cur_u16_len,
                            cur_kind,
                            cur_center,
                        );
                        cur_kind = match local.as_str() {
                            "h1" => BlockKind::Heading1,
                            "h2" => BlockKind::Heading2,
                            _ => BlockKind::Heading3,
                        };
                        cur_center = is_centered_attr(&attrs) || local == "h1";
                    }
                    "p" | "div" | "section" | "article" | "header" | "footer" | "figure"
                    | "figcaption" | "tr" | "pre" => {
                        flush_block(
                            &mut blocks,
                            &mut cur_text,
                            &mut cur_spans,
                            &mut cur_u16_len,
                            cur_kind,
                            cur_center,
                        );
                        cur_kind = if quote_depth > 0 {
                            BlockKind::Quote
                        } else if list_depth > 0 {
                            BlockKind::ListItem
                        } else {
                            BlockKind::Body
                        };
                        cur_center = is_centered_attr(&attrs);
                    }
                    "blockquote" => {
                        flush_block(
                            &mut blocks,
                            &mut cur_text,
                            &mut cur_spans,
                            &mut cur_u16_len,
                            cur_kind,
                            cur_center,
                        );
                        if !self_closing {
                            quote_depth += 1;
                        }
                        cur_kind = BlockKind::Quote;
                        cur_center = false;
                    }
                    "li" => {
                        flush_block(
                            &mut blocks,
                            &mut cur_text,
                            &mut cur_spans,
                            &mut cur_u16_len,
                            cur_kind,
                            cur_center,
                        );
                        if !self_closing {
                            list_depth += 1;
                        }
                        cur_kind = BlockKind::ListItem;
                        cur_center = false;
                        cur_text.push_str("• ");
                        cur_u16_len = cur_text.encode_utf16().count() as u32;
                    }
                    "b" | "strong" => {
                        if !self_closing {
                            bold_depth += 1;
                        }
                    }
                    "i" | "em" | "cite" => {
                        if !self_closing {
                            italic_depth += 1;
                        }
                    }
                    "br" => {
                        if !cur_text.is_empty() && !cur_text.ends_with('\n') {
                            cur_text.push('\n');
                            cur_u16_len += 1;
                        }
                    }
                    "hr" => {
                        flush_block(
                            &mut blocks,
                            &mut cur_text,
                            &mut cur_spans,
                            &mut cur_u16_len,
                            cur_kind,
                            cur_center,
                        );
                        blocks.push(RawBlock::Rule);
                    }
                    "img" | "image" => {
                        let src = get_attr(&attrs, "src")
                            .or_else(|| get_attr(&attrs, "xlink:href"))
                            .or_else(|| get_attr(&attrs, "href"));
                        if let Some(src) = src {
                            let resolved = resolve_epub_path(chap_dir, &src);
                            if !resolved.is_empty() {
                                flush_block(
                                    &mut blocks,
                                    &mut cur_text,
                                    &mut cur_spans,
                                    &mut cur_u16_len,
                                    cur_kind,
                                    cur_center,
                                );
                                blocks.push(RawBlock::Image { href: resolved });
                            }
                        }
                    }
                    _ => {}
                }
            }
            XmlToken::Close { name } => {
                let local = local_name(&name).to_ascii_lowercase();
                if skip_depth > 0 {
                    skip_depth = skip_depth.saturating_sub(1);
                    continue;
                }
                match local.as_str() {
                    "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div" | "section"
                    | "article" | "header" | "footer" | "figure" | "figcaption" | "tr" | "pre" => {
                        flush_block(
                            &mut blocks,
                            &mut cur_text,
                            &mut cur_spans,
                            &mut cur_u16_len,
                            cur_kind,
                            cur_center,
                        );
                        cur_kind = if quote_depth > 0 {
                            BlockKind::Quote
                        } else {
                            BlockKind::Body
                        };
                        cur_center = false;
                    }
                    "blockquote" => {
                        flush_block(
                            &mut blocks,
                            &mut cur_text,
                            &mut cur_spans,
                            &mut cur_u16_len,
                            cur_kind,
                            cur_center,
                        );
                        quote_depth = quote_depth.saturating_sub(1);
                        cur_kind = BlockKind::Body;
                    }
                    "li" => {
                        flush_block(
                            &mut blocks,
                            &mut cur_text,
                            &mut cur_spans,
                            &mut cur_u16_len,
                            cur_kind,
                            cur_center,
                        );
                        list_depth = list_depth.saturating_sub(1);
                        cur_kind = BlockKind::Body;
                    }
                    "b" | "strong" => bold_depth = bold_depth.saturating_sub(1),
                    "i" | "em" | "cite" => italic_depth = italic_depth.saturating_sub(1),
                    _ => {}
                }
            }
            XmlToken::Text(raw) => {
                if skip_depth > 0 {
                    continue;
                }
                let decoded = decode_entities(&raw);
                let normalized = normalize_inline_text(&decoded, cur_text.ends_with([' ', '\n']));
                if normalized.is_empty() {
                    continue;
                }
                let start_u16 = cur_u16_len;
                let added_u16 = normalized.encode_utf16().count() as u32;
                cur_text.push_str(&normalized);
                cur_u16_len += added_u16;

                let is_bold = bold_depth > 0;
                let is_italic = italic_depth > 0;
                if is_bold || is_italic {
                    if let Some(last) = cur_spans.last_mut() {
                        if last.start_u16 + last.len_u16 == start_u16
                            && last.bold == is_bold
                            && last.italic == is_italic
                        {
                            last.len_u16 += added_u16;
                            continue;
                        }
                    }
                    cur_spans.push(TextSpan {
                        start_u16,
                        len_u16: added_u16,
                        bold: is_bold,
                        italic: is_italic,
                    });
                }
            }
        }
    }

    flush_block(
        &mut blocks,
        &mut cur_text,
        &mut cur_spans,
        &mut cur_u16_len,
        cur_kind,
        cur_center,
    );
    blocks
}

fn is_centered_attr(attrs: &str) -> bool {
    if let Some(align) = get_attr(attrs, "align") {
        if align.eq_ignore_ascii_case("center") {
            return true;
        }
    }
    if let Some(style) = get_attr(attrs, "style") {
        let lower = style.to_ascii_lowercase();
        if lower.contains("text-align:center") || lower.contains("text-align: center") {
            return true;
        }
    }
    if let Some(class) = get_attr(attrs, "class") {
        let lower = class.to_ascii_lowercase();
        if lower.contains("center") || lower.contains("title") {
            return true;
        }
    }
    false
}

fn normalize_inline_text(s: &str, prev_ended_ws: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_ws = prev_ended_ws;
    for ch in s.chars() {
        if ch == '\u{00A0}' {
            out.push(' ');
            in_ws = false;
        } else if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ============================================================================
// Pagination Engine
// ============================================================================

fn fit_image_dips(px_w: u32, px_h: u32, max_w: f32, max_h: f32) -> (f32, f32) {
    let w = px_w.max(1) as f32;
    let h = px_h.max(1) as f32;
    let scale = (max_w / w).min(max_h / h).min(1.0);
    ((w * scale).max(32.0), (h * scale).max(32.0))
}

/// Conservative character-per-line width estimate for proportional serif/sans fonts
/// so DirectWrite never clips or overflows the bottom margin of a paginated page.
fn estimate_text_height(text: &str, kind: BlockKind, avail_w: f32) -> f32 {
    let avg_char_w = kind.font_size() * 0.50;
    let chars_per_line = (avail_w / avg_char_w).floor().max(12.0) as usize;
    let mut lines = 0usize;
    for para in text.split('\n') {
        if para.trim().is_empty() {
            lines += 1;
            continue;
        }
        let mut cur_line_chars = 0usize;
        let mut line_count = 1usize;
        for word in para.split_whitespace() {
            let wlen = word.chars().count();
            if cur_line_chars == 0 {
                line_count += wlen / chars_per_line;
                cur_line_chars = wlen % chars_per_line;
            } else if cur_line_chars + 1 + wlen <= chars_per_line {
                cur_line_chars += 1 + wlen;
            } else {
                line_count += 1 + wlen / chars_per_line;
                cur_line_chars = wlen % chars_per_line;
            }
        }
        lines += line_count;
    }
    // Add a slight 8% vertical safety buffer for wide Vietnamese glyphs & DirectWrite kerning.
    (lines.max(1) as f32 * kind.line_height() * 1.06).ceil()
}

fn split_text_for_height(
    text: &str,
    spans: &[TextSpan],
    kind: BlockKind,
    avail_w: f32,
    avail_h: f32,
) -> (String, Vec<TextSpan>, String, Vec<TextSpan>) {
    let max_lines = (avail_h / (kind.line_height() * 1.06)).floor().max(1.0) as usize;
    let avg_char_w = kind.font_size() * 0.50;
    let chars_per_line = (avail_w / avg_char_w).floor().max(12.0) as usize;
    let approx_chars = max_lines * chars_per_line;

    // Find a clean word boundary near `approx_chars`.
    let mut split_byte = text.len();
    let mut last_space_byte = 0usize;
    let mut char_count = 0usize;
    for (b_idx, ch) in text.char_indices() {
        if ch.is_whitespace() {
            last_space_byte = b_idx;
        }
        char_count += 1;
        if char_count >= approx_chars {
            split_byte = if last_space_byte > 0 {
                last_space_byte
            } else {
                b_idx
            };
            break;
        }
    }
    if split_byte == 0 || split_byte >= text.len() {
        return (text.to_string(), spans.to_vec(), String::new(), Vec::new());
    }

    let head = text[..split_byte].trim_end().to_string();
    let tail_raw = &text[split_byte..];
    let tail_trim_start = tail_raw.len() - tail_raw.trim_start().len();
    let tail_start_byte = split_byte + tail_trim_start;
    let tail = text[tail_start_byte..].to_string();

    let head_u16_len = head.encode_utf16().count() as u32;
    let tail_u16_offset = text[..tail_start_byte].encode_utf16().count() as u32;

    let mut head_spans = Vec::new();
    let mut tail_spans = Vec::new();
    for sp in spans {
        let sp_start = sp.start_u16;
        let sp_end = sp.start_u16 + sp.len_u16;
        if sp_start < head_u16_len {
            let e = sp_end.min(head_u16_len);
            if e > sp_start {
                head_spans.push(TextSpan {
                    start_u16: sp_start,
                    len_u16: e - sp_start,
                    bold: sp.bold,
                    italic: sp.italic,
                });
            }
        }
        if sp_end > tail_u16_offset {
            let s = sp_start.saturating_sub(tail_u16_offset);
            let e = sp_end.saturating_sub(tail_u16_offset);
            if e > s {
                tail_spans.push(TextSpan {
                    start_u16: s,
                    len_u16: e - s,
                    bold: sp.bold,
                    italic: sp.italic,
                });
            }
        }
    }

    (head, head_spans, tail, tail_spans)
}

fn paginate_chapter(
    raw_blocks: &[RawBlock],
    chapter_title: &str,
    images: &HashMap<String, Arc<EpubImageData>>,
    pages: &mut Vec<EpubPage>,
) {
    let max_y = EPUB_PAGE_H - EPUB_MARGIN_BOTTOM;
    let mut cur_blocks: Vec<EpubPageBlock> = Vec::new();
    let mut y = EPUB_MARGIN_TOP;

    let flush_page = |pages: &mut Vec<EpubPage>,
                      cur_blocks: &mut Vec<EpubPageBlock>,
                      y: &mut f32,
                      chapter_title: &str| {
        if !cur_blocks.is_empty() {
            pages.push(EpubPage {
                chapter_title: chapter_title.to_string(),
                page_number: 0,
                blocks: std::mem::take(cur_blocks),
            });
            *y = EPUB_MARGIN_TOP;
        }
    };

    for raw in raw_blocks {
        match raw {
            RawBlock::Rule => {
                if y + 18.0 > max_y {
                    flush_page(pages, &mut cur_blocks, &mut y, chapter_title);
                }
                cur_blocks.push(EpubPageBlock {
                    y_dips: y + 6.0,
                    height_dips: 12.0,
                    content: EpubBlockContent::Rule,
                });
                y += 18.0;
            }
            RawBlock::Image { href } => {
                let Some(img) = images.get(href) else {
                    continue;
                };
                let max_img_h = (max_y - EPUB_MARGIN_TOP - 24.0).min(460.0);
                let (dw, dh) = fit_image_dips(img.width, img.height, EPUB_CONTENT_W, max_img_h);
                if y + dh + 12.0 > max_y && !cur_blocks.is_empty() {
                    flush_page(pages, &mut cur_blocks, &mut y, chapter_title);
                }
                cur_blocks.push(EpubPageBlock {
                    y_dips: y + 4.0,
                    height_dips: dh,
                    content: EpubBlockContent::Image {
                        key: href.clone(),
                        width_dips: dw,
                        height_dips: dh,
                    },
                });
                y += dh + 14.0;
            }
            RawBlock::Text {
                text,
                kind,
                spans,
                align_center,
            } => {
                let avail_w = (EPUB_CONTENT_W - kind.left_indent()).max(120.0);
                let mut rem_text = text.clone();
                let mut rem_spans = spans.clone();
                let mut is_first_chunk = true;

                while !rem_text.is_empty() {
                    let before = if is_first_chunk && !cur_blocks.is_empty() {
                        kind.space_before()
                    } else {
                        0.0
                    };
                    let est_h = estimate_text_height(&rem_text, *kind, avail_w);
                    let avail_h = max_y - (y + before);

                    if est_h <= avail_h {
                        cur_blocks.push(EpubPageBlock {
                            y_dips: y + before,
                            height_dips: est_h,
                            content: EpubBlockContent::Text {
                                text: rem_text,
                                kind: *kind,
                                spans: rem_spans,
                                align_center: *align_center,
                            },
                        });
                        y += before + est_h + kind.space_after();
                        break;
                    }

                    // Headings stay together on the next page rather than splitting awkwardly.
                    let is_heading = matches!(
                        kind,
                        BlockKind::Heading1 | BlockKind::Heading2 | BlockKind::Heading3
                    );
                    if (is_heading || avail_h < kind.line_height() * 2.5) && !cur_blocks.is_empty() {
                        flush_page(pages, &mut cur_blocks, &mut y, chapter_title);
                        continue;
                    }

                    let (head, head_spans, tail, tail_spans) =
                        split_text_for_height(&rem_text, &rem_spans, *kind, avail_w, avail_h);
                    if head.is_empty() || tail.is_empty() {
                        // Couldn't split further: place on current page and move on.
                        cur_blocks.push(EpubPageBlock {
                            y_dips: y + before,
                            height_dips: est_h.min(avail_h.max(kind.line_height())),
                            content: EpubBlockContent::Text {
                                text: rem_text,
                                kind: *kind,
                                spans: rem_spans,
                                align_center: *align_center,
                            },
                        });
                        flush_page(pages, &mut cur_blocks, &mut y, chapter_title);
                        break;
                    }

                    let head_h = estimate_text_height(&head, *kind, avail_w);
                    cur_blocks.push(EpubPageBlock {
                        y_dips: y + before,
                        height_dips: head_h,
                        content: EpubBlockContent::Text {
                            text: head,
                            kind: *kind,
                            spans: head_spans,
                            align_center: *align_center,
                        },
                    });
                    flush_page(pages, &mut cur_blocks, &mut y, chapter_title);
                    rem_text = tail;
                    rem_spans = tail_spans;
                    is_first_chunk = false;
                }
            }
        }
    }

    flush_page(pages, &mut cur_blocks, &mut y, chapter_title);
}

// ============================================================================
// Lightweight XML / XHTML Tokenizer & Entity Decoder
// ============================================================================

enum XmlToken {
    Open {
        name: String,
        attrs: String,
        self_closing: bool,
    },
    Close {
        name: String,
    },
    Text(String),
}

struct XmlTagView {
    name: String,
    attrs: String,
}

fn iter_xml_tags(xml: &str) -> Vec<XmlTagView> {
    let mut out = Vec::new();
    for tok in tokenize_xml(xml) {
        if let XmlToken::Open { name, attrs, .. } = tok {
            out.push(XmlTagView { name, attrs });
        }
    }
    out
}

fn tokenize_xml(input: &str) -> Vec<XmlToken> {
    let mut tokens = Vec::new();
    let bytes = input.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;

    while i < len {
        if bytes[i] == b'<' {
            // Comment <!-- ... -->
            if input[i..].starts_with("<!--") {
                if let Some(end) = input[i + 4..].find("-->") {
                    i += 4 + end + 3;
                } else {
                    break;
                }
                continue;
            }
            // CDATA <![CDATA[ ... ]]>
            if input[i..].starts_with("<![CDATA[") {
                if let Some(end) = input[i + 9..].find("]]>") {
                    tokens.push(XmlToken::Text(input[i + 9..i + 9 + end].to_string()));
                    i += 9 + end + 3;
                } else {
                    break;
                }
                continue;
            }
            // Processing instruction <? ... ?> or <!DOCTYPE ...>
            if input[i..].starts_with("<?") || input[i..].starts_with("<!") {
                if let Some(end) = input[i + 2..].find('>') {
                    i += 2 + end + 1;
                } else {
                    break;
                }
                continue;
            }
            // Find matching '>' respecting quotes.
            let mut j = i + 1;
            let mut quote: u8 = 0;
            while j < len {
                let b = bytes[j];
                if quote != 0 {
                    if b == quote {
                        quote = 0;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = b;
                } else if b == b'>' {
                    break;
                }
                j += 1;
            }
            if j >= len {
                break;
            }
            let inner = input[i + 1..j].trim();
            i = j + 1;
            if inner.is_empty() {
                continue;
            }
            if let Some(rest) = inner.strip_prefix('/') {
                let name = rest.split_whitespace().next().unwrap_or("").to_string();
                if !name.is_empty() {
                    tokens.push(XmlToken::Close { name });
                }
            } else {
                let self_closing = inner.ends_with('/');
                let body = if self_closing {
                    inner[..inner.len() - 1].trim_end()
                } else {
                    inner
                };
                let mut split_at = body.len();
                for (idx, ch) in body.char_indices() {
                    if ch.is_whitespace() {
                        split_at = idx;
                        break;
                    }
                }
                let name = body[..split_at].to_string();
                let attrs = body[split_at..].trim().to_string();
                if !name.is_empty() {
                    tokens.push(XmlToken::Open {
                        name,
                        attrs,
                        self_closing,
                    });
                }
            }
        } else {
            let start = i;
            while i < len && bytes[i] != b'<' {
                i += 1;
            }
            if i > start {
                tokens.push(XmlToken::Text(input[start..i].to_string()));
            }
        }
    }
    tokens
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn get_attr(attrs: &str, key: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let name_start = i;
        while i < len && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let attr_name = &attrs[name_start..i];
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len || bytes[i] != b'=' {
            continue;
        }
        i += 1; // skip '='
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len {
            break;
        }
        let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let q = bytes[i];
            i += 1;
            let v_start = i;
            while i < len && bytes[i] != q {
                i += 1;
            }
            let slice = &attrs[v_start..i.min(len)];
            if i < len {
                i += 1;
            }
            slice
        } else {
            let v_start = i;
            while i < len && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            &attrs[v_start..i]
        };

        if attr_name.eq_ignore_ascii_case(key) {
            return Some(decode_entities(val));
        }
    }
    None
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            if semi <= 12 {
                let ent = &after[..semi];
                if let Some(ch) = resolve_entity(ent) {
                    out.push(ch);
                    rest = &after[semi + 1..];
                    continue;
                }
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn resolve_entity(ent: &str) -> Option<char> {
    if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
        return u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
    }
    if let Some(dec) = ent.strip_prefix('#') {
        return dec.parse::<u32>().ok().and_then(char::from_u32);
    }
    match ent {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        "mdash" => Some('—'),
        "ndash" => Some('–'),
        "hellip" => Some('…'),
        "ldquo" => Some('“'),
        "rdquo" => Some('”'),
        "lsquo" => Some('‘'),
        "rsquo" => Some('’'),
        "laquo" => Some('«'),
        "raquo" => Some('»'),
        "copy" => Some('©'),
        "reg" => Some('®'),
        "trade" => Some('™'),
        "bull" => Some('•'),
        "middot" => Some('·'),
        _ => None,
    }
}

// ============================================================================
// Windows Imaging Component (WIC) Zero-Bloat Image Decoder
// ============================================================================

/// Decode PNG / JPEG / GIF / BMP / WebP bytes into premultiplied BGRA8888 using
/// Windows built-in WIC (`CLSID_WICImagingFactory`), optionally scaling down to fit
/// `(max_w, max_h)` while preserving aspect ratio.
pub fn decode_image_wic(bytes: &[u8], max_w: u32, max_h: u32) -> Option<EpubImageData> {
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICBitmapSource,
        IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
        WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::core::Interface;

    if bytes.is_empty() {
        return None;
    }

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = factory.CreateStream().ok()?;
        stream.InitializeFromMemory(bytes).ok()?;
        let decoder = factory
            .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
            .ok()?;
        let frame = decoder.GetFrame(0).ok()?;

        let mut src_w = 0u32;
        let mut src_h = 0u32;
        frame.GetSize(&mut src_w, &mut src_h).ok()?;
        if src_w == 0 || src_h == 0 {
            return None;
        }

        let mut source: IWICBitmapSource = frame.cast().ok()?;
        let mut out_w = src_w;
        let mut out_h = src_h;

        if src_w > max_w || src_h > max_h {
            let scale = (max_w as f32 / src_w as f32).min(max_h as f32 / src_h as f32);
            out_w = ((src_w as f32 * scale).round() as u32).max(1);
            out_h = ((src_h as f32 * scale).round() as u32).max(1);
            let scaler = factory.CreateBitmapScaler().ok()?;
            scaler
                .Initialize(&source, out_w, out_h, WICBitmapInterpolationModeFant)
                .ok()?;
            source = scaler.cast().ok()?;
        }

        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &source,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;

        let stride = out_w.checked_mul(4)?;
        let buf_len = (stride as usize).checked_mul(out_h as usize)?;
        let mut pbgra = vec![0u8; buf_len];
        converter
            .CopyPixels(std::ptr::null(), stride, &mut pbgra)
            .ok()?;

        Some(EpubImageData {
            width: out_w,
            height: out_h,
            pbgra,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::write::SimpleFileOptions;

    fn build_sample_epub() -> Cursor<Vec<u8>> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            let opts = SimpleFileOptions::default();

            zw.start_file("mimetype", opts).unwrap();
            zw.write_all(b"application/epub+zip").unwrap();

            zw.start_file("META-INF/container.xml", opts).unwrap();
            zw.write_all(
                br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#,
            )
            .unwrap();

            zw.start_file("OEBPS/content.opf", opts).unwrap();
            zw.write_all(
                r#"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="2.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Truyện Ngắn Tiếng Việt</dc:title>
    <dc:creator>Tác Giả Mẫu</dc:creator>
  </metadata>
  <manifest>
    <item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
    <item id="ch1" href="ch1.xhtml" media-type="application/xhtml+xml"/>
    <item id="ch2" href="ch2.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine toc="ncx">
    <itemref idref="ch1"/>
    <itemref idref="ch2"/>
  </spine>
</package>"#.as_bytes(),
            )
            .unwrap();

            zw.start_file("OEBPS/toc.ncx", opts).unwrap();
            zw.write_all(
                r#"<?xml version="1.0" encoding="utf-8"?>
<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/">
  <navMap>
    <navPoint id="p1"><navLabel><text>Chương 1: Khởi đầu</text></navLabel><content src="ch1.xhtml"/></navPoint>
    <navPoint id="p2"><navLabel><text>Chương 2: Tiếp nối</text></navLabel><content src="ch2.xhtml"/></navPoint>
  </navMap>
</ncx>"#.as_bytes(),
            )
            .unwrap();

            zw.start_file("OEBPS/ch1.xhtml", opts).unwrap();
            zw.write_all(
                r#"<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Ch 1</title></head><body>
<h1>Chương 1: Khởi đầu</h1>
<p>Xin chào <b>AtomPDF</b> &mdash; trình đọc <i>siêu nhẹ</i> cho Windows.</p>
</body></html>"#.as_bytes(),
            )
            .unwrap();

            zw.start_file("OEBPS/ch2.xhtml", opts).unwrap();
            zw.write_all(
                r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
<h2>Chương 2: Tiếp nối</h2>
<blockquote>Một đoạn trích dẫn có từ khóa đặc biệt: Thanh Xuân.</blockquote>
</body></html>"#.as_bytes(),
            )
            .unwrap();

            zw.finish().unwrap();
        }
        buf.set_position(0);
        buf
    }

    #[test]
    fn parses_epub_metadata_toc_spans_and_search() {
        let cursor = build_sample_epub();
        let mut archive = ZipArchive::new(cursor).unwrap();
        let book = load_epub_from_archive(&mut archive, Path::new("sample.epub")).unwrap();

        assert_eq!(book.title, "Truyện Ngắn Tiếng Việt");
        assert_eq!(book.author, "Tác Giả Mẫu");
        assert_eq!(book.pages.len(), 2);
        assert_eq!(book.outline.len(), 2);
        assert_eq!(book.outline[0].title, "Chương 1: Khởi đầu");
        assert_eq!(book.outline[0].page_index, 0);
        assert_eq!(book.outline[1].page_index, 1);

        let hits = book.search("thanh xuân");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].page_index, 1);

        let hits_em = book.search("siêu nhẹ");
        assert_eq!(hits_em.len(), 1);
        assert_eq!(hits_em[0].page_index, 0);
    }

    #[test]
    fn recognizes_epub_extension_case_insensitively() {
        assert!(is_epub_path(Path::new("book.epub")));
        assert!(is_epub_path(Path::new("C:\\Books\\Novel.EPUB")));
        assert!(!is_epub_path(Path::new("doc.pdf")));
    }
}
