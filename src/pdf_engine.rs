//! Decoupled multi-document PDF engine, fast continuous layout, and turbocharged
//! background priority renderer + asynchronous document text search.

use crate::pdfium_ffi::{
    FpdfPage, FpdfTextPage, MemoryProfile, OutlineItem, PdfAnnotation, PdfLinkTarget, PdfiumApi,
    PdfiumDocHandle, SearchMatch, TextSelectionInfo,
};
use crate::theme::{CANVAS_MARGIN_Y, PAGE_GAP_DIPS};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteDC, GetDeviceCaps, StretchDIBits, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    HDC, HORZRES, SRCCOPY, VERTRES,
};
use windows::Win32::Storage::Xps::{AbortDoc, EndDoc, EndPage, StartDocW, StartPage, DOCINFOW};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const WM_APP_PDF_EVENT: u32 = WM_APP + 1;

/// Tile size for deep zoom (>2600px wide or >3400px tall).
/// Below that threshold (~200% zoom on 2.5K HiDPI), pages render in ONE single fast pass!
pub const TILE_SIZE_PX: i32 = 768;
pub const SINGLE_PASS_MAX_W: i32 = 2600;
pub const SINGLE_PASS_MAX_H: i32 = 3400;

/// PDF points (72 DPI) -> Windows DIPs (96 DPI).
pub const PT_TO_DIPS: f32 = 96.0 / 72.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageLayoutMode {
    #[default]
    Single,
    Facing,
    Book,
}

impl PageLayoutMode {
    pub fn next(self) -> Self {
        match self {
            PageLayoutMode::Single => PageLayoutMode::Facing,
            PageLayoutMode::Facing => PageLayoutMode::Book,
            PageLayoutMode::Book => PageLayoutMode::Single,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PageLayoutMode::Single => "Single Page",
            PageLayoutMode::Facing => "Two Pages",
            PageLayoutMode::Book => "Book Spread",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PageLayout {
    pub base_width_dips: f32,
    pub base_height_dips: f32,
    pub width_dips: f32,
    pub height_dips: f32,
    pub x_offset_dips: f32,
    pub y_offset_dips: f32,
}

/// Keep at most 3 decoded PDFium page handles open per document (visible + neighbors)
/// to avoid holding hundreds of MB of decoded brochure images in PartitionAlloc.
const MAX_OPEN_PAGES: usize = 3;
/// Only scan every page eagerly for annotations on tiny docs; larger docs discover
/// annotations lazily as pages are viewed and scan the full doc on demand when Notes opens.
const EAGER_ANNOT_SCAN_MAX_PAGES: usize = 8;
/// Cap in-flight CPU BGRA tile buffers waiting for UI upload so rapid scrolling never spikes RAM
/// while keeping the background render worker fed without stalling on UI frame drain.
const MAX_QUEUED_TILE_EVENTS: usize = 8;

#[derive(Debug, Clone)]
pub struct DocumentMeta {
    pub doc_id: u64,
    #[allow(dead_code)]
    pub path: PathBuf,
    pub title: String,
    pub pages: Vec<PageLayout>,
    pub outline: Vec<OutlineItem>,
    pub annotations: Vec<PdfAnnotation>,
    pub all_annots_scanned: bool,
    pub max_page_width_dips: f32,
    pub total_height_dips: f32,
    pub layout_mode: PageLayoutMode,
    /// Clockwise 90-degree rotation quadrants (`0..=3`). Applied on GPU with zero extra tile RAM!
    pub rotation_quadrants: u8,
    /// Present when this tab is a native EPUB e-book rendered directly with DirectWrite/Direct2D.
    pub epub: Option<Arc<crate::epub::EpubBook>>,
}

impl DocumentMeta {
    pub fn build(
        doc_id: u64,
        path: PathBuf,
        page_sizes_pt: &[(f32, f32)],
        outline: Vec<OutlineItem>,
        annotations: Vec<PdfAnnotation>,
        all_annots_scanned: bool,
    ) -> Self {
        let title = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled.pdf".to_string());

        let mut pages = Vec::with_capacity(page_sizes_pt.len());
        for &(w_pt, h_pt) in page_sizes_pt {
            let w = (w_pt * PT_TO_DIPS).max(32.0);
            let h = (h_pt * PT_TO_DIPS).max(32.0);
            pages.push(PageLayout {
                base_width_dips: w,
                base_height_dips: h,
                width_dips: w,
                height_dips: h,
                x_offset_dips: 0.0,
                y_offset_dips: 0.0,
            });
        }

        let mut meta = Self {
            doc_id,
            path,
            title,
            pages,
            outline,
            annotations,
            all_annots_scanned,
            max_page_width_dips: 0.0,
            total_height_dips: 0.0,
            layout_mode: PageLayoutMode::Single,
            rotation_quadrants: 0,
            epub: None,
        };
        meta.relayout(PageLayoutMode::Single, 0);
        meta
    }

    pub fn build_epub(doc_id: u64, path: PathBuf, book: Arc<crate::epub::EpubBook>) -> Self {
        let title = if !book.title.trim().is_empty() {
            book.title.clone()
        } else {
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Untitled.epub".to_string())
        };
        let mut pages = Vec::with_capacity(book.pages.len());
        let w = crate::epub::EPUB_PAGE_W;
        let h = crate::epub::EPUB_PAGE_H;
        for _ in 0..book.pages.len() {
            pages.push(PageLayout {
                base_width_dips: w,
                base_height_dips: h,
                width_dips: w,
                height_dips: h,
                x_offset_dips: 0.0,
                y_offset_dips: 0.0,
            });
        }
        let outline = book.outline.clone();
        let mut meta = Self {
            doc_id,
            path,
            title,
            pages,
            outline,
            annotations: Vec::new(),
            all_annots_scanned: true,
            max_page_width_dips: w,
            total_height_dips: 0.0,
            layout_mode: PageLayoutMode::Single,
            rotation_quadrants: 0,
            epub: Some(book),
        };
        meta.relayout(PageLayoutMode::Single, 0);
        meta
    }

    /// Recomputes page positions in-place for `Single` / `Facing` / `Book` spread and 90° rotation.
    /// Zero allocations, zero extra RAM, <0.05 ms even on 10,000-page documents.
    pub fn relayout(&mut self, mode: PageLayoutMode, rotation_quadrants: u8) {
        self.layout_mode = mode;
        self.rotation_quadrants = rotation_quadrants & 3;
        let swap_wh = (self.rotation_quadrants & 1) == 1;
        for p in &mut self.pages {
            if swap_wh {
                p.width_dips = p.base_height_dips;
                p.height_dips = p.base_width_dips;
            } else {
                p.width_dips = p.base_width_dips;
                p.height_dips = p.base_height_dips;
            }
        }

        let n = self.pages.len();
        if n == 0 {
            self.max_page_width_dips = 0.0;
            self.total_height_dips = 0.0;
            return;
        }

        // First pass: compute row widths to find max_row_w for centering.
        let mut max_row_w = 0.0f32;
        let mut i = 0usize;
        while i < n {
            let take = match mode {
                PageLayoutMode::Single => 1,
                PageLayoutMode::Facing => if i + 1 < n { 2 } else { 1 },
                PageLayoutMode::Book => if i == 0 || i + 1 >= n { 1 } else { 2 },
            };
            let row_w = if take == 2 {
                self.pages[i].width_dips + PAGE_GAP_DIPS + self.pages[i + 1].width_dips
            } else {
                self.pages[i].width_dips
            };
            max_row_w = max_row_w.max(row_w);
            i += take;
        }

        // Second pass: assign centered x_offset_dips and sequential y_offset_dips.
        let mut y = CANVAS_MARGIN_Y;
        let mut i = 0usize;
        while i < n {
            let take = match mode {
                PageLayoutMode::Single => 1,
                PageLayoutMode::Facing => if i + 1 < n { 2 } else { 1 },
                PageLayoutMode::Book => if i == 0 || i + 1 >= n { 1 } else { 2 },
            };
            if take == 2 {
                let w0 = self.pages[i].width_dips;
                let w1 = self.pages[i + 1].width_dips;
                let h0 = self.pages[i].height_dips;
                let h1 = self.pages[i + 1].height_dips;
                let row_w = w0 + PAGE_GAP_DIPS + w1;
                let row_h = h0.max(h1);
                let x0 = (max_row_w - row_w) * 0.5;
                self.pages[i].x_offset_dips = x0;
                self.pages[i].y_offset_dips = y + (row_h - h0) * 0.5;
                self.pages[i + 1].x_offset_dips = x0 + w0 + PAGE_GAP_DIPS;
                self.pages[i + 1].y_offset_dips = y + (row_h - h1) * 0.5;
                y += row_h + PAGE_GAP_DIPS;
            } else {
                let w0 = self.pages[i].width_dips;
                let h0 = self.pages[i].height_dips;
                self.pages[i].x_offset_dips = (max_row_w - w0) * 0.5;
                self.pages[i].y_offset_dips = y;
                y += h0 + PAGE_GAP_DIPS;
            }
            i += take;
        }
        self.max_page_width_dips = max_row_w;
        self.total_height_dips = y - PAGE_GAP_DIPS + CANVAS_MARGIN_Y;
    }

    pub fn replace_page_annotations(
        &mut self,
        page_index: usize,
        page_annots: Vec<PdfAnnotation>,
    ) {
        self.annotations.retain(|a| a.page_index != page_index);
        self.annotations.extend(page_annots);
        self.annotations
            .sort_by_key(|a| (a.page_index, a.annot_index));
    }

    pub fn visible_page_range(&self, top_unscaled: f32, bottom_unscaled: f32) -> (usize, usize) {
        if self.pages.is_empty() {
            return (0, 0);
        }
        let mut start = self
            .pages
            .partition_point(|p| p.y_offset_dips + p.height_dips < top_unscaled);
        if start >= self.pages.len() {
            return (self.pages.len().saturating_sub(1), self.pages.len());
        }
        // In 2-page spread modes, include the left sibling if it shares the same row.
        if start > 0
            && (self.pages[start].y_offset_dips - self.pages[start - 1].y_offset_dips).abs()
                < self.pages[start - 1].height_dips.max(self.pages[start].height_dips)
        {
            start -= 1;
        }
        let mut end = start;
        while end < self.pages.len() && self.pages[end].y_offset_dips <= bottom_unscaled {
            end += 1;
        }
        (start, end.max(start + 1).min(self.pages.len()))
    }

    pub fn current_page_at(&self, center_unscaled: f32) -> usize {
        if self.pages.is_empty() {
            return 0;
        }
        let idx = self
            .pages
            .partition_point(|p| p.y_offset_dips + p.height_dips * 0.5 < center_unscaled);
        idx.min(self.pages.len() - 1)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TileKey {
    pub doc_id: u64,
    pub page_index: usize,
    pub scale_milli: u32,
    pub tile_col: u16,
    pub tile_row: u16,
    pub is_preview: bool,
}

#[derive(Debug, Clone)]
pub struct RenderJob {
    pub key: TileKey,
    pub full_page_w: i32,
    pub full_page_h: i32,
    pub tile_origin_x: i32,
    pub tile_origin_y: i32,
    pub tile_w: i32,
    pub tile_h: i32,
    /// Lower numeric value = higher priority:
    /// 0 = visible single-pass crisp page (or urgent preview if deep-zoomed/tiled)
    /// 1 = visible crisp tiles
    /// 2 = adjacent N±1 crisp HiDPI prefetch (zero blur when scrolling!)
    /// 3 = ±6 page lightweight preview prefetch
    pub priority: u8,
}

pub struct RenderedTile {
    pub key: TileKey,
    pub width: u32,
    pub height: u32,
    pub bgra_pixels: Vec<u8>,
}

pub enum SelectionRequest {
    Range {
        doc_id: u64,
        sel_gen: u64,
        page_index: usize,
        start_norm: (f32, f32),
        end_norm: (f32, f32),
    },
    WordAt {
        doc_id: u64,
        sel_gen: u64,
        page_index: usize,
        norm: (f32, f32),
    },
}

pub enum AnnotCommand {
    CreateHighlight {
        doc_id: u64,
        page_index: usize,
        quads_pdf: Vec<[f32; 8]>,
        bounds_pdf: [f32; 4],
        color_rgb: u32,
        contents: String,
        open_popover: bool,
    },
    CreateStickyNote {
        doc_id: u64,
        page_index: usize,
        norm: (f32, f32),
        color_rgb: u32,
        contents: String,
    },
    Update {
        doc_id: u64,
        page_index: usize,
        annot_index: usize,
        color_rgb: Option<u32>,
        contents: Option<String>,
    },
    Delete {
        doc_id: u64,
        page_index: usize,
        annot_index: usize,
    },
}

pub struct SaveRequest {
    pub doc_id: u64,
    pub target_path: PathBuf,
}

pub struct PrintRequest {
    pub doc_id: u64,
    pub title: String,
    pub hdc_raw: isize,
    pub start_page: usize,
    pub end_page: usize,
    pub copies: u16,
}

pub struct LinkQuery {
    pub doc_id: u64,
    pub page_index: usize,
    pub norm_x: f32,
    pub norm_y: f32,
}

pub enum PdfEvent {
    DocumentOpened {
        doc_id: u64,
        path: PathBuf,
        result: Result<DocumentMeta, String>,
    },
    AnnotationsLoaded {
        doc_id: u64,
        annotations: Vec<PdfAnnotation>,
    },
    PageAnnotationsDiscovered {
        doc_id: u64,
        page_index: usize,
        page_annots: Vec<PdfAnnotation>,
    },
    TileRendered(RenderedTile),
    SearchFinished {
        doc_id: u64,
        search_gen: u64,
        matches: Vec<SearchMatch>,
    },
    SelectionReady {
        doc_id: u64,
        sel_gen: u64,
        selection: Option<TextSelectionInfo>,
    },
    PageAnnotationsMutated {
        doc_id: u64,
        page_index: usize,
        page_annots: Vec<PdfAnnotation>,
        select_annot_index: Option<usize>,
        open_popover: bool,
    },
    DocumentSaved {
        doc_id: u64,
        result: Result<u64, String>,
    },
    PrintFinished {
        #[allow(dead_code)]
        doc_id: u64,
        result: Result<usize, String>,
    },
    ThumbnailReady {
        path: PathBuf,
        width: u32,
        height: u32,
        bgra: Option<Vec<u8>>,
    },
    LinkResolved {
        doc_id: u64,
        target: PdfLinkTarget,
    },
}

struct PendingSearch {
    doc_id: u64,
    search_gen: u64,
    query: String,
}

struct SharedWorkerState {
    shutdown: bool,
    active_doc_id: Option<u64>,
    pending_opens: VecDeque<(u64, PathBuf)>,
    pending_closes: VecDeque<u64>,
    pending_trim: Option<Option<u64>>,
    pending_annot_scans: VecDeque<u64>,
    pending_selection: Option<SelectionRequest>,
    pending_link_query: Option<LinkQuery>,
    pending_annot_cmds: VecDeque<AnnotCommand>,
    pending_saves: VecDeque<SaveRequest>,
    pending_prints: VecDeque<PrintRequest>,
    pending_thumbs: VecDeque<PathBuf>,
    pending_search: Option<PendingSearch>,
    latest_search_gen: u64,
    desired_jobs: Vec<RenderJob>,
    known_keys: HashSet<TileKey>,
    events: VecDeque<PdfEvent>,
}

pub struct PdfWorker {
    shared: Arc<(Mutex<SharedWorkerState>, Condvar)>,
    thread: Option<JoinHandle<()>>,
    next_doc_id: u64,
    next_search_gen: u64,
    next_sel_gen: u64,
}

impl PdfWorker {
    pub fn spawn(notify_hwnd: HWND) -> Self {
        let hwnd_raw = notify_hwnd.0 as isize;
        let shared = Arc::new((
            Mutex::new(SharedWorkerState {
                shutdown: false,
                active_doc_id: None,
                pending_opens: VecDeque::new(),
                pending_closes: VecDeque::new(),
                pending_trim: None,
                pending_annot_scans: VecDeque::new(),
                pending_selection: None,
                pending_link_query: None,
                pending_annot_cmds: VecDeque::new(),
                pending_saves: VecDeque::new(),
                pending_prints: VecDeque::new(),
                pending_thumbs: VecDeque::new(),
                pending_search: None,
                latest_search_gen: 0,
                desired_jobs: Vec::new(),
                known_keys: HashSet::new(),
                events: VecDeque::new(),
            }),
            Condvar::new(),
        ));

        let shared_bg = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("atompdf-render-worker".to_string())
            .spawn(move || worker_loop(shared_bg, hwnd_raw))
            .expect("failed to spawn PDFium render worker thread");

        Self {
            shared,
            thread: Some(thread),
            next_doc_id: 1,
            next_search_gen: 1,
            next_sel_gen: 1,
        }
    }

    pub fn allocate_doc_id(&mut self) -> u64 {
        let doc_id = self.next_doc_id;
        self.next_doc_id += 1;
        doc_id
    }

    pub fn request_open_document(&self, doc_id: u64, path: PathBuf) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        if !st.pending_opens.iter().any(|(id, _)| *id == doc_id) {
            st.pending_opens.push_back((doc_id, path));
            cv.notify_one();
        }
    }

    pub fn open_document(&mut self, path: PathBuf) -> u64 {
        let doc_id = self.allocate_doc_id();
        self.request_open_document(doc_id, path);
        doc_id
    }

    pub fn set_active_document(&self, doc_id: Option<u64>) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        if st.active_doc_id != doc_id {
            st.active_doc_id = doc_id;
            cv.notify_one();
        }
    }

    pub fn query_link_at(&self, doc_id: u64, page_index: usize, norm_x: f32, norm_y: f32) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.pending_link_query = Some(LinkQuery {
            doc_id,
            page_index,
            norm_x,
            norm_y,
        });
        cv.notify_one();
    }

    pub fn close_document(&self, doc_id: u64) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.pending_opens.retain(|(id, _)| *id != doc_id);
        st.pending_closes.push_back(doc_id);
        st.pending_annot_scans.retain(|&id| id != doc_id);
        st.desired_jobs.retain(|j| j.key.doc_id != doc_id);
        if st.active_doc_id == Some(doc_id) {
            st.active_doc_id = None;
        }
        cv.notify_one();
    }

    pub fn request_thumbnail(&self, path: PathBuf) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        if !st.pending_thumbs.iter().any(|p| p == &path) {
            st.pending_thumbs.push_back(path);
            cv.notify_one();
        }
    }

    pub fn request_annot_scan(&self, doc_id: u64) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        if !st.pending_annot_scans.contains(&doc_id) {
            st.pending_annot_scans.push_back(doc_id);
            cv.notify_one();
        }
    }

    /// Closes cached PDFium page handles & text pages for inactive documents
    /// (or ALL documents when `keep_active_doc` is `None`, e.g. on minimize).
    pub fn trim_caches(&self, keep_active_doc: Option<u64>) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.pending_trim = Some(keep_active_doc);
        cv.notify_one();
    }

    pub fn start_search(&mut self, doc_id: u64, query: String) -> u64 {
        let gen = self.next_search_gen;
        self.next_search_gen += 1;
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.latest_search_gen = gen;
        st.pending_search = Some(PendingSearch {
            doc_id,
            search_gen: gen,
            query,
        });
        cv.notify_one();
        gen
    }

    pub fn request_selection_range(
        &mut self,
        doc_id: u64,
        page_index: usize,
        start_norm: (f32, f32),
        end_norm: (f32, f32),
    ) -> u64 {
        let gen = self.next_sel_gen;
        self.next_sel_gen += 1;
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.pending_selection = Some(SelectionRequest::Range {
            doc_id,
            sel_gen: gen,
            page_index,
            start_norm,
            end_norm,
        });
        cv.notify_one();
        gen
    }

    pub fn request_word_selection(
        &mut self,
        doc_id: u64,
        page_index: usize,
        norm: (f32, f32),
    ) -> u64 {
        let gen = self.next_sel_gen;
        self.next_sel_gen += 1;
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.pending_selection = Some(SelectionRequest::WordAt {
            doc_id,
            sel_gen: gen,
            page_index,
            norm,
        });
        cv.notify_one();
        gen
    }

    pub fn send_annot_command(&self, cmd: AnnotCommand) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.pending_annot_cmds.push_back(cmd);
        cv.notify_one();
    }

    pub fn save_document(&self, doc_id: u64, target_path: PathBuf) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.pending_saves.push_back(SaveRequest {
            doc_id,
            target_path,
        });
        cv.notify_one();
    }

    pub fn print_document(&self, req: PrintRequest) {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.pending_prints.push_back(req);
        cv.notify_one();
    }

    pub fn update_render_plan(&self, mut jobs: Vec<RenderJob>, cached_keys: &HashSet<TileKey>) {
        jobs.sort_by_key(|j| (j.priority, j.key.page_index, j.key.tile_row, j.key.tile_col));
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        st.known_keys.clear();
        st.known_keys.extend(cached_keys.iter().copied());
        st.desired_jobs = jobs;
        cv.notify_one();
    }

    pub fn drain_events(&self) -> Vec<PdfEvent> {
        let (lock, cv) = &*self.shared;
        let mut st = lock.lock().unwrap();
        let had_tiles = st
            .events
            .iter()
            .any(|e| matches!(e, PdfEvent::TileRendered(_)));
        let drained = st.events.drain(..).collect();
        if had_tiles {
            cv.notify_one();
        }
        drained
    }
}

impl Drop for PdfWorker {
    fn drop(&mut self) {
        {
            let (lock, cv) = &*self.shared;
            let mut st = lock.lock().unwrap();
            st.shutdown = true;
            cv.notify_one();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

struct OpenDocEntry {
    handle: PdfiumDocHandle,
    page_count: usize,
    page_sizes_pt: Vec<(f32, f32)>,
    page_cache: VecDeque<(usize, FpdfPage)>,
    text_page_cache: Option<(usize, FpdfTextPage)>,
    all_annots_scanned: bool,
    scanned_annot_pages: HashSet<usize>,
    last_used_seq: u64,
    dirty: bool,
}

impl OpenDocEntry {
    fn new(handle: PdfiumDocHandle, page_sizes_pt: Vec<(f32, f32)>, all_annots_scanned: bool) -> Self {
        let page_count = page_sizes_pt.len();
        Self {
            handle,
            page_count,
            page_sizes_pt,
            page_cache: VecDeque::with_capacity(MAX_OPEN_PAGES + 1),
            text_page_cache: None,
            all_annots_scanned,
            scanned_annot_pages: HashSet::new(),
            last_used_seq: 0,
            dirty: false,
        }
    }

    fn close_text_cache(&mut self, api: &PdfiumApi) {
        if let Some((_, tp)) = self.text_page_cache.take() {
            api.close_text_page(tp);
        }
    }

    fn evict_cached_pages(&mut self, api: &PdfiumApi) {
        self.close_text_cache(api);
        while let Some((_, page)) = self.page_cache.pop_front() {
            api.close_page(page);
        }
    }

    fn get_or_load_page(&mut self, api: &PdfiumApi, page_index: usize) -> Option<FpdfPage> {
        if let Some(pos) = self.page_cache.iter().position(|&(i, _)| i == page_index) {
            let entry = self.page_cache.remove(pos).unwrap();
            self.page_cache.push_back(entry);
            return Some(entry.1);
        }
        let page = api.load_page(&self.handle, page_index)?;
        while self.page_cache.len() >= MAX_OPEN_PAGES {
            if let Some((old_idx, old)) = self.page_cache.pop_front() {
                if self.text_page_cache.is_some_and(|(ti, _)| ti == old_idx) {
                    self.close_text_cache(api);
                }
                api.close_page(old);
            }
        }
        self.page_cache.push_back((page_index, page));
        Some(page)
    }

    fn get_or_load_text_page(
        &mut self,
        api: &PdfiumApi,
        page_index: usize,
    ) -> Option<(FpdfPage, FpdfTextPage)> {
        let page = self.get_or_load_page(api, page_index)?;
        if let Some((ti, tp)) = self.text_page_cache {
            if ti == page_index {
                return Some((page, tp));
            }
        }
        self.close_text_cache(api);
        let tp = api.load_text_page(page)?;
        self.text_page_cache = Some((page_index, tp));
        Some((page, tp))
    }

    fn close_all(mut self, api: &PdfiumApi) {
        self.close_text_cache(api);
        while let Some((_, page)) = self.page_cache.pop_front() {
            api.close_page(page);
        }
        api.close_document(self.handle);
    }
}

fn post_wakeup(hwnd_raw: isize) {
    unsafe {
        let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
        let _ = PostMessageW(hwnd, WM_APP_PDF_EVENT, WPARAM(0), LPARAM(0));
    }
}

fn make_temp_save_path(target: &std::path::Path) -> PathBuf {
    let mut os = target.as_os_str().to_os_string();
    os.push(".atompdf.tmp");
    PathBuf::from(os)
}

fn evict_lru_docs_if_needed(
    open_docs: &mut HashMap<u64, OpenDocEntry>,
    api_ref: &PdfiumApi,
    max_open_docs: usize,
    keep_doc_id: Option<u64>,
) {
    while open_docs.len() > max_open_docs {
        let victim = open_docs
            .iter()
            .filter(|(&id, e)| Some(id) != keep_doc_id && !e.dirty)
            .min_by_key(|(_, e)| e.last_used_seq)
            .map(|(&id, _)| id);
        let Some(vid) = victim else {
            break;
        };
        if let Some(entry) = open_docs.remove(&vid) {
            entry.close_all(api_ref);
        }
    }
}

fn ensure_doc_open<'a>(
    open_docs: &'a mut HashMap<u64, OpenDocEntry>,
    doc_registry: &HashMap<u64, (PathBuf, Vec<(f32, f32)>, bool)>,
    api_ref: &PdfiumApi,
    doc_id: u64,
    use_seq: &mut u64,
    max_open_docs: usize,
) -> Option<&'a mut OpenDocEntry> {
    *use_seq += 1;
    let seq = *use_seq;
    if !open_docs.contains_key(&doc_id) {
        let (path, sizes, all_scanned) = doc_registry.get(&doc_id)?;
        let handle = api_ref.open_file(path).ok()?;
        let mut entry = OpenDocEntry::new(handle, sizes.clone(), *all_scanned);
        entry.last_used_seq = seq;
        open_docs.insert(doc_id, entry);
        evict_lru_docs_if_needed(open_docs, api_ref, max_open_docs, Some(doc_id));
    }
    let entry = open_docs.get_mut(&doc_id)?;
    entry.last_used_seq = seq;
    Some(entry)
}

fn execute_print_job(
    api_ref: &PdfiumApi,
    entry: &mut OpenDocEntry,
    req: &PrintRequest,
    max_side_px: i32,
) -> Result<usize, String> {
    if req.hdc_raw == 0 {
        return Err("Invalid printer device context".to_string());
    }
    let hdc = HDC(req.hdc_raw as *mut std::ffi::c_void);
    let doc_name_u16: Vec<u16> = req
        .title
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let doc_info = DOCINFOW {
        cbSize: std::mem::size_of::<DOCINFOW>() as i32,
        lpszDocName: PCWSTR(doc_name_u16.as_ptr()),
        ..Default::default()
    };

    let result = unsafe {
        if StartDocW(hdc, &doc_info) <= 0 {
            return Err("Printer rejected print job (StartDocW failed)".to_string());
        }
        let horz_res = GetDeviceCaps(hdc, HORZRES).max(1);
        let vert_res = GetDeviceCaps(hdc, VERTRES).max(1);
        let start_p = req.start_page.min(entry.page_count.saturating_sub(1));
        let end_p = req.end_page.min(entry.page_count.saturating_sub(1));
        let mut printed_pages = 0usize;
        let copies = req.copies.max(1);

        let print_res: Result<usize, String> = (|| {
            for _ in 0..copies {
                for p_idx in start_p..=end_p {
                    if StartPage(hdc) <= 0 {
                        return Err(format!("Printer failed on page {}", p_idx + 1));
                    }
                    let (pw_pt, ph_pt) = entry
                        .page_sizes_pt
                        .get(p_idx)
                        .copied()
                        .unwrap_or((595.28, 841.89));
                    let pw_pt = pw_pt.max(1.0);
                    let ph_pt = ph_pt.max(1.0);

                    // Fit page proportionally inside printer's printable area
                    let fit_scale = (horz_res as f32 / pw_pt).min(vert_res as f32 / ph_pt);
                    let dst_w = (pw_pt * fit_scale).round().max(1.0) as i32;
                    let dst_h = (ph_pt * fit_scale).round().max(1.0) as i32;
                    let dst_x = (horz_res - dst_w) / 2;
                    let dst_y = (vert_res - dst_h) / 2;

                    // Cap raster dimensions safely for 4GB RAM systems while keeping >=300 DPI sharpness
                    let max_dim = dst_w.max(dst_h);
                    let (bmp_w, bmp_h) = if max_dim > max_side_px {
                        let down = max_side_px as f32 / max_dim as f32;
                        (
                            ((dst_w as f32 * down).round() as i32).max(1),
                            ((dst_h as f32 * down).round() as i32).max(1),
                        )
                    } else {
                        (dst_w, dst_h)
                    };

                    if let Some(page) = api_ref.load_page(&entry.handle, p_idx) {
                        let pixels_res = api_ref.render_page_bgra_for_print(page, bmp_w, bmp_h);
                        api_ref.close_page(page);
                        let pixels = pixels_res?;
                        let mut bmi = BITMAPINFO::default();
                        bmi.bmiHeader = BITMAPINFOHEADER {
                            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: bmp_w,
                            biHeight: -bmp_h, // top-down DIB
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB.0,
                            ..Default::default()
                        };
                        let _ = StretchDIBits(
                            hdc,
                            dst_x,
                            dst_y,
                            dst_w,
                            dst_h,
                            0,
                            0,
                            bmp_w,
                            bmp_h,
                            Some(pixels.as_ptr() as *const std::ffi::c_void),
                            &bmi,
                            DIB_RGB_COLORS,
                            SRCCOPY,
                        );
                    }
                    if EndPage(hdc) <= 0 {
                        return Err(format!("Printer failed finishing page {}", p_idx + 1));
                    }
                    printed_pages += 1;
                }
            }
            Ok(printed_pages)
        })();

        match print_res {
            Ok(n) => {
                let _ = EndDoc(hdc);
                Ok(n)
            }
            Err(e) => {
                let _ = AbortDoc(hdc);
                Err(e)
            }
        }
    };

    unsafe {
        let _ = DeleteDC(hdc);
    }
    result
}

fn worker_loop(shared: Arc<(Mutex<SharedWorkerState>, Condvar)>, hwnd_raw: isize) {
    let mem_profile = MemoryProfile::detect();
    let mut api: Option<PdfiumApi> = None;
    let mut open_docs: HashMap<u64, OpenDocEntry> = HashMap::new();
    let mut epub_docs: HashMap<u64, Arc<crate::epub::EpubBook>> = HashMap::new();
    let mut doc_registry: HashMap<u64, (PathBuf, Vec<(f32, f32)>, bool)> = HashMap::new();
    let mut use_seq: u64 = 0;

    loop {
        enum WorkItem {
            Shutdown,
            Close(u64),
            Trim(Option<u64>),
            Open(u64, PathBuf),
            Selection(SelectionRequest),
            Link(LinkQuery),
            Annot(AnnotCommand),
            Save(SaveRequest),
            Print(PrintRequest),
            ScanAnnots(u64),
            Search(PendingSearch),
            Render(RenderJob),
            Thumb(PathBuf),
        }

        let work = {
            let (lock, cv) = &*shared;
            let mut st = lock.lock().unwrap();
            loop {
                if st.shutdown {
                    break WorkItem::Shutdown;
                }
                if let Some(id) = st.pending_closes.pop_front() {
                    break WorkItem::Close(id);
                }
                if let Some(keep_id) = st.pending_trim.take() {
                    break WorkItem::Trim(keep_id);
                }
                // Always open the active document first so background tabs never stall the visible page.
                if let Some(active_id) = st.active_doc_id {
                    if let Some(pos) = st.pending_opens.iter().position(|(id, _)| *id == active_id) {
                        if let Some((id, path)) = st.pending_opens.remove(pos) {
                            break WorkItem::Open(id, path);
                        }
                    }
                }
                // Interactive text selection, link click, annotation mutations, and saves run immediately!
                if let Some(sel) = st.pending_selection.take() {
                    break WorkItem::Selection(sel);
                }
                if let Some(lq) = st.pending_link_query.take() {
                    break WorkItem::Link(lq);
                }
                if let Some(cmd) = st.pending_annot_cmds.pop_front() {
                    break WorkItem::Annot(cmd);
                }
                if let Some(save) = st.pending_saves.pop_front() {
                    break WorkItem::Save(save);
                }
                if let Some(print_req) = st.pending_prints.pop_front() {
                    break WorkItem::Print(print_req);
                }
                let queued_tiles = st
                    .events
                    .iter()
                    .filter(|e| matches!(e, PdfEvent::TileRendered(_)))
                    .count();
                // Urgent visible render jobs take priority over background tab opens and search/scan!
                if queued_tiles < MAX_QUEUED_TILE_EVENTS {
                    if let Some(pos) = st
                        .desired_jobs
                        .iter()
                        .position(|j| j.priority <= 1 && !st.known_keys.contains(&j.key))
                    {
                        let job = st.desired_jobs.remove(pos);
                        st.known_keys.insert(job.key);
                        break WorkItem::Render(job);
                    }
                }
                if let Some((id, path)) = st.pending_opens.pop_front() {
                    break WorkItem::Open(id, path);
                }
                if let Some(search) = st.pending_search.take() {
                    break WorkItem::Search(search);
                }
                if let Some(scan_id) = st.pending_annot_scans.pop_front() {
                    break WorkItem::ScanAnnots(scan_id);
                }
                if queued_tiles < MAX_QUEUED_TILE_EVENTS {
                    if let Some(pos) = st
                        .desired_jobs
                        .iter()
                        .position(|j| !st.known_keys.contains(&j.key))
                    {
                        let job = st.desired_jobs.remove(pos);
                        st.known_keys.insert(job.key);
                        break WorkItem::Render(job);
                    }
                }
                if let Some(thumb_path) = st.pending_thumbs.pop_front() {
                    break WorkItem::Thumb(thumb_path);
                }
                st = cv.wait(st).unwrap();
            }
        };

        match work {
            WorkItem::Shutdown => {
                if let Some(ref api_ref) = api {
                    for (_, entry) in open_docs.drain() {
                        entry.close_all(api_ref);
                    }
                }
                break;
            }
            WorkItem::Close(doc_id) => {
                doc_registry.remove(&doc_id);
                epub_docs.remove(&doc_id);
                if let (Some(ref api_ref), Some(entry)) = (&api, open_docs.remove(&doc_id)) {
                    entry.close_all(api_ref);
                }
            }
            WorkItem::Trim(keep_doc_id) => {
                if let Some(ref api_ref) = api {
                    for (&doc_id, entry) in open_docs.iter_mut() {
                        if Some(doc_id) != keep_doc_id {
                            entry.evict_cached_pages(api_ref);
                        } else {
                            entry.close_text_cache(api_ref);
                        }
                    }
                    evict_lru_docs_if_needed(
                        &mut open_docs,
                        api_ref,
                        mem_profile.max_open_docs,
                        keep_doc_id,
                    );
                }
            }
            WorkItem::Open(doc_id, path) => {
                if crate::epub::is_epub_path(&path) {
                    let res = crate::epub::load_epub(&path).map(|book| {
                        let book_arc = Arc::new(book);
                        epub_docs.insert(doc_id, book_arc.clone());
                        DocumentMeta::build_epub(doc_id, path.clone(), book_arc)
                    });
                    {
                        let (lock, _) = &*shared;
                        lock.lock().unwrap().events.push_back(PdfEvent::DocumentOpened {
                            doc_id,
                            path,
                            result: res,
                        });
                    }
                    post_wakeup(hwnd_raw);
                    continue;
                }
                if api.is_none() {
                    match PdfiumApi::load() {
                        Ok(loaded) => api = Some(loaded),
                        Err(err) => {
                            let (lock, _) = &*shared;
                            lock.lock().unwrap().events.push_back(PdfEvent::DocumentOpened {
                                doc_id,
                                path,
                                result: Err(err),
                            });
                            post_wakeup(hwnd_raw);
                            continue;
                        }
                    }
                }
                let api_ref = api.as_ref().unwrap();
                let res = api_ref.open_file(&path).map(|handle| {
                    let count = api_ref.page_count(&handle);
                    let mut sizes = Vec::with_capacity(count);
                    for i in 0..count {
                        sizes.push(api_ref.page_size_pt(&handle, i));
                    }
                    let outline = api_ref.extract_outline(&handle, &sizes);
                    let mut initial_annots = Vec::new();
                    let eager_scanned = count <= EAGER_ANNOT_SCAN_MAX_PAGES;
                    if eager_scanned {
                        for p_idx in 0..count {
                            if let Some(page) = api_ref.load_page(&handle, p_idx) {
                                initial_annots.extend(api_ref.extract_page_annotations(page, p_idx));
                                api_ref.close_page(page);
                            }
                        }
                    }
                    let meta = DocumentMeta::build(
                        doc_id,
                        path.clone(),
                        &sizes,
                        outline,
                        initial_annots,
                        eager_scanned,
                    );
                    doc_registry.insert(doc_id, (path.clone(), sizes.clone(), eager_scanned));
                    use_seq += 1;
                    let mut entry = OpenDocEntry::new(handle, sizes, eager_scanned);
                    entry.last_used_seq = use_seq;
                    open_docs.insert(doc_id, entry);
                    evict_lru_docs_if_needed(
                        &mut open_docs,
                        api_ref,
                        mem_profile.max_open_docs,
                        Some(doc_id),
                    );
                    meta
                });

                {
                    let (lock, _) = &*shared;
                    let mut st = lock.lock().unwrap();
                    st.events.push_back(PdfEvent::DocumentOpened {
                        doc_id,
                        path,
                        result: res,
                    });
                }
                post_wakeup(hwnd_raw);
            }
            WorkItem::Link(lq) => {
                let Some(ref api_ref) = api else { continue };
                let Some(entry) = ensure_doc_open(
                    &mut open_docs,
                    &doc_registry,
                    api_ref,
                    lq.doc_id,
                    &mut use_seq,
                    mem_profile.max_open_docs,
                ) else {
                    continue;
                };
                if let Some(page) = entry.get_or_load_page(api_ref, lq.page_index) {
                    if let Some(target) = api_ref.link_at_norm_point(
                        &entry.handle,
                        page,
                        &entry.page_sizes_pt,
                        lq.norm_x,
                        lq.norm_y,
                    ) {
                        let (lock, _) = &*shared;
                        lock.lock().unwrap().events.push_back(PdfEvent::LinkResolved {
                            doc_id: lq.doc_id,
                            target,
                        });
                        post_wakeup(hwnd_raw);
                    }
                }
            }
            WorkItem::ScanAnnots(doc_id) => {
                let Some(ref api_ref) = api else { continue };
                let Some(entry) = ensure_doc_open(
                    &mut open_docs,
                    &doc_registry,
                    api_ref,
                    doc_id,
                    &mut use_seq,
                    mem_profile.max_open_docs,
                ) else {
                    continue;
                };
                let mut all = Vec::new();
                for p_idx in 0..entry.page_count {
                    if let Some(&(_, cached_page)) =
                        entry.page_cache.iter().find(|&&(i, _)| i == p_idx)
                    {
                        all.extend(api_ref.extract_page_annotations(cached_page, p_idx));
                    } else if let Some(page) = api_ref.load_page(&entry.handle, p_idx) {
                        all.extend(api_ref.extract_page_annotations(page, p_idx));
                        api_ref.close_page(page);
                    }
                }
                entry.all_annots_scanned = true;
                entry.scanned_annot_pages.clear();
                {
                    let (lock, _) = &*shared;
                    lock.lock()
                        .unwrap()
                        .events
                        .push_back(PdfEvent::AnnotationsLoaded {
                            doc_id,
                            annotations: all,
                        });
                }
                post_wakeup(hwnd_raw);
            }
            WorkItem::Selection(req) => {
                let Some(ref api_ref) = api else { continue };
                match req {
                    SelectionRequest::Range {
                        doc_id,
                        sel_gen,
                        page_index,
                        start_norm,
                        end_norm,
                    } => {
                        let selection = ensure_doc_open(
                            &mut open_docs,
                            &doc_registry,
                            api_ref,
                            doc_id,
                            &mut use_seq,
                            mem_profile.max_open_docs,
                        )
                        .and_then(|entry| {
                            let (page, tp) = entry.get_or_load_text_page(api_ref, page_index)?;
                            api_ref.select_text_range(page, tp, page_index, start_norm, end_norm)
                        });
                        let (lock, _) = &*shared;
                        lock.lock()
                            .unwrap()
                            .events
                            .push_back(PdfEvent::SelectionReady {
                                doc_id,
                                sel_gen,
                                selection,
                            });
                        post_wakeup(hwnd_raw);
                    }
                    SelectionRequest::WordAt {
                        doc_id,
                        sel_gen,
                        page_index,
                        norm,
                    } => {
                        let selection = ensure_doc_open(
                            &mut open_docs,
                            &doc_registry,
                            api_ref,
                            doc_id,
                            &mut use_seq,
                            mem_profile.max_open_docs,
                        )
                        .and_then(|entry| {
                            let (page, tp) = entry.get_or_load_text_page(api_ref, page_index)?;
                            api_ref.select_word_at(page, tp, page_index, norm)
                        });
                        let (lock, _) = &*shared;
                        lock.lock()
                            .unwrap()
                            .events
                            .push_back(PdfEvent::SelectionReady {
                                doc_id,
                                sel_gen,
                                selection,
                            });
                        post_wakeup(hwnd_raw);
                    }
                }
            }
            WorkItem::Annot(cmd) => {
                let Some(ref api_ref) = api else { continue };
                match cmd {
                    AnnotCommand::CreateHighlight {
                        doc_id,
                        page_index,
                        quads_pdf,
                        bounds_pdf,
                        color_rgb,
                        contents,
                        open_popover,
                    } => {
                        if let Some(entry) = ensure_doc_open(
                            &mut open_docs,
                            &doc_registry,
                            api_ref,
                            doc_id,
                            &mut use_seq,
                            mem_profile.max_open_docs,
                        ) {
                            if let Some(page) = entry.get_or_load_page(api_ref, page_index) {
                                if let Ok(new_idx) = api_ref.create_highlight_annot(
                                    page,
                                    &quads_pdf,
                                    bounds_pdf,
                                    color_rgb,
                                    &contents,
                                ) {
                                    entry.dirty = true;
                                    let page_annots =
                                        api_ref.extract_page_annotations(page, page_index);
                                    let (lock, _) = &*shared;
                                    lock.lock().unwrap().events.push_back(
                                        PdfEvent::PageAnnotationsMutated {
                                            doc_id,
                                            page_index,
                                            page_annots,
                                            select_annot_index: Some(new_idx),
                                            open_popover,
                                        },
                                    );
                                    post_wakeup(hwnd_raw);
                                }
                            }
                        }
                    }
                    AnnotCommand::CreateStickyNote {
                        doc_id,
                        page_index,
                        norm,
                        color_rgb,
                        contents,
                    } => {
                        if let Some(entry) = ensure_doc_open(
                            &mut open_docs,
                            &doc_registry,
                            api_ref,
                            doc_id,
                            &mut use_seq,
                            mem_profile.max_open_docs,
                        ) {
                            let page_size_pt = entry
                                .page_sizes_pt
                                .get(page_index)
                                .copied()
                                .unwrap_or((595.28, 841.89));
                            if let Some(page) = entry.get_or_load_page(api_ref, page_index) {
                                if let Ok(new_idx) = api_ref.create_sticky_note_annot(
                                    page,
                                    page_size_pt,
                                    norm,
                                    color_rgb,
                                    &contents,
                                ) {
                                    entry.dirty = true;
                                    let page_annots =
                                        api_ref.extract_page_annotations(page, page_index);
                                    let (lock, _) = &*shared;
                                    lock.lock().unwrap().events.push_back(
                                        PdfEvent::PageAnnotationsMutated {
                                            doc_id,
                                            page_index,
                                            page_annots,
                                            select_annot_index: Some(new_idx),
                                            open_popover: true,
                                        },
                                    );
                                    post_wakeup(hwnd_raw);
                                }
                            }
                        }
                    }
                    AnnotCommand::Update {
                        doc_id,
                        page_index,
                        annot_index,
                        color_rgb,
                        contents,
                    } => {
                        if let Some(entry) = ensure_doc_open(
                            &mut open_docs,
                            &doc_registry,
                            api_ref,
                            doc_id,
                            &mut use_seq,
                            mem_profile.max_open_docs,
                        ) {
                            if let Some(page) = entry.get_or_load_page(api_ref, page_index) {
                                if api_ref
                                    .update_annot(page, annot_index, color_rgb, contents.as_deref())
                                    .is_ok()
                                {
                                    entry.dirty = true;
                                    let page_annots =
                                        api_ref.extract_page_annotations(page, page_index);
                                    let (lock, _) = &*shared;
                                    lock.lock().unwrap().events.push_back(
                                        PdfEvent::PageAnnotationsMutated {
                                            doc_id,
                                            page_index,
                                            page_annots,
                                            select_annot_index: Some(annot_index),
                                            open_popover: false,
                                        },
                                    );
                                    post_wakeup(hwnd_raw);
                                }
                            }
                        }
                    }
                    AnnotCommand::Delete {
                        doc_id,
                        page_index,
                        annot_index,
                    } => {
                        if let Some(entry) = ensure_doc_open(
                            &mut open_docs,
                            &doc_registry,
                            api_ref,
                            doc_id,
                            &mut use_seq,
                            mem_profile.max_open_docs,
                        ) {
                            if let Some(page) = entry.get_or_load_page(api_ref, page_index) {
                                if api_ref.remove_annot(page, annot_index).is_ok() {
                                    entry.dirty = true;
                                    let page_annots =
                                        api_ref.extract_page_annotations(page, page_index);
                                    let (lock, _) = &*shared;
                                    lock.lock().unwrap().events.push_back(
                                        PdfEvent::PageAnnotationsMutated {
                                            doc_id,
                                            page_index,
                                            page_annots,
                                            select_annot_index: None,
                                            open_popover: false,
                                        },
                                    );
                                    post_wakeup(hwnd_raw);
                                }
                            }
                        }
                    }
                }
            }
            WorkItem::Save(req) => {
                let Some(ref api_ref) = api else { continue };
                let tmp_path = make_temp_save_path(&req.target_path);
                let result: Result<u64, String> = (|| {
                    let is_streaming = {
                        let entry = ensure_doc_open(
                            &mut open_docs,
                            &doc_registry,
                            api_ref,
                            req.doc_id,
                            &mut use_seq,
                            mem_profile.max_open_docs,
                        )
                        .ok_or_else(|| "Document is no longer open".to_string())?;
                        entry.handle.is_streaming()
                    };
                    let bytes_written = {
                        let entry = open_docs.get(&req.doc_id).unwrap();
                        api_ref.save_document_to_file(&entry.handle, &tmp_path)?
                    };

                    if is_streaming {
                        // Streaming (>8 MiB) holds a Windows read handle to target_path:
                        // close before atomic rename, then immediately reopen cleanly.
                        let (saved_sizes, saved_all_scanned, saved_pages) = open_docs
                            .get(&req.doc_id)
                            .map(|e| {
                                (
                                    e.page_sizes_pt.clone(),
                                    e.all_annots_scanned,
                                    e.scanned_annot_pages.clone(),
                                )
                            })
                            .unwrap_or_default();
                        if let Some(old_entry) = open_docs.remove(&req.doc_id) {
                            old_entry.close_all(api_ref);
                        }
                        let rename_res = std::fs::rename(&tmp_path, &req.target_path);
                        if let Err(ref e) = rename_res {
                            let _ = std::fs::remove_file(&tmp_path);
                            if let Ok(reopened) = api_ref.open_file(&req.target_path) {
                                let mut restored =
                                    OpenDocEntry::new(reopened, saved_sizes, saved_all_scanned);
                                restored.scanned_annot_pages = saved_pages;
                                open_docs.insert(req.doc_id, restored);
                            }
                            return Err(format!(
                                "Cannot overwrite {} (file may be locked): {e}",
                                req.target_path.display()
                            ));
                        }
                        let reopened = api_ref.open_file(&req.target_path)?;
                        let mut restored =
                            OpenDocEntry::new(reopened, saved_sizes, saved_all_scanned);
                        restored.scanned_annot_pages = saved_pages;
                        open_docs.insert(req.doc_id, restored);
                    } else if let Err(e) = std::fs::rename(&tmp_path, &req.target_path) {
                        let _ = std::fs::remove_file(&tmp_path);
                        return Err(format!(
                            "Cannot overwrite {} (file may be locked): {e}",
                            req.target_path.display()
                        ));
                    }
                    if let Some(entry) = open_docs.get_mut(&req.doc_id) {
                        entry.dirty = false;
                    }
                    Ok(bytes_written)
                })();

                {
                    let (lock, _) = &*shared;
                    lock.lock()
                        .unwrap()
                        .events
                        .push_back(PdfEvent::DocumentSaved {
                            doc_id: req.doc_id,
                            result,
                        });
                }
                post_wakeup(hwnd_raw);
            }
            WorkItem::Print(req) => {
                if epub_docs.contains_key(&req.doc_id) {
                    if req.hdc_raw != 0 {
                        unsafe {
                            let _ = DeleteDC(HDC(req.hdc_raw as *mut std::ffi::c_void));
                        }
                    }
                    let (lock, _) = &*shared;
                    lock.lock().unwrap().events.push_back(PdfEvent::PrintFinished {
                        doc_id: req.doc_id,
                        result: Err("Printing EPUB files is not yet supported".to_string()),
                    });
                    post_wakeup(hwnd_raw);
                    continue;
                }
                let result = if let Some(ref api_ref) = api {
                    if let Some(entry) = ensure_doc_open(
                        &mut open_docs,
                        &doc_registry,
                        api_ref,
                        req.doc_id,
                        &mut use_seq,
                        mem_profile.max_open_docs,
                    ) {
                        execute_print_job(api_ref, entry, &req, mem_profile.print_max_side_px)
                    } else {
                        if req.hdc_raw != 0 {
                            unsafe {
                                let _ = DeleteDC(HDC(req.hdc_raw as *mut std::ffi::c_void));
                            }
                        }
                        Err("Document is no longer open".to_string())
                    }
                } else {
                    if req.hdc_raw != 0 {
                        unsafe {
                            let _ = DeleteDC(HDC(req.hdc_raw as *mut std::ffi::c_void));
                        }
                    }
                    Err("PDFium engine is not initialized".to_string())
                };
                {
                    let (lock, _) = &*shared;
                    lock.lock()
                        .unwrap()
                        .events
                        .push_back(PdfEvent::PrintFinished {
                            doc_id: req.doc_id,
                            result,
                        });
                }
                post_wakeup(hwnd_raw);
            }
            WorkItem::Search(req) => {
                if let Some(book) = epub_docs.get(&req.doc_id) {
                    let matches = book.search(&req.query);
                    let (lock, _) = &*shared;
                    lock.lock().unwrap().events.push_back(PdfEvent::SearchFinished {
                        doc_id: req.doc_id,
                        search_gen: req.search_gen,
                        matches,
                    });
                    post_wakeup(hwnd_raw);
                    continue;
                }
                let Some(ref api_ref) = api else { continue };
                let Some(entry) = ensure_doc_open(
                    &mut open_docs,
                    &doc_registry,
                    api_ref,
                    req.doc_id,
                    &mut use_seq,
                    mem_profile.max_open_docs,
                ) else {
                    continue;
                };
                let trimmed = req.query.trim();
                if trimmed.is_empty() {
                    let (lock, _) = &*shared;
                    lock.lock().unwrap().events.push_back(PdfEvent::SearchFinished {
                        doc_id: req.doc_id,
                        search_gen: req.search_gen,
                        matches: Vec::new(),
                    });
                    post_wakeup(hwnd_raw);
                    continue;
                }

                let query_u16: Vec<u16> = trimmed.encode_utf16().chain(std::iter::once(0)).collect();
                let page_count = entry.page_count;
                let mut all_matches = Vec::new();
                let mut cancelled = false;

                for p_idx in 0..page_count {
                    // Check every 8 pages if a newer search typed by the user superseded this one
                    if (p_idx & 7) == 0 {
                        let (lock, _) = &*shared;
                        let st = lock.lock().unwrap();
                        if st.shutdown || st.latest_search_gen != req.search_gen {
                            cancelled = true;
                            break;
                        }
                    }
                    if let Some(page) = api_ref.load_page(&entry.handle, p_idx) {
                        let page_hits = api_ref.search_page_matches(page, p_idx, &query_u16);
                        api_ref.close_page(page);
                        all_matches.extend(page_hits);
                        if all_matches.len() >= 2000 {
                            break;
                        }
                    }
                }

                if !cancelled {
                    let (lock, _) = &*shared;
                    lock.lock().unwrap().events.push_back(PdfEvent::SearchFinished {
                        doc_id: req.doc_id,
                        search_gen: req.search_gen,
                        matches: all_matches,
                    });
                    post_wakeup(hwnd_raw);
                }
            }
            WorkItem::Render(job) => {
                let Some(ref api_ref) = api else {
                    let (lock, _) = &*shared;
                    lock.lock().unwrap().known_keys.remove(&job.key);
                    continue;
                };
                let Some(entry) = ensure_doc_open(
                    &mut open_docs,
                    &doc_registry,
                    api_ref,
                    job.key.doc_id,
                    &mut use_seq,
                    mem_profile.max_open_docs,
                ) else {
                    let (lock, _) = &*shared;
                    lock.lock().unwrap().known_keys.remove(&job.key);
                    continue;
                };
                if let Some(page) = entry.get_or_load_page(api_ref, job.key.page_index) {
                    // Lazily discover existing Highlight/Sticky Note annotations on any page
                    // we already loaded for rendering — zero extra FPDF_LoadPage RAM overhead!
                    let discovered_annots = if !entry.all_annots_scanned
                        && entry.scanned_annot_pages.insert(job.key.page_index)
                    {
                        let a = api_ref.extract_page_annotations(page, job.key.page_index);
                        if a.is_empty() { None } else { Some(a) }
                    } else {
                        None
                    };

                    if let Ok(pixels) = api_ref.render_tile_bgra(
                        page,
                        job.full_page_w,
                        job.full_page_h,
                        job.tile_origin_x,
                        job.tile_origin_y,
                        job.tile_w,
                        job.tile_h,
                        0xFFFFFFFF,
                    ) {
                        let rendered = RenderedTile {
                            key: job.key,
                            width: job.tile_w as u32,
                            height: job.tile_h as u32,
                            bgra_pixels: pixels,
                        };
                        {
                            let (lock, _) = &*shared;
                            let mut st = lock.lock().unwrap();
                            if let Some(page_annots) = discovered_annots {
                                st.events.push_back(PdfEvent::PageAnnotationsDiscovered {
                                    doc_id: job.key.doc_id,
                                    page_index: job.key.page_index,
                                    page_annots,
                                });
                            }
                            st.events.push_back(PdfEvent::TileRendered(rendered));
                        }
                        post_wakeup(hwnd_raw);
                    }
                }
            }
            WorkItem::Thumb(thumb_path) => {
                if crate::epub::is_epub_path(&thumb_path) {
                    let (out_w, out_h, out_bgra) = match crate::epub::extract_epub_thumbnail(&thumb_path) {
                        Some((w, h, px)) => (w, h, Some(px)),
                        None => (0, 0, None),
                    };
                    {
                        let (lock, _) = &*shared;
                        lock.lock().unwrap().events.push_back(PdfEvent::ThumbnailReady {
                            path: thumb_path,
                            width: out_w,
                            height: out_h,
                            bgra: out_bgra,
                        });
                    }
                    post_wakeup(hwnd_raw);
                    continue;
                }
                if api.is_none() {
                    if let Ok(loaded) = PdfiumApi::load() {
                        api = Some(loaded);
                    }
                }
                let mut out_w = 0u32;
                let mut out_h = 0u32;
                let mut out_bgra: Option<Vec<u8>> = None;
                if let Some(ref api_ref) = api {
                    if let Ok(handle) = api_ref.open_file(&thumb_path) {
                        if api_ref.page_count(&handle) > 0 {
                            let (pw, ph) = api_ref.page_size_pt(&handle, 0);
                            let pw = pw.max(1.0);
                            let ph = ph.max(1.0);
                            // Target ~280px wide or ~210px tall while preserving page aspect ratio
                            let scale = (280.0 / pw).min(210.0 / ph);
                            let tw = ((pw * scale).round() as i32).clamp(48, 320);
                            let th = ((ph * scale).round() as i32).clamp(48, 260);
                            if let Some(page) = api_ref.load_page(&handle, 0) {
                                if let Ok(pixels) =
                                    api_ref.render_tile_bgra(page, tw, th, 0, 0, tw, th, 0xFFFFFFFF)
                                {
                                    out_w = tw as u32;
                                    out_h = th as u32;
                                    out_bgra = Some(pixels);
                                }
                                api_ref.close_page(page);
                            }
                        }
                    }
                }
                {
                    let (lock, _) = &*shared;
                    lock.lock().unwrap().events.push_back(PdfEvent::ThumbnailReady {
                        path: thumb_path,
                        width: out_w,
                        height: out_h,
                        bgra: out_bgra,
                    });
                }
                post_wakeup(hwnd_raw);
            }
        }
    }
}
